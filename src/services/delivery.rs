//! What a customer gets for a paid order: a plan, at once or queued behind the one that still runs.
//!
//! PHP Irboard's `OrderService::openOnce`, `CustomPlanService::activate` and `ActivateReservedPlans`.

use crate::models::{Order, OrderExtra, Plan, PlanExtra, Posting, ReservedPlan, Subscription, UserGroup};
use crate::services::{access, auth_api, commerce, gifts::FixedGift, plan_credit, protocols::BYTES_PER_GB};
use laravel::{
    db,
    model::{create, update},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// A plan with this little left is not worth waiting for: what was bought takes its place.
const LITTLE_LEFT: i64 = 100 * 1024 * 1024;
const HOUR: i64 = 3600;

pub const PACKAGE_PERIOD: &str = "custom_price";
pub const PACKAGE_NAME: &str = "تعرفه دست‌دوز";

fn traffic_left(sub: &Subscription) -> i64 {
    sub.quota_bytes.saturating_sub(sub.used_bytes)
}

/// Whether a plan bought now is queued until this subscription has run out.
pub fn wait_for_plan(sub: &Subscription) -> bool {
    let now = laravel::now().timestamp().as_second();
    sub.expires > now + HOUR && traffic_left(sub) > LITTLE_LEFT
}

/// Whether the queue moves on. A plan that never expires lasts as long as its traffic.
fn has_run_out(sub: Option<&Subscription>, now: i64) -> bool {
    sub.is_none_or(|sub| (sub.expires != 0 && sub.expires <= now + HOUR) || traffic_left(sub) <= LITTLE_LEFT)
}

/// Whether the time of a subscription has not passed, however much traffic is left.
pub fn unexpired(sub: &Subscription, now: i64) -> bool {
    sub.expires == 0 || sub.expires > now
}

/// How long what was bought lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lasts {
    /// Months of the Persian calendar, which subscriptions are sold in.
    Months(i32),
    Days(i64),
    /// Until a moment somebody has chosen; 0 is never, as in a subscription.
    Until(i64),
    Forever,
}

/// What was bought.
#[derive(Clone, Debug)]
pub struct Terms {
    pub plan_id: u64,
    pub quota_bytes: i64,
    pub lasts: Lasts,
    pub group_id: Option<i64>,
    /// 0 is no limit, here and below.
    pub device_limit: i32,
    pub speed_limit: i32,
    /// A renewal is added to the days still left instead of beginning today.
    pub carry_over_days: bool,
}

impl Terms {
    pub fn of_plan(plan: &Plan, extra: Option<&PlanExtra>, lasts: Lasts) -> Self {
        Self {
            plan_id: plan.id,
            quota_bytes: plan.quota_gib.saturating_mul(BYTES_PER_GB),
            lasts,
            group_id: extra.and_then(|extra| extra.group_id),
            device_limit: extra.and_then(|extra| extra.device_limit).unwrap_or(0),
            speed_limit: extra.and_then(|extra| extra.speed_limit).unwrap_or(0),
            carry_over_days: extra.is_some_and(|extra| extra.carry_over_days),
        }
    }

    /// What an order's plan and period give today, or what its snapshot says was paid for.
    pub async fn resolve(mut plan_id: u64, period: &str, snapshot: Option<&str>) -> laravel::Result<Self> {
        if let Some(raw) = snapshot {
            if let Some(package) = Package::read(raw) {
                return Ok(package.terms(plan_id));
            }
            if let Some(gift) = FixedGift::read(raw) {
                plan_id = gift.plan_id(period).await?;
            }
        }
        let plan = Plan::find(plan_id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "پلن این سفارش یافت نشد."))?;
        let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
        let lasts = match period {
            "onetime_price" => Lasts::Forever,
            _ => Lasts::Months(commerce::period_months(period).unwrap_or(plan.months)),
        };
        Ok(Self::of_plan(&plan, extra.as_ref(), lasts))
    }
}

/// A tailored package, as its order keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub volume_gb: i64,
    pub duration_days: i64,
    pub group_id: Option<i64>,
    pub device_limit: i32,
    pub speed_limit: i32,
}

