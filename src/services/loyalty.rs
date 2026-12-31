//! Loyalty points, PHP Irboard's `LoyaltyService`.
//!
//! Every toman paid earns points, purchases in a row earn a bonus, and points buy traffic, days, a
//! discount code, or an order itself. All of an account's changes are written in `loyalty_logs`.

use crate::models::{CardPayment, Coupon, LoyaltyLog, Order, OrderExtra, Subscription, User, UserProfile};
use crate::services::{
    auth_api, commerce, commissions, delivery, payments::money, platform, protocols::BYTES_PER_GB, settings,
};
use laravel::{
    db,
    model::{create, update},
    time::ToSpan,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// How long after the end of a plan its owner may buy the next one without breaking the run.
const STREAK_GAP: i64 = 2 * DAY;
const DAY: i64 = 86_400;
const COUPON_DAYS: i64 = 30;
/// What points buy, and in which sizes: gigabytes, days, and a discount code for so many points.
const PACKS: [(&str, [i64; 3]); 3] = [("gb", [1, 5, 10]), ("day", [1, 7, 30]), ("coupon", [250, 500, 1000])];
/// Without the letters and digits that are taken for each other.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const PAGE: u64 = 10;

fn refuse(why: impl Into<String>) -> laravel::Error {
    laravel::abort_with(422, why.into())
}

/// The panel's loyalty settings.
#[derive(Clone, Debug)]
pub struct Rules {
    pub enabled: bool,
    toman_per_point: i64,
    /// What one point is worth when it is spent; 0 when codes and orders cannot be paid with them.
    pub point_toman: i64,
    gb_points: i64,
    day_points: i64,
    daily_limit: i64,
    streak3: i64,
    streak6: i64,
}

impl Rules {
    pub async fn read() -> laravel::Result<Self> {
        async fn number(key: &str, default: i64) -> laravel::Result<i64> {
            Ok(settings::get_i64(key, default).await?.max(0))
        }
        let worth = number("loyalty_coupon_toman", 40).await?;
        Ok(Self {
            enabled: settings::get_bool("loyalty_enable", false).await?,
            toman_per_point: number("loyalty_toman_per_point", 1000).await?.max(1),
            point_toman: number("loyalty_point_toman", worth).await?,
            gb_points: number("loyalty_gb_points", 100).await?,
            day_points: number("loyalty_day_points", 150).await?,
            daily_limit: number("loyalty_daily_limit", 3).await?,
            streak3: number("loyalty_streak3_points", 100).await?,
            streak6: number("loyalty_streak6_points", 300).await?,
        })
    }

    /// The points an order is worth once it is open; negative when it gave back more than it took.
    /// A top-up earns nothing: its points come when the wallet is spent.
    pub(super) fn points_for(&self, order: &Order, extra: &OrderExtra) -> i64 {
        if extra.order_type == 9 {
            return 0;
        }
        (order.amount + extra.balance_amount - extra.refund_amount) / self.toman_per_point
    }

    /// The bonus for the n-th purchase in a row: the 3rd and the 6th, then again from the start.
    pub(super) fn streak_bonus(&self, streak: i32) -> i64 {
        match (streak - 1).rem_euclid(6) {
            2 if streak > 0 => self.streak3,
            5 if streak > 0 => self.streak6,
            _ => 0,
        }
    }

    /// What a pack costs, `None` when it is not on offer.
    fn cost(&self, kind: &str, size: i64) -> Option<i64> {
        let (_, sizes) = PACKS.iter().find(|(name, _)| *name == kind)?;
        if !sizes.contains(&size) {
            return None;
        }
        match kind {
            "gb" => (self.gb_points > 0).then(|| self.gb_points * size),
            "day" => (self.day_points > 0).then(|| self.day_points * size),
            _ => (self.point_toman > 0).then_some(size),
        }
    }

    fn rewards(&self) -> Vec<Value> {
        let mut rewards = Vec::new();
        for (kind, sizes) in PACKS {
            for size in sizes {
                let Some(cost) = self.cost(kind, size) else { continue };
                let mut reward = json!({ "type": kind, "size": size, "cost": cost });
                if kind == "coupon" {
                    reward["value"] = json!(size * self.point_toman);
                }
                rewards.push(reward);
            }
        }
        rewards
    }

    /// An account's run of purchases as it stands: 0 once it has lapsed, and what comes next.
    fn streak(&self, profile: &UserProfile, sub: Option<&Subscription>, now: i64) -> Value {
        let count = if continues(sub.map(|sub| sub.expires), now) {
            profile.loyalty_streak
        } else {
            0
        };
        let step = count % 6;
        let remaining = if step < 3 { 3 } else { 6 } - step;
        json!({
            "count": count,
            "remaining": remaining,
            "next_bonus": self.streak_bonus(count + remaining),
            "gap_days": STREAK_GAP / DAY,
        })
    }
}

/// Whether an order counts as a purchase in a run: something was paid for a plan, in money or in
/// points.
pub(super) fn counts_for_streak(order: &Order, extra: &OrderExtra) -> bool {
    !extra.is_gift
        && extra.order_type != 9
        && !matches!(extra.period.as_str(), "deposit" | "reset_price" | "product")
        && order.amount + extra.balance_amount + extra.loyalty_amount > 0
}

/// Whether a purchase placed at `at` continues the run: the plan before it, given by its end
/// (0 is never), had not been over for long.
pub(super) fn continues(prior: Option<i64>, at: i64) -> bool {
    prior.is_some_and(|expires| expires == 0 || expires >= at - STREAK_GAP)
}

/// Write a change of an account's points.
pub(super) async fn change(
    profile: &mut UserProfile,
    points: i64,
    reason: &str,
    detail: &str,
    order_id: Option<u64>,
) -> laravel::Result<i64> {
    let balance = profile.loyalty_points + points;
    update!(profile {
        loyalty_points: balance,
    })
    .await?;
    create!(LoyaltyLog {
        user_id: profile.user_id,
        points,
        balance_after: balance,
        reason,
        reference: detail,
        order_id: order_id.map(|id| id as i64),
        meta_json: "{}",
    })
    .await?;
    Ok(balance)
}

/// Award (or take back) the points of an order that was just opened, and count it in the account's
/// run of purchases, once each. `prior` is the subscription from before the order took effect. A
/// failure here is logged; it never undoes the order.
pub(super) async fn after_open(order: &Order, extra: &OrderExtra, prior: Option<&Subscription>) {
    let prior = prior.map(|sub| sub.expires);
    let awarded = Box::pin(db::transaction(async |_| award(order, extra, prior).await)).await;
    if let Err(error) = awarded {
        tracing::warn!(order_id = order.id, %error, "Loyalty points were not awarded");
    }
}

async fn award(order: &Order, extra: &OrderExtra, prior: Option<i64>) -> laravel::Result<()> {
    let rules = Rules::read().await?;
    if !rules.enabled {
        return Ok(());
    }
    let points = rules.points_for(order, extra);
    let streakable = counts_for_streak(order, extra);
    if points == 0 && !streakable {
        return Ok(());
    }
    let mut profile = auth_api::ensure_profile(order.user_id).await?;
    let mut lines = Vec::new();
    if points != 0 && !is_awarded(order.id).await? {
        change(&mut profile, points, "order", &extra.trade_no, Some(order.id)).await?;
        lines.push(if points > 0 {
            format!("🎁 {} امتیاز وفاداری برای این خرید گرفتید.", money(points))
        } else {
            format!(
                "ℹ️ چون بخشی از مبلغ یک سفارش به کیف پول شما برگشت، {} امتیاز وفاداری کم شد.",
                money(-points)
            )
        });
    }
    // Orders are counted in the order they were placed in, so none is counted twice.
    if streakable && order.id as i64 > profile.loyalty_streak_order {
        let streak = if continues(prior, order.created_at.as_second()) {
            profile.loyalty_streak + 1
        } else {
            1
        };
        update!(profile {
            loyalty_streak: streak,
            loyalty_streak_order: order.id as i64,
        })
        .await?;
        let bonus = rules.streak_bonus(streak);
        if bonus > 0 {
            let detail = format!("{} #{streak}", extra.trade_no);
            change(&mut profile, bonus, "streak", &detail, None).await?;
            lines.push(format!(
                "🔥 {} خرید پشت‌سرهم: {} امتیاز جایزه گرفتید.",
                ordinal(streak),
                money(bonus)
            ));
        }
    }
    notify(&profile, lines).await
}

async fn is_awarded(order_id: u64) -> laravel::Result<bool> {
    LoyaltyLog::query()
        .filter(LoyaltyLog::order_id.eq(Some(order_id as i64)))
        .exists()
        .await
}

fn ordinal(n: i32) -> String {
    const WORDS: [&str; 12] = [
        "اولین",
        "دومین",
        "سومین",
        "چهارمین",
        "پنجمین",
        "ششمین",
        "هفتمین",
        "هشتمین",
        "نهمین",
        "دهمین",
        "یازدهمین",
        "دوازدهمین",
    ];
    match usize::try_from(n - 1).ok().and_then(|index| WORDS.get(index)) {
        Some(word) => (*word).to_owned(),
        None => format!("{n}ام"),
    }
}

/// Tell the account's Telegram chat what changed, once the change is committed.
pub(super) async fn notify(profile: &UserProfile, mut lines: Vec<String>) -> laravel::Result<()> {
    let Some(chat) = profile.telegram_id.filter(|_| !lines.is_empty()) else {
        return Ok(());
    };
    lines.push(format!("موجودی امتیاز شما: {}", money(profile.loyalty_points)));
    lines.push(
        "\nاز دکمه «⭐ امتیاز من» در ربات می‌توانید امتیاز را به حجم، روز یا کد تخفیف تبدیل کنید یا با آن اشتراک بخرید."
            .into(),
    );
    let text = lines.join("\n");
    db::after_commit(move || async move {
        let sent = laravel::task::background(async move {
            if let Err(error) = platform::send_telegram_text(chat, &text).await {
                tracing::warn!(%error, "A loyalty notice was not sent");
            }
            Ok(())
        });
        if let Err(error) = sent {
            tracing::warn!(%error, "A loyalty notice was not sent");
        }
        Ok(())
    })
    .await
}

/// An order that is cancelled gives its points back. It keeps the number, which tells a payment that
/// arrives late to go to the wallet.
pub(super) async fn give_back(order: &Order, extra: &OrderExtra) -> laravel::Result<()> {
    if extra.loyalty_points <= 0 {
        return Ok(());
    }
    let mut profile = auth_api::ensure_profile(order.user_id).await?;
    change(&mut profile, extra.loyalty_points, "refund", &extra.trade_no, None).await?;
    Ok(())
}

/// What the app and the pages show of an account's points.
pub async fn info(user_id: u64) -> laravel::Result<Value> {
    let rules = Rules::read().await?;
    let mut info = json!({
        "enabled": rules.enabled,
        "points": 0,
        "toman_per_point": rules.toman_per_point,
        "rewards": [],
        "daily_limit": rules.daily_limit,
        "redeemed_today": 0,
        "coupon_days": COUPON_DAYS,
        "point_toman": 0,
        "pay_enabled": false,
        "streak": null,
        "streak_bonus": { "3": rules.streak3, "6": rules.streak6 },
    });
    if rules.enabled {
        let profile = auth_api::ensure_profile(user_id).await?;
        let sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        info["points"] = json!(profile.loyalty_points);
        info["rewards"] = json!(rules.rewards());
        info["redeemed_today"] = json!(redeemed_today(user_id).await?);
        info["point_toman"] = json!(rules.point_toman);
        info["pay_enabled"] = json!(rules.point_toman > 0 && !profile.is_staff);
        info["streak"] = rules.streak(&profile, sub.as_ref(), laravel::now().timestamp().as_second());
    }
    Ok(info)
}

/// How many rewards an account took in the last 24 hours.
async fn redeemed_today(user_id: u64) -> laravel::Result<i64> {
    let yesterday = laravel::now() - 24.hours();
    let count = LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(user_id) & LoyaltyLog::created_at.gt(yesterday))
        .filter(LoyaltyLog::reason.is_in(PACKS.map(|(kind, _)| kind)))
        .count()
        .await?;
    Ok(count as i64)
}

