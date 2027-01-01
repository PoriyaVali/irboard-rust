//! Orders and what came of them: payments, queued plans, deliveries, commissions and points.

use super::{
    Known, NO_ACCOUNT, catalogue,
    dump::{Dump, Row},
    gifts,
    report::Report,
    seal::Key,
};
use crate::{
    models::{
        CardPayment, CommissionLog, LoyaltyLog, Order, OrderExtra, PaymentTrack, ProductDelivery, ResellerLog,
        ReservedPlan,
    },
    services::{
        commerce, content,
        delivery::{Lasts, PACKAGE_NAME, Terms},
        gifts::FixedGift,
    },
};
use laravel::{
    db,
    model::{row, update},
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};

const ORDERS: &str = "v2_order";
const WAITS: i64 = 0;

pub async fn bring(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    let several = several_waiting(dump)?;
    let mut rows = dump.rows(ORDERS)?;
    while let Some(batch) = rows.batch()? {
        let no_plan = commerce::ensure_system_zero_plan().await?.id;
        let mut orders = Vec::with_capacity(batch.len());
        let mut extras = Vec::with_capacity(batch.len());
        for order in &batch {
            let (id, user_id) = (order.id("id"), order.id("user_id"));
            if !known.users.contains(&user_id) {
                report.left(ORDERS, NO_ACCOUNT, order.text("trade_no"));
                continue;
            }
            report.came(ORDERS, 1);
            let snapshot = gifts::snapshot(order);
            let plan = known.plans.get(&order.id("plan_id"));
            let status = match order.int("status") {
                WAITS if several.contains_key(&user_id) => "processing",
                WAITS => "pending",
                1 => "processing",
                2 => "cancelled",
                3 => "paid",
                _ => "discounted",
            };
            orders.push(row!(Order {
                id,
                user_id,
                plan_id: if plan.is_some() { order.id("plan_id") } else { no_plan },
                name: name(order, snapshot.as_deref(), plan.map(|plan| plan.name.as_str())),
                amount: order.int("total_amount"),
                status,
                created_at: order.stamp("created_at"),
                updated_at: order.stamp("updated_at"),
            }));
            extras.push(row!(OrderExtra {
                order_id: id,
                trade_no: order.text("trade_no"),
                period: order.text("period"),
                order_type: order.small("type"),
                coupon_id: order.maybe_int("coupon_id"),
                discount_amount: order.int("discount_amount"),
                balance_amount: order.int("balance_amount"),
                surplus_amount: order.int("surplus_amount"),
                refund_amount: order.int("refund_amount"),
                surplus_order_ids: Some(order.list("surplus_order_ids")).filter(|list| list != "[]"),
                loyalty_points: order.int("loyalty_points"),
                loyalty_amount: order.int("loyalty_amount"),
                payment_id: order.maybe_int("payment_id"),
                handling_amount: order.maybe_int("handling_amount"),
                callback_no: order.maybe_text("callback_no"),
                is_gift: order.flag("is_gift"),
                gift_coupon_id: order.maybe_int("gift_coupon_id"),
                gift_code: order.maybe_text("gift_code_snapshot"),
                custom_snapshot: snapshot,
                product_id: order.maybe_int("product_id"),
                product_snapshot: product(order),
                exchange_rate: order.int("exchange_rate"),
                source: order.text("source"),
                paid_at: order.maybe_int("paid_at"),
                commission_status: order.small("commission_status"),
                commission_balance: order.int("commission_balance"),
                actual_commission_balance: order.maybe_int("actual_commission_balance"),
                invite_user_id: order.maybe_id("invite_user_id").map(|id| id as i64),
                created_at: order.stamp("created_at"),
                updated_at: order.stamp("updated_at"),
            }));
        }
        Order::insert(orders).await?;
        OrderExtra::insert(extras).await?;
    }
    Ok(())
}