impl Package {
    /// PHP Irboard keeps the limits under `access`; the first orders of this panel had them side by
    /// side with the volume.
    pub fn read(raw: &str) -> Option<Self> {
        let snapshot: Value = serde_json::from_str(raw).ok()?;
        if snapshot["kind"] == "fixed_gift" {
            return None;
        }
        let limits = snapshot.get("access").unwrap_or(&snapshot);
        let limit = |key: &str| {
            limits[key]
                .as_i64()
                .and_then(|limit| i32::try_from(limit).ok())
                .unwrap_or(0)
                .max(0)
        };
        Some(Self {
            volume_gb: snapshot["volume_gb"].as_i64().filter(|volume| *volume > 0)?,
            duration_days: snapshot["duration_days"].as_i64().filter(|days| *days > 0)?,
            group_id: limits["group_id"].as_i64(),
            device_limit: limit("device_limit"),
            speed_limit: limit("speed_limit"),
        })
    }

    pub fn of(extra: &OrderExtra) -> Option<Self> {
        extra.custom_snapshot.as_deref().and_then(Self::read)
    }

    fn terms(&self, plan_id: u64) -> Terms {
        Terms {
            plan_id,
            quota_bytes: self.volume_gb.saturating_mul(BYTES_PER_GB),
            lasts: Lasts::Days(self.duration_days),
            group_id: self.group_id,
            device_limit: self.device_limit,
            speed_limit: self.speed_limit,
            carry_over_days: false,
        }
    }
}

/// Show an order of a tailored package under its own name, not that of the hidden plan behind it.
pub fn present(shown: &mut Value, package: &Package) {
    shown["is_custom"] = json!(true);
    shown["custom_volume_gb"] = json!(package.volume_gb);
    shown["custom_duration_days"] = json!(package.duration_days);
    shown["plan"] = json!({
        "id": shown["plan_id"],
        "name": PACKAGE_NAME,
        "transfer_enable": package.volume_gb,
        "is_wallet_recharge": false,
    });
}