/// One page of an account's history, newest first.
pub async fn history(user_id: u64, page: u64, per_page: Option<u64>) -> laravel::Result<Value> {
    let per_page = per_page.unwrap_or(PAGE).max(1);
    let rows = LoyaltyLog::query().filter(LoyaltyLog::user_id.eq(user_id));
    let total = rows.clone().count().await? as u64;
    let pages = total.div_ceil(per_page).max(1);
    let page = page.clamp(1, pages);
    let rows = rows
        .order_by(LoyaltyLog::id.desc())
        .offset((page - 1) * per_page)
        .limit(per_page)
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "points": row.points,
                "balance": row.balance_after,
                "type": row.reason,
                "detail": row.reference,
                "created_at": row.created_at.as_second(),
            })
        })
        .collect();
    Ok(json!({ "data": data, "total": total, "page": page, "pages": pages }))
}

/// Spend points on one pack, and say what was given.
pub async fn redeem(user_id: u64, kind: &str, size: i64) -> laravel::Result<Value> {
    let rules = Rules::read().await?;
    if !rules.enabled {
        return Err(refuse("امتیاز وفاداری در حال حاضر فعال نیست."));
    }
    let cost = rules
        .cost(kind, size)
        .ok_or_else(|| refuse("این جایزه در حال حاضر ارائه نمی‌شود."))?;
    db::transaction(async |_| {
        let mut profile = auth_api::ensure_profile(user_id).await?;
        if profile.banned {
            return Err(refuse("حساب شما در دسترس نیست."));
        }
        let limit = rules.daily_limit;
        if limit > 0 && redeemed_today(user_id).await? >= limit {
            return Err(refuse(format!(
                "در ۲۴ ساعت گذشته {limit} بار امتیاز خرج کرده‌اید؛ کمی بعد دوباره امتحان کنید."
            )));
        }
        if profile.loyalty_points < cost {
            return Err(refuse(format!(
                "امتیاز کافی نیست: این جایزه {} امتیاز می‌خواهد و شما {} امتیاز دارید.",
                money(cost),
                money(profile.loyalty_points)
            )));
        }
        let now = laravel::now().timestamp().as_second();
        let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let running = sub.as_mut().filter(|sub| delivery::unexpired(sub, now));
        let mut given = json!({ "type": kind, "size": size, "cost": cost });
        let detail = match kind {
            "gb" => {
                let sub = running.ok_or_else(|| refuse("برای گرفتن حجم اضافه باید اشتراک فعال داشته باشید."))?;
                let quota_bytes = sub.quota_bytes.saturating_add(size * BYTES_PER_GB);
                update!(sub { quota_bytes }).await?;
                format!("{size} GB")
            }
            "day" => {
                let sub = running
                    .filter(|sub| sub.expires != 0)
                    .ok_or_else(|| refuse("برای افزودن روز باید اشتراک زمان‌دارِ فعال داشته باشید."))?;
                let expires = sub.expires + size * DAY;
                delivery::set_expiry(sub, expires).await?;
                format!("{size} days")
            }
            _ => {
                let coupon = issue_coupon(user_id, size * rules.point_toman, now).await?;
                given["code"] = json!(coupon.code);
                given["value"] = json!(coupon.value);
                given["ends_at"] = json!(coupon.ended_at);
                coupon.code
            }
        };
        given["balance"] = json!(change(&mut profile, -cost, kind, &detail, None).await?);
        given["transfer_enable"] = json!(sub.as_ref().map_or(0, |sub| sub.quota_bytes));
        given["expired_at"] = json!(sub.as_ref().and_then(|sub| (sub.expires != 0).then_some(sub.expires)));
        Ok(given)
    })
    .await
}

