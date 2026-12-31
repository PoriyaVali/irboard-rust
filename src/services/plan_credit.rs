//! What is left of the current plan when a customer changes to another one.
//!
//! PHP Irboard's `OrderService::getSurplusValue`: the unused part of what was paid for the current
//! plan is taken off the price of the new one. The orders it came from are named on the new order,
//! so that they are not counted twice.

use crate::models::{Order, OrderExtra, PlanExtra, ReservedPlan, Subscription};
use crate::services::{commerce, settings};
use laravel::model::update;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const DAY: i64 = 86_400;

#[derive(Debug, PartialEq, Eq)]
pub struct Credit {
    pub amount: i64,
    pub order_ids: Vec<u64>,
}

/// The orders whose rest an order was paid with.
pub fn order_ids(extra: &OrderExtra) -> Vec<u64> {
    extra
        .surplus_order_ids
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(raw).ok())
        .unwrap_or_default()
        .iter()
        .filter_map(|id| id.as_u64().or_else(|| id.as_str()?.parse().ok()))
        .collect()
}

/// An order of the current plan that has been delivered.
struct Purchase {
    id: u64,
    period: String,
    paid: i64,
    /// When what it bought began.
    start: i64,
    /// It waited in the queue first, and replaced what ran before it.
    activated: bool,
    renewal: bool,
}

/// What the current plan is still worth, `None` when nothing of it can be credited.
pub async fn of(sub: &Subscription, now: i64) -> laravel::Result<Option<Credit>> {
    let plan = PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id)).await?;
    if sub.quota_bytes <= 0 || plan.as_ref().is_some_and(|plan| plan.custom_key.is_some()) {
        return Ok(None);
    }
    let purchases = purchases(sub).await?;
    let traffic_left = (sub.quota_bytes - sub.used_bytes.max(0)).max(0);
    if sub.expires == 0 {
        return Ok(purchases
            .iter()
            .find(|purchase| purchase.period == "onetime_price")
            .and_then(|purchase| {
                let amount = i128::from(purchase.paid) * i128::from(traffic_left) / i128::from(sub.quota_bytes);
                (amount > 0).then(|| Credit {
                    amount: amount as i64,
                    order_ids: vec![purchase.id],
                })
            }));
    }
    let carries_over = plan.as_ref().is_some_and(|plan| plan.carry_over_days);
    let (mut paid, mut duration, mut ids) = (0, 0, Vec::new());
    for purchase in purchases {
        let Some(months) = commerce::period_months(&purchase.period) else {
            continue;
        };
        let end = commerce::add_persian_months(purchase.start, months)?;
        if end <= now {
            break;
        }
        duration += end - purchase.start;
        paid += purchase.paid;
        ids.push(purchase.id);
        // Only a renewal that was added to the days left has an earlier order behind it.
        if !carries_over || !purchase.renewal || purchase.activated {
            break;
        }
    }
    let reset = match plan.as_ref().and_then(|plan| plan.reset_traffic_method) {
        Some(method) => i64::from(method),
        None => settings::get_i64("reset_traffic_method", 0).await?,
    };
    let remaining = (sub.expires - now).clamp(0, duration);
    let traffic = traffic_left as f64 / sub.quota_bytes as f64;
    let amount = value(paid, duration, remaining, traffic, reset);
    Ok((amount > 0).then_some(Credit { amount, order_ids: ids }))
}

/// The unused share of `paid`: of the time, and of the traffic that goes with it.
fn value(paid: i64, duration: i64, remaining: i64, traffic: f64, reset: i64) -> i64 {
    if paid <= 0 || duration <= 0 {
        return 0;
    }
    let total = paid as f64;
    let time = remaining as f64 / duration as f64;
    let value = if duration <= 31 * DAY {
        total * time * time.min(traffic)
    } else if reset == 2 {
        // One quota for the whole time: there is no fresh allowance next month.
        total * time.min(traffic)
    } else {
        let cycle = if matches!(reset, 3 | 4) { 365 * DAY } else { 30 * DAY };
        // At the end of a cycle the current allowance still covers a full one.
        let partial = if remaining > 0 { (remaining - 1) % cycle + 1 } else { 0 };
        total * ((remaining - partial) as f64 + (partial as f64).min(cycle as f64 * traffic)) / duration as f64
    };
    total.min(value).floor() as i64
}

