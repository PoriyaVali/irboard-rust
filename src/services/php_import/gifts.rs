//! What `v2_order` knows about coupons and gifts, and the gifts' terms in the form they have here.

use super::dump::{Dump, Row};
use crate::services::gifts::commercial;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub struct FromOrders {
    /// The orders that hold a use of a coupon, each with its account.
    pub coupon_uses: HashMap<u64, Vec<(u64, u64)>>,
    /// The codes that paid gifts are passed on with.
    pub gifts: HashMap<u64, Gift>,
    /// The highest number of a plan anything in the file speaks of, be the plan still there or not.
    pub highest_plan: u64,
}

pub struct Gift {
    pub plan_id: Option<i64>,
    pub period: String,
    pub snapshot: Option<String>,
}

impl FromOrders {
    pub fn read(dump: &Dump) -> laravel::Result<Self> {
        let mut found = Self::default();
        for table in ["v2_user", "v2_reserved_plans", "v2_reseller_log", "v2_giftcard"] {
            for row in dump.rows(table)? {
                found.highest_plan = found.highest_plan.max(row?.id("plan_id"));
            }
        }
        for order in dump.rows("v2_order")? {
            let order = order?;
            found.highest_plan = found.highest_plan.max(order.id("plan_id"));
            // A cancelled order does not count against what one customer may use.
            if let Some(coupon) = order.maybe_id("coupon_id")
                && order.int("status") != 2
            {
                found
                    .coupon_uses
                    .entry(coupon)
                    .or_default()
                    .push((order.id("id"), order.id("user_id")));
            }
            if order.flag("is_gift")
                && let Some(coupon) = order.maybe_id("gift_coupon_id")
            {
                let snapshot = snapshot(&order);
                found.gifts.entry(coupon).or_insert(Gift {
                    plan_id: order.maybe_id("plan_id").map(|id| id as i64),
                    period: order.text("period"),
                    // What is passed on of a package is what was sold, not how that order was priced.
                    snapshot: if order.text("period") == "custom_price" {
                        snapshot.map(|raw| commercial(&raw))
                    } else {
                        snapshot
                    },
                });
            }
        }
        Ok(found)
    }
}

/// An order's `custom_snapshot`. A tailored package has the same one here; PHP keeps the terms of a plan that was given
/// away under `plan`, here they stand beside the rest (`services::gifts::FixedGift`).
pub fn snapshot(order: &Row) -> Option<String> {
    let raw = order.maybe_text("custom_snapshot")?;
    let sold = order.json("custom_snapshot");
    if sold["kind"] != "fixed_gift" || !sold["plan"].is_object() {
        return Some(raw);
    }
    let plan = &sold["plan"];
    Some(
        json!({
            "kind": "fixed_gift",
            "version": sold["version"],
            "source_plan_id": sold["source_plan_id"],
            "period": sold["period"],
            "name": plan["name"],
            "quota_gib": plan["transfer_enable"].as_f64().unwrap_or(0.0) as i64,
            "group_id": plan["group_id"],
            "device_limit": plan["device_limit"],
            "speed_limit": plan["speed_limit"],
            "reset_traffic_method": plan["reset_traffic_method"],
            "carry_over_days": plan["carry_over_days"].as_i64().is_some_and(|carry| carry != 0),
        })
        .to_string(),
    )
}

/// The accounts that used a gift card: a list in JSON, which older versions of the panel wrote into a JSON text again.
pub fn used_by(card: &Row) -> Vec<u64> {
    let mut list = card.json("used_user_ids");
    if let Value::String(text) = &list {
        list = serde_json::from_str(text).unwrap_or_default();
    }
    let mut ids: Vec<u64> = Vec::new();
    for id in list.as_array().into_iter().flatten() {
        let id = id.as_u64().or_else(|| id.as_str()?.trim().parse().ok());
        if let Some(id) = id.filter(|id| !ids.contains(id)) {
            ids.push(id);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::gifts::FixedGift;

    fn row(value: Value) -> Row {
        match value {
            Value::Object(row) => Row(row),
            _ => Row::default(),
        }
    }

    #[test]
    fn a_gifts_terms_can_be_read_here() {
        let php = json!({"kind": "fixed_gift", "version": 1, "source_plan_id": 7, "period": "month_price",
            "plan": {"name": "طلایی", "transfer_enable": 50.0, "group_id": 2, "device_limit": null, "speed_limit": 100,
                "reset_traffic_method": null, "carry_over_days": 1}});
        let order = row(json!({"custom_snapshot": php.to_string()}));
        let gift = FixedGift::read(&snapshot(&order).unwrap()).unwrap();
        assert_eq!(
            (gift.source_plan_id, gift.quota_gib, gift.name.as_str()),
            (7, 50, "طلایی")
        );
        // A package stays as it is, to the letter.
        let package = r#"{"version": 2,"volume_gb":30.0,"access":{"group_id":1}}"#;
        let order = row(json!({"custom_snapshot": package}));
        assert_eq!(snapshot(&order).as_deref(), Some(package));
        assert!(snapshot(&row(json!({"custom_snapshot": null}))).is_none());
    }

    #[test]
    fn who_used_a_card_is_found_in_both_forms() {
        assert_eq!(used_by(&row(json!({"used_user_ids": "[3,\"4\",3]"}))), [3, 4]);
        assert_eq!(used_by(&row(json!({"used_user_ids": "\"[3,4]\""}))), [3, 4]);
        assert!(used_by(&row(json!({"used_user_ids": null}))).is_empty());
    }
}