/// What an order was for, as it stands in lists and receipts.
fn name(order: &Row, snapshot: Option<&str>, plan: Option<&str>) -> String {
    let period = order.text("period");
    if order.maybe_id("product_id").is_some() {
        let name = order.json("product_snapshot")["name"].as_str().map(ToOwned::to_owned);
        name.unwrap_or_else(|| "محصول".into())
    } else if order.int("type") == 9 || period == "deposit" {
        "شارژ کیف پول".into()
    } else if period == "custom_price" {
        PACKAGE_NAME.into()
    } else if let Some(gift) = snapshot.and_then(FixedGift::read) {
        gift.name
    } else {
        plan.unwrap_or("پلن حذف‌شده").into()
    }
}

/// How a product was sold: PHP calls the way it is delivered `delivery`.
fn product(order: &Row) -> Option<String> {
    let sold = order.json("product_snapshot");
    sold.is_object().then(|| {
        json!({
            "id": order.maybe_int("product_id"),
            "name": sold["name"],
            "category": sold["category"],
            "delivery_mode": sold["delivery"],
            "price": sold["price"],
            "image": sold["image"],
        })
        .to_string()
    })
}

/// Here an account has one unpaid order at a time. Of several, with the account: the one that stays comes first, which
/// is one that waits for the admin to look at a card transfer, else the newest.
fn several_waiting(dump: &Dump) -> laravel::Result<BTreeMap<u64, Vec<u64>>> {
    let mut waiting: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for order in dump.rows(ORDERS)? {
        let order = order?;
        if order.int("status") == WAITS {
            waiting.entry(order.id("user_id")).or_default().push(order.id("id"));
        }
    }
    waiting.retain(|_, orders| orders.len() > 1);
    if !waiting.is_empty() {
        let mut transferred = HashSet::new();
        for card in dump.rows("v2_card_payments")? {
            let card = card?;
            if card.text("status") == "claimed" {
                transferred.insert(card.id("order_id"));
            }
        }
        for orders in waiting.values_mut() {
            orders.sort_unstable_by_key(|id| std::cmp::Reverse((transferred.contains(id), *id)));
        }
    }
    Ok(waiting)
}

/// Cancels the unpaid orders an account has besides one, when everything they hold is here: what was paid from the
/// wallet, the points, the coupon and the product go back.
pub async fn cancel_extra_waiting(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    for (user_id, orders) in several_waiting(dump)? {
        if !known.users.contains(&user_id) {
            continue;
        }
        for id in orders.iter().skip(1) {
            let waits = update!(Order::query().filter(Order::id.eq(*id)) { status: "pending" });
            waits.await?;
            commerce::cancel_order_by_id(user_id, *id, true).await?;
            report.changed(
                ORDERS,
                "در انتظار پرداخت بود و لغو شد، چون همان حساب سفارش تازه‌تری در انتظار داشت",
                id,
            );
        }
        let stays = orders.first().copied().unwrap_or_default();
        update!(Order::query().filter(Order::id.eq(stays)) { status: "pending" }).await?;
    }
    Ok(())
}

