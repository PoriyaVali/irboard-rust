//! Automatic renewals from the wallet, PHP Irboard's `CheckRenewal`.
//!
//! A customer who has switched it on gets the shortest period of their plan again when an hour or
//! 200 MB are left, and up to a week after the plan has ended. It is a debit of the wallet, not an
//! order. When the wallet is short it is switched off again, and the customer is told.

use crate::models::{Plan, PlanExtra, Posting, ReservedPlan, Subscription, User, UserProfile};
use crate::services::{
    auth_api, billing, calendar, commerce, delivery, payments::money, platform, protocols::BYTES_PER_GB, settings,
};
use laravel::{
    cache, db,
    model::{create, update},
    time::ToSpan,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
const RECOVERY: i64 = 7 * DAY;
const MB: i64 = 1024 * 1024;
const LITTLE_LEFT: i64 = 200 * MB;

/// The periods a plan can be renewed for, the shortest first.
const PERIODS: [&str; 6] = [
    "month_price",
    "quarter_price",
    "half_year_price",
    "year_price",
    "two_year_price",
    "three_year_price",
];

/// Why a subscription is renewed now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Expired,
    Minutes(i64),
    Megabytes(i64),
}

impl Reason {
    fn of(sub: &Subscription, now: i64) -> Option<Self> {
        Self::at(sub.expires, sub.quota_bytes - sub.used_bytes, now)
    }

    fn at(expires: i64, traffic_left: i64, now: i64) -> Option<Self> {
        let traffic = traffic_left.max(0);
        match expires - now {
            _ if expires == 0 => None,
            left if left <= 0 => (left >= -RECOVERY).then_some(Self::Expired),
            left if left <= HOUR => Some(Self::Minutes(left / 60)),
            _ => (traffic <= LITTLE_LEFT).then_some(Self::Megabytes((traffic + MB / 2) / MB)),
        }
    }

    fn text(self) -> String {
        match self {
            Self::Expired => "بازیابی اشتراک منقضی شده".into(),
            Self::Minutes(left) => format!("فقط {left} دقیقه تا انقضا"),
            Self::Megabytes(left) => format!("فقط {left} MB حجم باقی‌مانده"),
        }
    }
}

/// What a renewal of this plan costs and how many days it adds; `None` when it is sold for no
/// period at all.
fn offer(plan: &Plan, extra: Option<&PlanExtra>) -> Option<(i64, i64)> {
    if extra.is_some_and(|extra| extra.custom_key.is_some()) {
        return None;
    }
    PERIODS.iter().find_map(|period| {
        let price = commerce::plan_period_price(plan, extra, period).filter(|price| *price > 0)?;
        Some((price, commerce::period_days(period)?))
    })
}

struct Renewal {
    plan: String,
    price: i64,
    balance: i64,
    reason: Reason,
    /// Before the renewal, or as it stays when there is none.
    sub: Subscription,
    expires: i64,
}

enum Outcome {
    Done(Renewal),
    Short(Renewal),
    Skipped,
}

/// Who may be due: opted in, with a plan that ends, and none that waits for it to.
async fn candidates() -> laravel::Result<Vec<Subscription>> {
    let opted_in = UserProfile::query()
        .filter(UserProfile::auto_renewal.eq(true) & UserProfile::banned.eq(false))
        .pluck(UserProfile::user_id)
        .await?;
    let mut subs = Vec::new();
    for some in opted_in.chunks(500) {
        let waiting: HashSet<u64> = ReservedPlan::query()
            .filter(ReservedPlan::user_id.is_in(some.iter().copied()) & ReservedPlan::status.eq(0_i32))
            .pluck(ReservedPlan::user_id)
            .await?
            .into_iter()
            .collect();
        subs.extend(
            Subscription::query()
                .filter(Subscription::user_id.is_in(some.iter().copied()) & Subscription::expires.gt(0_i64))
                .get()
                .await?
                .into_iter()
                .filter(|sub| !waiting.contains(&sub.user_id)),
        );
    }
    subs.sort_by_key(|sub| sub.expires);
    Ok(subs)
}

/// Renew everybody whose turn it is. Returns how many were.
pub async fn run() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    cache::put("renewal_last_run", &now, 24.hours()).await?;
    let mut renewed = 0;
    for sub in candidates().await? {
        if Reason::of(&sub, now).is_none() {
            continue;
        }
        match Box::pin(renew(sub.user_id, sub.plan_id)).await {
            Ok(Outcome::Done(renewal)) => {
                renewed += 1;
                count(renewal.price).await;
                tell(sub.user_id, &renewal, true).await;
            }
            Ok(Outcome::Short(renewal)) => tell(sub.user_id, &renewal, false).await,
            Ok(Outcome::Skipped) => {}
            // One account that cannot be renewed does not hold up the others.
            Err(error) => tracing::error!(user_id = sub.user_id, %error, "An automatic renewal failed"),
        }
    }
    cache::put(
        "renewal_last_success",
        &laravel::now().timestamp().as_second(),
        24.hours(),
    )
    .await?;
    Ok(renewed)
}