/// Give a customer what was bought, in place of what runs now. The new allowance is fresh: what has
/// been used counted against the old one.
///
/// `credited` is an order whose price was lowered by what is left of the current plan. That rest has
/// been paid out, so none of it carries over.
pub async fn apply(user_id: u64, terms: &Terms, credited: bool, now: i64) -> laravel::Result<Subscription> {
    let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
    let kept = current.as_ref().filter(|_| !credited);
    let mut quota_bytes = terms.quota_bytes;
    let expires = match terms.lasts {
        Lasts::Forever => {
            // Traffic that does not expire is not lost by buying more of it.
            if let Some(sub) = kept.filter(|sub| sub.expires == 0) {
                quota_bytes = quota_bytes.saturating_add(traffic_left(sub).max(0));
            }
            0
        }
        Lasts::Months(months) => {
            let from = kept
                .filter(|sub| terms.carry_over_days && sub.plan_id == terms.plan_id)
                .map_or(now, |sub| sub.expires.max(now));
            commerce::add_persian_months(from, months)?
        }
        Lasts::Days(days) => now + days * 86_400,
        Lasts::Until(expires) => expires,
    };
    let sub = if let Some(mut sub) = current {
        update!(sub {
            plan_id: terms.plan_id,
            expires,
            quota_bytes,
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        sub
    } else {
        create!(Subscription {
            user_id,
            plan_id: terms.plan_id,
            expires,
            quota_bytes,
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?
    };
    let mut profile = auth_api::ensure_profile(user_id).await?;
    update!(profile {
        group_id: terms.group_id,
        device_limit: terms.device_limit,
        speed_limit: terms.speed_limit,
    })
    .await?;
    access::issue(user_id, false).await?;
    sync_grants(&sub).await?;
    Ok(sub)
}

/// Start an account on a plan by hand: a trial, a reseller's sale, an admin's form. Nothing of what
/// it had before is kept.
pub async fn hand_out(
    user_id: u64,
    plan: &Plan,
    lasts: Lasts,
    quota_bytes: Option<i64>,
) -> laravel::Result<Subscription> {
    let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
    let mut terms = Terms::of_plan(plan, extra.as_ref(), lasts);
    if let Some(quota_bytes) = quota_bytes {
        terms.quota_bytes = quota_bytes.max(0);
    }
    apply(user_id, &terms, true, laravel::now().timestamp().as_second()).await
}

/// Move a running subscription to another plan, and the account to that plan's group. The time, the
/// allowance and what has been used stay as they are.
pub async fn switch_plan(sub: &mut Subscription, plan_id: u64) -> laravel::Result<()> {
    let group_id = PlanExtra::first_where(PlanExtra::plan_id.eq(plan_id))
        .await?
        .and_then(|extra| extra.group_id);
    let mut profile = auth_api::ensure_profile(sub.user_id).await?;
    update!(sub { plan_id }).await?;
    update!(profile { group_id }).await?;
    Ok(())
}

/// Groups bought by the gigabyte last as long as the plan they were bought to go with.
pub async fn sync_grants(sub: &Subscription) -> laravel::Result<()> {
    update!(
        UserGroup::query().filter(UserGroup::user_id.eq(sub.user_id) & UserGroup::is_paid.eq(true)) {
            expired_at: (sub.expires > 0).then_some(sub.expires),
        }
    )
    .await?;
    Ok(())
}

/// Move the end of a subscription, and of what was bought to go with it.
pub async fn set_expiry(sub: &mut Subscription, expires: i64) -> laravel::Result<()> {
    update!(sub { expires }).await?;
    sync_grants(sub).await
}

/// Deliver a paid order of a plan or a tailored package.
pub(super) async fn deliver(order: &Order, extra: Option<&mut OrderExtra>, now: i64) -> laravel::Result<()> {
    let current = Subscription::first_where(Subscription::user_id.eq(order.user_id)).await?;
    let period = extra.as_ref().map_or("", |extra| extra.period.as_str()).to_owned();
    if period == "reset_price" {
        if let Some(mut sub) = current {
            update!(sub {
                used_bytes: 0_i64,
                uploaded: 0_i64,
            })
            .await?;
        }
        return Ok(());
    }
    let snapshot = extra.as_ref().and_then(|extra| extra.custom_snapshot.clone());
    let credited = extra
        .as_ref()
        .map_or_else(Vec::new, |extra| plan_credit::order_ids(extra));
    let terms = Terms::resolve(order.plan_id, &period, snapshot.as_deref()).await?;

    // An order that was priced as a change has the unused rest of the current plan taken off its
    // price already: queueing it would let the customer use that rest as well.
    if credited.is_empty() && current.as_ref().is_some_and(wait_for_plan) {
        // How many may wait is checked when an order is placed; money that has come in is never
        // turned away.
        create!(ReservedPlan {
            user_id: order.user_id,
            order_id: Some(order.id as i64),
            plan_id: terms.plan_id as i64,
            period: &period,
            quota_bytes: terms.quota_bytes,
            duration_days: match terms.lasts {
                Lasts::Months(months) => months * 30,
                Lasts::Days(days) => days as i32,
                Lasts::Until(_) | Lasts::Forever => 0,
            },
            custom_snapshot: snapshot,
            status: 0_i32,
            activated_at: None::<i64>,
        })
        .await?;
        return Ok(());
    }

    if !credited.is_empty() {
        update!(
            Order::query().filter(Order::user_id.eq(order.user_id) & Order::id.is_in(credited.iter().copied())) {
                status: "discounted",
            }
        )
        .await?;
    }
    if let Some(refund) = extra
        .as_ref()
        .map(|extra| extra.refund_amount)
        .filter(|refund| *refund > 0)
    {
        create!(Posting {
            user_id: order.user_id,
            amount: refund,
            reference: &format!("order_surplus:{}", order.id),
        })
        .await?;
    }
    apply(order.user_id, &terms, !credited.is_empty(), now).await?;
    if let Some(extra) = extra.filter(|extra| Package::of(extra).is_some()) {
        plan_credit::close_before_package(order.user_id, extra, now).await?;
    }
    Ok(())
}

/// Whether an opened order's plan waits for the current subscription to run out.
pub async fn is_reserved(order_id: u64) -> laravel::Result<bool> {
    ReservedPlan::query()
        .filter(ReservedPlan::order_id.eq(Some(order_id as i64)) & ReservedPlan::status.eq(0_i32))
        .exists()
        .await
}

/// Begin the oldest queued plan of every customer whose current one has run out. Each begins with
/// what its plan gives now, unless its order kept the terms it was bought for.
pub async fn activate_due() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let mut oldest = Vec::new();
    let mut seen = HashSet::new();
    for item in ReservedPlan::query()
        .filter(ReservedPlan::status.eq(0_i32))
        .order_by(ReservedPlan::id.asc())
        .get()
        .await?
    {
        if seen.insert(item.user_id) {
            oldest.push(item);
        }
    }
    let mut activated = 0;
    // Most of them wait for months: the current plans are read many at a time.
    for some in oldest.chunks(500) {
        let subs: HashMap<u64, Subscription> = Subscription::query()
            .filter(Subscription::user_id.is_in(some.iter().map(|item| item.user_id)))
            .get()
            .await?
            .into_iter()
            .map(|sub| (sub.user_id, sub))
            .collect();
        for item in some {
            if !has_run_out(subs.get(&item.user_id), now) {
                continue;
            }
            match Box::pin(activate(item.id, now)).await {
                Ok(true) => activated += 1,
                Ok(false) => {}
                // One plan that cannot be delivered does not hold up everybody else's.
                Err(error) => tracing::error!(reservation = item.id, %error, "A queued plan could not begin"),
            }
        }
    }
    Ok(activated)
}

async fn activate(id: u64, now: i64) -> laravel::Result<bool> {
    db::transaction(async |_| {
        let mut item = ReservedPlan::find_or_fail(id).await?;
        let current = Subscription::first_where(Subscription::user_id.eq(item.user_id)).await?;
        if item.status != 0 || !has_run_out(current.as_ref(), now) {
            return Ok(false);
        }
        // Gifts redeemed in the first versions of this panel had no order.
        let mut extra = None;
        if let Some(order_id) = item.order_id {
            let paid = Order::find(order_id as u64)
                .await?
                .is_some_and(|order| order.user_id == item.user_id && commerce::order_status_code(&order.status) == 3);
            if !paid {
                return Ok(false);
            }
            extra = OrderExtra::first_where(OrderExtra::order_id.eq(order_id as u64)).await?;
        }
        let terms = Terms::resolve(item.plan_id as u64, &item.period, item.custom_snapshot.as_deref()).await?;
        // What was queued is a new plan: nothing of the old one is added to it.
        apply(item.user_id, &terms, true, now).await?;
        update!(item {
            plan_id: terms.plan_id as i64,
            status: 1_i32,
            activated_at: Some(now),
        })
        .await?;
        if let Some(extra) = extra.as_mut().filter(|extra| Package::of(extra).is_some()) {
            plan_credit::close_before_package(item.user_id, extra, now).await?;
        }
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_read_from_both_forms() {
        let package = Package {
            volume_gb: 40,
            duration_days: 30,
            group_id: Some(7),
            device_limit: 2,
            speed_limit: 0,
        };
        for raw in [
            r#"{"kind":"custom-quote-v1","volume_gb":40,"duration_days":30,"group_id":7,"device_limit":2,"speed_limit":0}"#,
            r#"{"version":1,"volume_gb":40,"duration_days":30,"access":{"group_id":7,"device_limit":2,"speed_limit":null}}"#,
        ] {
            assert_eq!(Package::read(raw).as_ref(), Some(&package), "{raw}");
        }
        for raw in [
            "",
            "{}",
            r#"{"volume_gb":0,"duration_days":30}"#,
            r#"{"kind":"fixed_gift","volume_gb":1,"duration_days":1}"#,
        ] {
            assert_eq!(Package::read(raw), None, "{raw}");
        }
    }
}