pub async fn bring_payments(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const TRACKS: &str = "payment_tracks";
    const CARDS: &str = "v2_card_payments";
    let mut ids = HashSet::new();
    copy!(dump, report, TRACKS, PaymentTrack, |track| {
        let track_id = track.text("track_id");
        if !ids.insert(track_id.clone()) {
            report.left(TRACKS, "تکراری است", &track_id);
            return None;
        }
        let used = track.flag("is_used");
        Some(row!(PaymentTrack {
            track_id,
            order_id: track.int("order_id"),
            user_id: track.int("user_id"),
            trade_no: track.text("trade_no"),
            payment_id: None::<i64>,
            amount: track.int("amount"),
            method: track.text("payment_method"),
            is_used: used,
            used_at: track.maybe_time("used_at"),
            status: if used { "verified" } else { "pending" },
            inquiry_fails: 0_i32,
            last_checked_at: None::<i64>,
            created_at: track.stamp("created_at"),
            updated_at: track.stamp("created_at"),
        }))
    });
    // PHP does not note which method a link came from, nor why it is done with: the order tells both.
    db::query!(
        "UPDATE payment_tracks SET \
         payment_id = (SELECT payment_id FROM order_extras WHERE order_extras.order_id = payment_tracks.order_id), \
         status = CASE WHEN is_used AND NOT EXISTS (SELECT 1 FROM orders \
         WHERE orders.id = payment_tracks.order_id AND orders.status = 'paid') THEN 'expired' ELSE status END"
    )
    .update()
    .await?;

    copy!(dump, report, CARDS, CardPayment, |card| {
        if card.maybe_text("admin_note").is_some() {
            report.changed(CARDS, "یادداشت مدیرش در نسخهٔ تازه جایی ندارد", card.text("trade_no"));
        }
        let receipt = card.maybe_text("receipt_file_id");
        let kept = receipt.as_deref().and_then(|receipt| receipt.strip_prefix("local:"));
        Some(row!(CardPayment {
            id: card.id("id"),
            order_id: card.int("order_id"),
            user_id: card.id("user_id"),
            trade_no: card.text("trade_no"),
            expected_amount: card.int("expected_amount"),
            paid_amount: card.maybe_int("actual_amount"),
            wallet_amount: card.maybe_int("wallet_amount"),
            card_number: card.text("card_number"),
            card_holder: card.text("card_holder"),
            tracking_number: card.maybe_text("tracking_number"),
            tracking_fingerprint: card.maybe_text("tracking_fingerprint"),
            amount_fingerprint: card.maybe_text("amount_fingerprint"),
            receipt_path: kept.map(ToOwned::to_owned),
            receipt_file_id: receipt.clone().filter(|_| kept.is_none()),
            status: card.maybe_text("status").unwrap_or_else(|| "pending".into()),
            duplicate_warning: card.flag("duplicate_warning"),
            reject_reason: card.maybe_text("reject_reason"),
            claimed_at: card.maybe_int("claimed_at"),
            claim_ip: card.maybe_text("claim_ip"),
            claim_user_agent: card.maybe_text("claim_user_agent"),
            verified_at: card.maybe_int("verified_at"),
            verified_by: card.maybe_int("verified_by"),
            expires_at: card.int("expires_at"),
            telegram_message_id: card.maybe_int("telegram_message_id"),
            telegram_chat_id: card.maybe_text("telegram_chat_id"),
            created_at: card.stamp("created_at"),
            updated_at: card.stamp("updated_at"),
        }))
    });
    Ok(())
}

/// Plans that were bought while another one runs, and wait for it to end.
pub async fn bring_reserved(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const RESERVED: &str = "v2_reserved_plans";
    let mut rows = dump.rows(RESERVED)?;
    while let Some(batch) = rows.batch()? {
        let orders: Vec<u64> = batch.iter().map(|plan| plan.id("order_id")).collect();
        let snapshots: HashMap<u64, Option<String>> = OrderExtra::query()
            .filter(OrderExtra::order_id.is_in(orders))
            .get()
            .await?
            .into_iter()
            .map(|extra| (extra.order_id, extra.custom_snapshot))
            .collect();
        let mut reserved = Vec::with_capacity(batch.len());
        for plan in &batch {
            let (user_id, plan_id) = (plan.id("user_id"), plan.id("plan_id"));
            if !known.users.contains(&user_id) {
                report.left(RESERVED, NO_ACCOUNT, user_id);
                continue;
            }
            let period = plan.text("period");
            let snapshot = snapshots.get(&plan.id("order_id")).cloned().flatten();
            let waits = plan.int("status") == WAITS;
            let terms = match Terms::resolve(plan_id, &period, snapshot.as_deref()).await {
                Ok(terms) => Some(terms),
                Err(_) if waits => {
                    report.left(RESERVED, "پلنش حذف شده است", user_id);
                    continue;
                }
                Err(_) => None,
            };
            report.came(RESERVED, 1);
            reserved.push(row!(ReservedPlan {
                user_id,
                order_id: plan.maybe_int("order_id"),
                plan_id: terms.as_ref().map_or(plan_id, |terms| terms.plan_id) as i64,
                period,
                quota_bytes: terms.as_ref().map_or(0, |terms| terms.quota_bytes),
                duration_days: match terms.map(|terms| terms.lasts) {
                    Some(Lasts::Months(months)) => months * 30,
                    Some(Lasts::Days(days)) => days as i32,
                    _ => 0,
                },
                custom_snapshot: snapshot,
                status: plan.small("status"),
                activated_at: plan.maybe_int("activated_at"),
                created_at: plan.stamp("created_at"),
                updated_at: plan.stamp("updated_at"),
            }));
        }
        ReservedPlan::insert(reserved).await?;
    }
    Ok(())
}

