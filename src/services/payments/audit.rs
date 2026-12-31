//! A look back over recent orders for payments that may have gone wrong. It only reports; what
//! Zibal can still settle, [`super::recovery`] does.

use super::zibal;
use crate::models::{CardPayment, Order, OrderExtra, PaymentTrack};
use laravel::time::Timestamp;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// An order, or a payment link, this many seconds old should have got somewhere.
const SETTLED_WITHIN: i64 = 1800;

pub async fn audit(hours: i64) -> laravel::Result<Value> {
    let hours = hours.clamp(1, 24 * 90);
    let now = laravel::now().timestamp().as_second();
    let since = now - hours * 3600;
    let since_time = Timestamp::from_second(since).map_err(|_| laravel::abort(500))?;
    let orders: BTreeMap<u64, Order> = Order::query()
        .filter(Order::created_at.ge(since_time))
        .get()
        .await?
        .into_iter()
        .map(|order| (order.id, order))
        .collect();
    let extras: BTreeMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::created_at.ge(since_time))
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.order_id, extra))
        .collect();
    let tracks: Vec<PaymentTrack> = PaymentTrack::query()
        .filter(PaymentTrack::created_at.ge(since_time))
        .get()
        .await?;
    let tracked: BTreeSet<i64> = tracks.iter().map(|track| track.order_id).collect();

    let mut found = Vec::new();
    let mut paid_checked = 0_usize;
    for order in orders.values() {
        let Some(extra) = extras.get(&order.id) else {
            found.push(json!({ "kind": "missing_order_extra", "order_id": order.id }));
            continue;
        };
        let has_track = tracked.contains(&(order.id as i64)) || zibal::cached_track(&extra.trade_no).await.is_some();
        let report = |kind: &str| json!({ "kind": kind, "order_id": order.id, "trade_no": extra.trade_no, "amount": order.amount });
        match order.status.as_str() {
            // The customer went to the bank and the order was cancelled all the same.
            "cancelled" | "refunded" if has_track => found.push(report("suspicious_cancelled")),
            // Nobody could pay it through the gateway: no link was ever given out.
            "pending" if !has_track && now - order.created_at.as_second() > SETTLED_WITHIN => {
                found.push(report("pending_no_track"));
            }
            "paid" => {
                paid_checked += 1;
                if order.amount < 0 {
                    found.push(report("negative_amount"));
                }
                if order.amount > 0
                    && extra.balance_amount == 0
                    && extra.payment_id.is_none()
                    && extra.callback_no.is_none()
                {
                    found.push(report("paid_without_settlement_ref"));
                }
            }
            _ => {}
        }
    }
    for track in tracks.iter().filter(|track| !track.is_used) {
        if now - track.created_at.as_second() > SETTLED_WITHIN && orders.contains_key(&(track.order_id as u64)) {
            found.push(json!({
                "kind": "unused_track",
                "order_id": track.order_id,
                "trade_no": track.trade_no,
                "track_id": track.track_id,
                "amount": track.amount,
            }));
        }
    }
    let overdue = CardPayment::query()
        .filter(CardPayment::status.eq("pending") & CardPayment::expires_at.lt(now))
        .get()
        .await?;
    for card in &overdue {
        found.push(json!({
            "kind": "expired_pending_card_payment",
            "card_payment_id": card.id,
            "trade_no": card.trade_no,
        }));
    }
    Ok(json!({
        "hours": hours,
        "paid_checked": paid_checked,
        "stale_card_payments": overdue.len(),
        "anomaly_count": found.len(),
        "anomalies": found,
    }))
}