async fn issue_coupon(user_id: u64, value: i64, now: i64) -> laravel::Result<Coupon> {
    let code = loop {
        let random = Uuid::new_v4().into_bytes();
        let code: String = random
            .iter()
            .take(8)
            .map(|byte| char::from(CODE_ALPHABET[usize::from(*byte) % CODE_ALPHABET.len()]))
            .collect();
        let code = format!("LP{code}");
        if !Coupon::query().filter(Coupon::code.eq(&code)).exists().await? {
            break code;
        }
    };
    create!(Coupon {
        code: &code,
        name: "امتیاز وفاداری",
        coupon_type: 1_i32,
        value,
        show: true,
        limit_use: Some(1_i32),
        limit_use_with_user: Some(1_i32),
        limit_plan_ids: "[]",
        limit_period: "[]",
        owner_user_id: Some(user_id as i64),
        is_gift: false,
        used_count: 0_i32,
        started_at: now,
        ended_at: now + COUPON_DAYS * DAY,
    })
    .await
}

/// A gateway link or a card-to-card request was made for the amount as it is. Changing it under the
/// payment would make the two disagree.
async fn payment_started(extra: &OrderExtra) -> laravel::Result<bool> {
    Ok(extra.payment_id.is_some()
        || CardPayment::query()
            .filter(CardPayment::trade_no.eq(&extra.trade_no))
            .exists()
            .await?)
}