pub async fn bring_deliveries(dump: &Dump, known: &Known, key: &Key, report: &mut Report) -> laravel::Result<()> {
    const DELIVERIES: &str = "v2_product_delivery";
    let mut orders = HashSet::new();
    copy!(dump, report, DELIVERIES, ProductDelivery, |sent| {
        let product_id = sent.id("product_id");
        if !known.products.contains(&product_id) {
            report.left(DELIVERIES, "محصولش حذف شده است", sent.id("order_id"));
            return None;
        }
        if !orders.insert(sent.id("order_id")) {
            report.left(DELIVERIES, "سفارشش تحویل دیگری دارد", sent.id("order_id"));
            return None;
        }
        let data = sent.maybe_text("data");
        let opened = key.open(data.as_deref());
        if data.is_some() && opened.is_none() {
            report.changed(DELIVERIES, catalogue::CLOSED, sent.id("order_id"));
        }
        // What the admin wrote to the customer stands with what the customer was given.
        let opened = match (opened, sent.maybe_text("note")) {
            (Some(mut data), Some(note)) if data.is_object() => {
                data["note"] = json!(note);
                Some(data)
            }
            (None, Some(note)) => Some(json!({ "note": note })),
            (data, _) => data,
        };
        let sealed_data = opened.and_then(|data| content::seal_json(&data).ok());
        Some(row!(ProductDelivery {
            order_id: sent.int("order_id"),
            user_id: sent.id("user_id"),
            product_id,
            item_id: sent.maybe_int("item_id"),
            sealed_data,
            status: sent.small("status"),
            delivered_at: sent.maybe_int("delivered_at"),
            created_at: sent.stamp("created_at"),
            updated_at: sent.stamp("updated_at"),
        }))
    });
    Ok(())
}

/// What inviters, customers and resellers were given.
pub async fn bring_ledgers(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const POINTS: &str = "v2_loyalty_log";
    copy!(dump, report, "v2_commission_log", CommissionLog, |paid| {
        let (inviter, user_id) = (paid.id("invite_user_id"), paid.id("user_id"));
        Some(row!(CommissionLog {
            invite_user_id: inviter,
            user_id,
            trade_no: paid.text("trade_no"),
            order_amount: paid.int("order_amount"),
            get_amount: paid.int("get_amount"),
            level: known.level(user_id, inviter),
            created_at: paid.stamp("created_at"),
            updated_at: paid.stamp("updated_at"),
        }))
    });
    copy!(dump, report, POINTS, LoyaltyLog, |entry| {
        if !known.users.contains(&entry.id("user_id")) {
            report.left(POINTS, NO_ACCOUNT, entry.id("user_id"));
            return None;
        }
        Some(row!(LoyaltyLog {
            id: entry.id("id"),
            user_id: entry.id("user_id"),
            points: entry.int("points"),
            balance_after: entry.int("balance"),
            reason: entry.text("type"),
            reference: entry.text("detail"),
            order_id: entry.maybe_int("order_id"),
            meta_json: "{}",
            created_at: entry.stamp("created_at"),
            updated_at: entry.stamp("created_at"),
        }))
    });
    copy!(dump, report, "v2_reseller_log", ResellerLog, |sale| {
        Some(row!(ResellerLog {
            staff_id: sale.id("staff_id"),
            user_id: sale.id("user_id"),
            plan_id: sale.int("plan_id"),
            period: sale.text("period"),
            original_price: sale.int("original_price"),
            paid_price: sale.int("final_price"),
            discount_percent: sale.small("discount"),
            action: "assign_plan",
            note: sale.text("description"),
            created_at: sale.stamp("created_at"),
            updated_at: sale.stamp("created_at"),
        }))
    });
    Ok(())
}