/// The delivered orders of the current plan, the one that began last first. A gift for somebody
/// else, what still waits in the queue, and what a tailored package has used up since are not among
/// them.
async fn purchases(sub: &Subscription) -> laravel::Result<Vec<Purchase>> {
    let orders = Order::query()
        .filter(Order::user_id.eq(sub.user_id) & Order::plan_id.eq(sub.plan_id))
        .filter(Order::status.is_in(["paid", "completed"]))
        .get()
        .await?;
    if orders.is_empty() {
        return Ok(Vec::new());
    }
    let closed = closed_orders(sub.user_id).await?;
    let queue: HashMap<u64, ReservedPlan> = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(sub.user_id))
        .get()
        .await?
        .into_iter()
        .filter_map(|item| Some((item.order_id? as u64, item)))
        .collect();
    let mut extras: HashMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(orders.iter().map(|order| order.id)))
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.order_id, extra))
        .collect();
    let mut purchases = Vec::new();
    for order in orders {
        let Some(extra) = extras.remove(&order.id) else {
            continue;
        };
        let item = queue.get(&order.id);
        if extra.order_type == 8
            || extra.custom_snapshot.is_some()
            || closed.contains(&order.id)
            || item.is_some_and(|item| item.status != 1)
        {
            continue;
        }
        let activated_at = item.and_then(|item| item.activated_at);
        // For a plan that never expires only what was paid counts, as in PHP Irboard.
        let changed = if extra.period == "onetime_price" {
            0
        } else {
            extra.surplus_amount - extra.refund_amount
        };
        purchases.push(Purchase {
            id: order.id,
            paid: order.amount + extra.balance_amount + changed,
            start: activated_at
                .or(extra.paid_at)
                .unwrap_or_else(|| order.created_at.as_second()),
            activated: activated_at.is_some(),
            renewal: extra.order_type == 2,
            period: extra.period,
        });
    }
    purchases.sort_by_key(|purchase| std::cmp::Reverse((purchase.start, purchase.id)));
    Ok(purchases)
}

/// The orders whose plans had begun before a customer's tailored package did. The package took their
/// place, so nothing of them is left.
async fn closed_orders(user_id: u64) -> laravel::Result<HashSet<u64>> {
    let packages = OrderExtra::query()
        .join("orders", Order::id.eq(OrderExtra::order_id))
        .filter(Order::user_id.eq(user_id) & OrderExtra::period.eq(crate::services::delivery::PACKAGE_PERIOD))
        .get()
        .await?;
    Ok(packages
        .iter()
        .filter_map(|extra| serde_json::from_str::<Value>(extra.custom_snapshot.as_deref()?).ok())
        .flat_map(|snapshot| {
            let ids = snapshot["consumed_order_ids"].as_array().cloned().unwrap_or_default();
            ids.into_iter().filter_map(|id| id.as_u64())
        })
        .collect())
}

/// A tailored package begins: write on its order which plans it replaces.
pub(super) async fn close_before_package(user_id: u64, package: &mut OrderExtra, now: i64) -> laravel::Result<()> {
    let Some(mut snapshot) = package
        .custom_snapshot
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
    else {
        return Ok(());
    };
    let waiting: HashSet<u64> = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0_i32))
        .get()
        .await?
        .into_iter()
        .filter_map(|item| Some(item.order_id? as u64))
        .collect();
    let mut begun = Order::query()
        .filter(Order::user_id.eq(user_id) & Order::status.is_in(["paid", "completed"]))
        .pluck(Order::id)
        .await?;
    begun.retain(|id| *id != package.order_id && !waiting.contains(id));
    snapshot["activated_at"] = json!(now);
    snapshot["consumed_order_ids"] = json!(begun);
    update!(package {
        custom_snapshot: Some(snapshot.to_string()),
    })
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_of_a_plan_is_worth_its_unused_time_and_traffic() {
        let month = 30 * DAY;
        // Half a month left and nothing used, or half used: half of the time, and no more traffic
        // than time.
        assert_eq!(value(100_000, month, month / 2, 1.0, 0), 25_000);
        assert_eq!(value(100_000, month, month / 2, 0.25, 0), 12_500);
        assert_eq!(value(100_000, month, month, 0.0, 0), 0);
        // A quarter: 60 whole days and the rest of this month's allowance.
        assert_eq!(value(90_000, 90 * DAY, 75 * DAY, 1.0, 0), 75_000);
        assert_eq!(value(90_000, 90 * DAY, 75 * DAY, 0.1, 0), 63_000);
        assert_eq!(value(90_000, 90 * DAY, 90 * DAY, 0.5, 0), 75_000);
        // One quota for the whole quarter.
        assert_eq!(value(90_000, 90 * DAY, 75 * DAY, 0.5, 2), 45_000);
        // A yearly allowance is not made fresh in between.
        assert_eq!(value(365_000, 365 * DAY, 365 * DAY, 0.2, 3), 73_000);
        assert_eq!(value(100_000, month, 0, 1.0, 0), 0);
        assert_eq!(value(0, month, month, 1.0, 0), 0);
        assert_eq!(value(100_000, 0, 0, 1.0, 0), 0);
    }
}