async fn own_order(user_id: u64, trade_no: &str) -> laravel::Result<(Order, OrderExtra)> {
    let gone = || laravel::abort_with(404, "سفارش یافت نشد.");
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(gone)?;
    let order = Order::find(extra.order_id)
        .await?
        .filter(|order| order.user_id == user_id)
        .ok_or_else(gone)?;
    Ok((order, extra))
}

/// Why points cannot pay towards this order now.
async fn pay_problem(
    rules: &Rules,
    order: &Order,
    extra: &OrderExtra,
    profile: &UserProfile,
) -> laravel::Result<Option<&'static str>> {
    Ok(if !rules.enabled || rules.point_toman <= 0 {
        Some("پرداخت با امتیاز در حال حاضر فعال نیست.")
    } else if order.status != "pending" {
        Some("این سفارش دیگر در انتظار پرداخت نیست.")
    } else if extra.period == "deposit" || extra.order_type == 9 {
        Some("شارژ کیف پول با امتیاز ممکن نیست.")
    } else if extra.is_gift {
        Some("خرید هدیه با امتیاز ممکن نیست.")
    } else if extra.product_id.is_some() {
        Some("این سفارش با امتیاز پرداخت نمی‌شود.")
    } else if profile.is_staff {
        Some("حساب‌های کارمند با امتیاز خرید نمی‌کنند.")
    } else if order.amount <= 0 {
        Some("مبلغی برای پرداخت باقی نمانده است.")
    } else if payment_started(extra).await? {
        Some("پرداخت این سفارش شروع شده است؛ برای استفاده از امتیاز، سفارش را لغو و دوباره ثبت کنید.")
    } else if profile.loyalty_points <= 0 {
        Some("امتیازی برای پرداخت ندارید.")
    } else {
        None
    })
}