async fn renew(user_id: u64, plan_id: u64) -> laravel::Result<Outcome> {
    db::transaction(async |_| {
        // Everything is read again: the customer may have bought, switched it off or used up the
        // money since.
        let now = laravel::now().timestamp().as_second();
        let mut profile = auth_api::ensure_profile(user_id).await?;
        let waits = ReservedPlan::query()
            .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0_i32))
            .exists()
            .await?;
        let sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let Some(mut sub) = sub.filter(|sub| sub.plan_id == plan_id && profile.auto_renewal && !waits) else {
            return Ok(Outcome::Skipped);
        };
        let Some(reason) = Reason::of(&sub, now) else {
            return Ok(Outcome::Skipped);
        };
        let Some(plan) = Plan::find(plan_id).await? else {
            return Ok(Outcome::Skipped);
        };
        let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan_id)).await?;
        let Some((price, days)) = offer(&plan, extra.as_ref()) else {
            return Ok(Outcome::Skipped);
        };
        let balance = billing::balance(user_id).await?;
        let mut renewal = Renewal {
            plan: plan.name,
            price,
            balance,
            reason,
            expires: sub.expires,
            sub: sub.clone(),
        };
        if balance < price {
            update!(profile { auto_renewal: false }).await?;
            return Ok(Outcome::Short(renewal));
        }
        create!(Posting {
            user_id,
            amount: -price,
            reference: &format!("renewal:{user_id}:{}", Uuid::new_v4().simple()),
        })
        .await?;
        update!(sub {
            quota_bytes: plan.quota_gib.saturating_mul(BYTES_PER_GB),
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        let expires = sub.expires.max(now) + days * DAY;
        delivery::set_expiry(&mut sub, expires).await?;
        renewal.balance = balance - price;
        renewal.expires = expires;
        Ok(Outcome::Done(renewal))
    })
    .await
}

fn counters(at: i64) -> Option<(String, [String; 2])> {
    let day = calendar::date(at)?.to_string();
    let keys = ["count", "revenue"].map(|what| format!("renewal_daily:{day}:{what}"));
    Some((day, keys))
}

async fn count(price: i64) {
    let Some((_, [count, revenue])) = counters(laravel::now().timestamp().as_second()) else {
        return;
    };
    for (key, by) in [(count, 1), (revenue, price)] {
        if let Err(error) = cache::increment_or_add(&key, by, 72.hours()).await {
            tracing::warn!(%error, "A renewal is missing from the daily report");
        }
    }
}

async fn tell(user_id: u64, renewal: &Renewal, done: bool) {
    let sent = async {
        let Some(user) = User::find(user_id).await? else {
            return Ok(());
        };
        let app = settings::get_or("app_name", "Irboard").await?;
        let (title, template) = if done {
            ("تمدید خودکار انجام شد", "auto_renewal_success")
        } else {
            ("هشدار: تمدید خودکار انجام نشد", "auto_renewal_failed")
        };
        let body = letter(&user.email, renewal, done, laravel::now().timestamp().as_second());
        auth_api::send_plain_mail(&user.email, &format!("{app} - {title}"), &body, template).await
    }
    .await;
    if let Err(error) = sent {
        tracing::warn!(user_id, %error, "The customer was not told about a renewal");
    }
}

fn letter(name: &str, renewal: &Renewal, done: bool, now: i64) -> String {
    let gb = |bytes: i64| (bytes as f64 / BYTES_PER_GB as f64 * 100.0).round() / 100.0;
    let Renewal {
        plan,
        price,
        balance,
        reason,
        sub,
        expires,
    } = renewal;
    let expired = *reason == Reason::Expired;
    let mut lines = vec![format!("سلام {name}،")];
    if done {
        lines.push(if expired {
            "اشتراک منقضی شده شما با موفقیت بازیابی و تمدید شد.".into()
        } else {
            "اشتراک شما با موفقیت تمدید شد و آماده استفاده است.".into()
        });
    } else {
        lines.push("تمدید خودکار اشتراک شما به دلیل کمبود موجودی انجام نشد و غیرفعال شد.".into());
    }
    lines.push(format!("\nبسته: {plan}"));
    if done {
        lines.push(format!("مبلغ پرداختی: {} تومان", money(*price)));
        lines.push(format!("موجودی باقیمانده: {} تومان", money(*balance)));
        lines.push(format!("تاریخ انقضای جدید: {}", calendar::jalali(*expires)));
    } else {
        lines.push(format!("قیمت بسته: {} تومان", money(*price)));
        lines.push(format!("موجودی فعلی: {} تومان", money(*balance)));
        lines.push(format!("کمبود: {} تومان", money(price - balance)));
    }
    lines.push(format!("دلیل تمدید: {}", reason.text()));
    if sub.quota_bytes > 0 {
        let percent = (sub.used_bytes as f64 / sub.quota_bytes as f64 * 1000.0).round() / 10.0;
        lines.push(format!(
            "حجم مصرفی: {} GB از {} GB ({percent}%)",
            gb(sub.used_bytes),
            gb(sub.quota_bytes)
        ));
    }
    if !done {
        let days = (sub.expires - now) / DAY;
        if expired {
            lines.push("\nاشتراک شما منقضی شده است.".into());
        } else if days > 0 {
            lines.push(format!("زمان باقیمانده: {days} روز"));
        }
        lines.push(
            "\nموجودی حساب خود را شارژ کنید و تمدید خودکار را دوباره فعال کنید، یا اشتراک را دستی تمدید کنید.".into(),
        );
    }
    lines.join("\n")
}

