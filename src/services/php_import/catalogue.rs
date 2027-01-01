//! What the panel sells and how: groups, routes, plans, payment methods, coupons, gift cards and products.

use super::{
    Known, PlanTerms,
    dump::{Dump, Row},
    gifts::{self, FromOrders},
    report::Report,
    seal::Key,
};
use crate::{
    models::{
        Coupon, CouponUsage, Giftcard, GiftcardUsage, Payment, Plan, PlanExtra, Product, ProductItem, ServerGroup,
        ServerRoute,
    },
    services::{exchange, payments::methods},
};
use laravel::model::row;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// A gift card without a limit can be used by everybody.
const UNLIMITED: i32 = i32::MAX;

pub async fn bring_groups(dump: &Dump, known: &mut Known, report: &mut Report) -> laravel::Result<()> {
    copy!(dump, report, "v2_server_group", ServerGroup, |group| {
        known.groups.insert(group.id("id"));
        Some(row!(ServerGroup {
            id: group.id("id"),
            name: group.text("name"),
            addon_enabled: group.flag("addon_enabled"),
            price_per_gb: group.int("price_per_gb"),
            addon_note: group.text("addon_note"),
            created_at: group.stamp("created_at"),
            updated_at: group.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_server_route", ServerRoute, |route| {
        Some(row!(ServerRoute {
            id: route.id("id"),
            remarks: route.text("remarks"),
            match_rules: route.text("match"),
            action: route.text("action"),
            action_value: route.maybe_text("action_value"),
            created_at: route.stamp("created_at"),
            updated_at: route.stamp("updated_at"),
        }))
    });
    Ok(())
}

pub async fn bring_plans(dump: &Dump, known: &mut Known, report: &mut Report) -> laravel::Result<()> {
    // The prices in dollars `plan:sync-prices` follows. Those in `v2_plan` are only what the form was sent with.
    let mut dollars: HashMap<u64, Row> = HashMap::new();
    for prices in dump.rows("v2_plan_prices")? {
        let prices = prices?;
        dollars.insert(prices.id("plan_id"), prices);
    }
    let mut keys = HashSet::new();
    let mut rows = dump.rows("v2_plan")?;
    while let Some(batch) = rows.batch()? {
        let mut plans = Vec::with_capacity(batch.len());
        let mut extras = Vec::with_capacity(batch.len());
        for plan in &batch {
            let id = plan.id("id");
            let terms = PlanTerms {
                name: plan.text("name"),
            };
            let price = exchange::PERIODS
                .iter()
                .filter(|period| **period != "reset_price")
                .find_map(|period| plan.maybe_int(period));
            plans.push(row!(Plan {
                id,
                name: &terms.name,
                quota_gib: plan.int("transfer_enable"),
                months: 1_i32,
                price: price.unwrap_or(0),
                enabled: plan.flag("show"),
                created_at: plan.stamp("created_at"),
                updated_at: plan.stamp("updated_at"),
            }));
            let followed = dollars.remove(&id);
            if followed.is_some() {
                report.came("v2_plan_prices", 1);
            }
            let usd: Map<String, Value> = exchange::PERIODS
                .iter()
                .filter_map(|period| {
                    let usd: f64 = followed.as_ref()?.maybe_text(&format!("{period}_usd"))?.parse().ok()?;
                    Some(((*period).to_owned(), json!(usd)))
                })
                .collect();
            extras.push(row!(PlanExtra {
                plan_id: id,
                group_id: plan.maybe_id("group_id").map(|id| id as i64),
                content: plan.text("content"),
                sort: plan.small("sort"),
                capacity_limit: plan.maybe_small("capacity_limit"),
                speed_limit: plan.maybe_small("speed_limit"),
                device_limit: plan.maybe_small("device_limit"),
                reset_traffic_method: plan.maybe_small("reset_traffic_method"),
                renew: plan.flag("renew"),
                show: plan.flag("show"),
                carry_over_days: plan.flag("carry_over_days"),
                month_price: plan.maybe_int("month_price"),
                quarter_price: plan.maybe_int("quarter_price"),
                half_year_price: plan.maybe_int("half_year_price"),
                year_price: plan.maybe_int("year_price"),
                two_year_price: plan.maybe_int("two_year_price"),
                three_year_price: plan.maybe_int("three_year_price"),
                onetime_price: plan.maybe_int("onetime_price"),
                reset_price: plan.maybe_int("reset_price"),
                usd_prices_json: Value::Object(usd).to_string(),
                last_exchange_rate: followed.as_ref().map_or(0, |prices| prices.int("last_exchange_rate")),
                custom_key: plan.maybe_text("custom_key").filter(|key| keys.insert(key.clone())),
                created_at: plan.stamp("created_at"),
                updated_at: plan.stamp("updated_at"),
            }));
            known.plans.insert(id, terms);
        }
        report.came("v2_plan", batch.len());
        Plan::insert(plans).await?;
        PlanExtra::insert(extras).await?;
    }
    for id in dollars.keys() {
        report.left("v2_plan_prices", "پلنش حذف شده است", id);
    }
    Ok(())
}

pub async fn bring_payments(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    let mut uuids = HashSet::new();
    copy!(dump, report, "v2_payment", Payment, |method| {
        let name = method.text("name");
        let class = method.text("payment");
        let known = methods::NAMES.contains(&class.as_str());
        if !known && method.flag("enable") {
            report.changed("v2_payment", "درگاهش در نسخهٔ تازه نیست و خاموش شد", &name);
        }
        let mut uuid = method.text("uuid");
        if !uuids.insert(uuid.clone()) {
            uuid = Uuid::new_v4().simple().to_string();
        }
        Some(row!(Payment {
            id: method.id("id"),
            uuid,
            payment: class,
            name,
            icon: method.maybe_text("icon"),
            config_json: method.maybe_text("config").unwrap_or_else(|| "{}".into()),
            notify_domain: method.maybe_text("notify_domain"),
            handling_fee_fixed: method.maybe_int("handling_fee_fixed").filter(|fee| *fee != 0),
            handling_fee_percent: method
                .maybe_text("handling_fee_percent")
                .filter(|fee| fee.parse().is_ok_and(|fee: f64| fee != 0.0)),
            enable: known && method.flag("enable"),
            sort: method.small("sort"),
            created_at: method.stamp("created_at"),
            updated_at: method.stamp("updated_at"),
        }))
    });
    Ok(())
}

/// PHP counts a coupon's `limit_use` down with every order. Here the limit stays as it is and the uses are counted:
/// those of the orders there are, so that as many are left as in PHP.
pub async fn bring_coupons(
    dump: &Dump,
    known: &Known,
    from_orders: &FromOrders,
    report: &mut Report,
) -> laravel::Result<()> {
    let mut codes = HashSet::new();
    let mut usages = Vec::new();
    copy!(dump, report, "v2_coupon", Coupon, |coupon| {
        let id = coupon.id("id");
        let code = one_code(&mut codes, coupon, "v2_coupon", report);
        let used = from_orders.coupon_uses.get(&id).map_or(&[][..], Vec::as_slice);
        usages.extend(
            used.iter()
                .filter(|(_, user_id)| known.users.contains(user_id))
                .map(|(order_id, user_id)| {
                    row!(CouponUsage {
                        coupon_id: id,
                        user_id: *user_id,
                        order_id: Some(*order_id as i64),
                    })
                }),
        );
        let gift = from_orders.gifts.get(&id);
        Some(row!(Coupon {
            id,
            code,
            name: coupon.text("name"),
            coupon_type: coupon.small("type"),
            value: coupon.int("value"),
            show: coupon.flag("show"),
            limit_use: coupon
                .maybe_small("limit_use")
                .map(|left| left.saturating_add(used.len() as i32)),
            limit_use_with_user: coupon.maybe_small("limit_use_with_user"),
            limit_plan_ids: coupon.list("limit_plan_ids"),
            limit_period: coupon.list("limit_period"),
            owner_user_id: coupon.maybe_id("owner_user_id").map(|id| id as i64),
            is_gift: gift.is_some(),
            gift_plan_id: gift.and_then(|gift| gift.plan_id),
            gift_period: gift.map(|gift| gift.period.clone()),
            gift_custom_snapshot: gift.and_then(|gift| gift.snapshot.clone()),
            used_count: used.len() as i32,
            started_at: coupon.int("started_at"),
            ended_at: coupon.int("ended_at"),
            created_at: coupon.stamp("created_at"),
            updated_at: coupon.stamp("updated_at"),
        }))
    });
    for usages in super::parts(usages) {
        CouponUsage::insert(usages).await?;
    }
    Ok(())
}

pub async fn bring_gift_cards(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    let mut codes = HashSet::new();
    let mut usages = Vec::new();
    copy!(dump, report, "v2_giftcard", Giftcard, |card| {
        let id = card.id("id");
        let code = one_code(&mut codes, card, "v2_giftcard", report);
        let used = gifts::used_by(card);
        usages.extend(
            used.iter()
                .filter(|user_id| known.users.contains(user_id))
                .map(|user_id| {
                    row!(GiftcardUsage {
                        giftcard_id: id,
                        user_id: *user_id,
                    })
                }),
        );
        Some(row!(Giftcard {
            id,
            code,
            name: card.text("name"),
            card_type: card.small("type"),
            value: card.int("value"),
            plan_id: card.maybe_id("plan_id").map(|id| id as i64),
            limit_use: card
                .maybe_small("limit_use")
                .map_or(UNLIMITED, |left| left.saturating_add(used.len() as i32)),
            used_count: used.len() as i32,
            started_at: card.int("started_at"),
            ended_at: card.int("ended_at"),
            created_at: card.stamp("created_at"),
            updated_at: card.stamp("updated_at"),
        }))
    });
    for usages in super::parts(usages) {
        GiftcardUsage::insert(usages).await?;
    }
    Ok(())
}

/// PHP finds the first of several rows with one code: the others keep their number, which orders refer to, and get
/// another code.
fn one_code(codes: &mut HashSet<String>, row: &Row, table: &str, report: &mut Report) -> String {
    let code = row.text("code");
    if codes.insert(code.clone()) {
        return code;
    }
    report.changed(table, "کدش تکراری بود و شماره‌اش به کد افزوده شد", &code);
    let other = format!("{code}-{}", row.id("id"));
    codes.insert(other.clone());
    other
}

pub async fn bring_products(dump: &Dump, known: &mut Known, key: &Key, report: &mut Report) -> laravel::Result<()> {
    copy!(dump, report, "v2_product", Product, |product| {
        known.products.insert(product.id("id"));
        let sealed = key.reseal(product.maybe_text("content").as_deref());
        if sealed.is_none() && product.maybe_text("content").is_some() {
            report.changed("v2_product", CLOSED, product.text("name"));
        }
        Some(row!(Product {
            id: product.id("id"),
            name: product.text("name"),
            category: product.text("category"),
            description: product.text("description"),
            icon: product.maybe_text("image"),
            price: product.int("price"),
            delivery_mode: product.text("delivery"),
            fields_json: product.list("fields"),
            unlimited_sealed: sealed,
            per_user_limit: product.maybe_int("per_user_limit"),
            low_stock: product.small("low_stock"),
            show: product.flag("show"),
            sort: product.small("sort"),
            created_at: product.stamp("created_at"),
            updated_at: product.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_product_item", ProductItem, |item| {
        let product_id = item.id("product_id");
        if !known.products.contains(&product_id) {
            report.left("v2_product_item", "محصولش حذف شده است", product_id);
            return None;
        }
        let Some(sealed_data) = key.reseal(item.maybe_text("data").as_deref()) else {
            report.left("v2_product_item", CLOSED, item.id("id"));
            return None;
        };
        Some(row!(ProductItem {
            id: item.id("id"),
            product_id,
            sealed_data,
            status: item.small("status"),
            order_id: item.maybe_int("order_id"),
            reserved_at: item.maybe_int("reserved_at"),
            sold_at: item.maybe_int("sold_at"),
            created_at: item.stamp("created_at"),
            updated_at: item.stamp("updated_at"),
        }))
    });
    Ok(())
}

pub const CLOSED: &str = "اطلاعاتش با APP_KEY داخل فایل باز نشد";