/// Pay what is left of a pending order with points: all of it when they are enough, otherwise every
/// point, and the customer pays the rest. A second tap finds the order as it is.
pub async fn pay_order(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    let rules = Rules::read().await?;
    db::transaction(async |_| {
        let (mut order, mut extra) = own_order(user_id, trade_no).await?;
        let mut profile = auth_api::ensure_profile(user_id).await?;
        if profile.banned {
            return Err(refuse("حساب شما در دسترس نیست."));
        }
        if extra.loyalty_points > 0 && order.status == "pending" {
            return Ok(order_money(&order, &extra, &profile));
        }
        if let Some(why) = pay_problem(&rules, &order, &extra, &profile).await? {
            return Err(refuse(why));
        }
        let before = order.amount;
        let needed = (before as u64).div_ceil(rules.point_toman as u64) as i64;
        let points = profile.loyalty_points.min(needed);
        let amount = before.min(points.saturating_mul(rules.point_toman));
        let due = before - amount;
        let commission = (extra.commission_balance as f64 * (due as f64 / before as f64)).round() as i64;
        update!(order { amount: due }).await?;
        update!(extra {
            loyalty_points: points,
            loyalty_amount: amount,
            commission_balance: commission,
        })
        .await?;
        change(&mut profile, -points, "pay", trade_no, None).await?;
        Ok(order_money(&order, &extra, &profile))
    })
    .await
}