/// Yesterday's renewals, for the admins.
pub async fn daily_report() -> laravel::Result<Value> {
    let yesterday = calendar::today() - DAY;
    let Some((day, [count, revenue])) = counters(yesterday) else {
        return Err(laravel::abort(500));
    };
    let count = cache::get::<i64>(&count).await?.unwrap_or(0);
    let revenue = cache::get::<i64>(&revenue).await?.unwrap_or(0);
    if count > 0 {
        let text = format!(
            "گزارش روزانه تمدید خودکار ({})\nتعداد تمدید موفق: {count}\nمجموع درآمد: {} تومان",
            calendar::jalali(yesterday),
            money(revenue)
        );
        if let Err(error) = platform::notify_admins_telegram(&text).await {
            tracing::warn!(%error, "The renewal report was not sent");
        }
    }
    Ok(json!({ "day": day, "count": count, "revenue": revenue }))
}

/// Whether the renewals run, and who will not be renewed because their wallet is short.
pub async fn health() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let last_run = cache::get::<i64>("renewal_last_run").await?;
    let last_success = cache::get::<i64>("renewal_last_success").await?;
    if last_run.is_none_or(|at| now - at > HOUR) {
        tracing::error!(?last_run, "Automatic renewals are not running");
    } else if last_success.is_none_or(|at| now - at > 2 * HOUR) {
        tracing::warn!(?last_success, "Automatic renewals start but do not finish");
    }
    let healthy = last_run.is_some() && last_success.is_some_and(|at| now - at < 2 * HOUR);
    let at = |at: Option<i64>| at.and_then(calendar::iso8601).unwrap_or_else(|| "never".into());
    let stats = json!({
        "last_run": at(last_run),
        "last_success": at(last_success),
        "health_status": if healthy { "healthy" } else { "degraded" },
    });
    cache::put("renewal_health_check", &now, 24.hours()).await?;
    cache::put("renewal_stats", &stats, 24.hours()).await?;

    let subs = candidates().await?;
    let extras: HashMap<u64, PlanExtra> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.plan_id, extra))
        .collect();
    let plans: HashMap<u64, Plan> = Plan::query()
        .get()
        .await?
        .into_iter()
        .map(|plan| (plan.id, plan))
        .collect();
    let (mut due, mut short) = (0, 0);
    // Who comes up in the next day.
    for sub in subs
        .iter()
        .filter(|sub| Reason::of(sub, now).is_some() || Reason::of(sub, now + DAY).is_some())
    {
        due += 1;
        if let Some((price, _)) = plans
            .get(&sub.plan_id)
            .and_then(|plan| offer(plan, extras.get(&plan.id)))
            && billing::balance(sub.user_id).await? < price
        {
            short += 1;
        }
    }
    let mut report = stats;
    report["opted_in"] = json!(subs.len());
    report["due_soon"] = json!(due);
    report["insufficient_balance"] = json!(short);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_renewed_in_its_last_hour_its_last_megabytes_or_the_week_after() {
        let now = 1_800_000_000;
        let reason = |expires: i64, left: i64| Reason::at(expires, left, now);
        assert_eq!(reason(0, 0), None);
        assert_eq!(reason(now + 10 * DAY, BYTES_PER_GB), None);
        assert_eq!(reason(now + 10 * DAY, 150 * MB), Some(Reason::Megabytes(150)));
        assert_eq!(reason(now + 10 * DAY, -5 * MB), Some(Reason::Megabytes(0)));
        assert_eq!(reason(now + 1800, BYTES_PER_GB), Some(Reason::Minutes(30)));
        assert_eq!(reason(now, 0), Some(Reason::Expired));
        assert_eq!(reason(now - RECOVERY, BYTES_PER_GB), Some(Reason::Expired));
        assert_eq!(reason(now - RECOVERY - 1, 0), None);
    }
}