/// Take the points off a pending order again, before its payment starts.
pub async fn unpay_order(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    db::transaction(async |_| {
        let (mut order, mut extra) = own_order(user_id, trade_no).await?;
        let mut profile = auth_api::ensure_profile(user_id).await?;
        let points = extra.loyalty_points;
        if points <= 0 {
            return Ok(order_money(&order, &extra, &profile));
        }
        if order.status != "pending" {
            return Err(refuse("این سفارش دیگر در انتظار پرداخت نیست."));
        }
        if payment_started(&extra).await? {
            return Err(refuse(
                "پرداخت این سفارش شروع شده است؛ برای برگرداندن امتیاز، سفارش را لغو کنید.",
            ));
        }
        let due = order.amount + extra.loyalty_amount;
        let share = commissions::on(user_id, due).await?;
        update!(order { amount: due }).await?;
        update!(extra {
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
            invite_user_id: share.inviter,
            commission_balance: share.amount,
        })
        .await?;
        change(&mut profile, points, "unpay", trade_no, None).await?;
        Ok(order_money(&order, &extra, &profile))
    })
    .await
}

fn order_money(order: &Order, extra: &OrderExtra, profile: &UserProfile) -> Value {
    json!({
        "trade_no": extra.trade_no,
        "total_amount": order.amount,
        "balance_amount": extra.balance_amount,
        "loyalty_points": extra.loyalty_points,
        "loyalty_amount": extra.loyalty_amount,
        "points": profile.loyalty_points,
    })
}

/// An admin's correction, recorded like any other change. Returns the new balance.
pub async fn adjust(user_id: u64, points: i64, note: &str) -> laravel::Result<i64> {
    if points == 0 {
        return Err(refuse("مقدار تغییر نمی‌تواند صفر باشد."));
    }
    if points.abs() > 100_000_000 {
        return Err(refuse("مقدار تغییر بیش از اندازه بزرگ است."));
    }
    db::transaction(async |_| {
        if !User::query().filter(User::id.eq(user_id)).exists().await? {
            return Err(laravel::abort_with(404, "کاربر یافت نشد."));
        }
        let mut profile = auth_api::ensure_profile(user_id).await?;
        let note: String = note.trim().chars().take(255).collect();
        change(&mut profile, points, "admin", &note, None).await
    })
    .await
}

/// How an admin's correction is signed in the account's history.
pub fn admin_note(admin: u64, note: &str) -> String {
    let note: String = note.trim().chars().take(200).collect();
    if note.is_empty() {
        format!("admin #{admin}")
    } else {
        format!("admin #{admin}: {note}")
    }
}

/// Whether an order was opened, and not only paid late into the wallet.
pub(super) fn opened(order: &Order) -> bool {
    commerce::order_status_code(&order.status) == 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules {
            enabled: true,
            toman_per_point: 1000,
            point_toman: 40,
            gb_points: 100,
            day_points: 0,
            daily_limit: 3,
            streak3: 100,
            streak6: 300,
        }
    }

    #[test]
    fn the_third_and_the_sixth_purchase_in_a_row_earn_a_bonus() {
        let bonuses: Vec<i64> = (0..=12).map(|n| rules().streak_bonus(n)).collect();
        assert_eq!(bonuses, [0, 0, 0, 100, 0, 0, 300, 0, 0, 100, 0, 0, 300]);
    }

    #[test]
    fn a_run_goes_on_for_two_days_after_a_plan_has_ended() {
        let now = 1_000 * DAY;
        for (prior, goes_on) in [
            (None, false),
            (Some(0), true),
            (Some(now + DAY), true),
            (Some(now - 2 * DAY), true),
            (Some(now - 2 * DAY - 1), false),
        ] {
            assert_eq!(continues(prior, now), goes_on, "{prior:?}");
        }
    }

    #[test]
    fn packs_without_a_price_are_not_on_offer() {
        let rules = rules();
        assert_eq!(rules.cost("gb", 5), Some(500));
        assert_eq!(rules.cost("coupon", 250), Some(250));
        for (kind, size) in [("gb", 2), ("day", 7), ("coupon", 1), ("car", 1)] {
            assert_eq!(rules.cost(kind, size), None, "{kind} {size}");
        }
        let kinds: Vec<Value> = rules.rewards().iter().map(|reward| reward["type"].clone()).collect();
        assert_eq!(kinds, ["gb", "gb", "gb", "coupon", "coupon", "coupon"]);
        assert_eq!(rules.rewards()[3]["value"], 10_000);
    }

    #[test]
    fn ordinals_have_words_up_to_the_twelfth() {
        assert_eq!(ordinal(3), "سومین");
        assert_eq!(ordinal(12), "دوازدهمین");
        assert_eq!(ordinal(15), "15ام");
    }
}
