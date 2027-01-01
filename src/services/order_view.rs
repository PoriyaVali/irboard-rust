//! A customer's orders as the app shows them, PHP Irboard's `User\OrderController`.

use crate::models::{Coupon, Order, OrderExtra, Plan, PlanExtra, ProductDelivery, ReservedPlan};
use crate::services::{
    calendar, commerce, content,
    delivery::{PACKAGE_NAME, Package},
    gifts, plan_credit, settings,
};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Everything that is shown with some orders, read at once.
struct Shown {
    extras: HashMap<u64, OrderExtra>,
    coupons: HashMap<u64, Coupon>,
    plans: HashMap<u64, Value>,
    deliveries: HashMap<u64, ProductDelivery>,
}

impl Shown {
    async fn with(orders: &[Order]) -> laravel::Result<Self> {
        let ids: Vec<u64> = orders.iter().map(|order| order.id).collect();
        let mut extras = HashMap::new();
        let mut deliveries = HashMap::new();
        for some in ids.chunks(500) {
            let found = OrderExtra::query()
                .filter(OrderExtra::order_id.is_in(some.iter().copied()))
                .get()
                .await?;
            extras.extend(found.into_iter().map(|extra| (extra.order_id, extra)));
            let found = ProductDelivery::query()
                .filter(ProductDelivery::order_id.is_in(some.iter().map(|id| *id as i64)))
                .get()
                .await?;
            deliveries.extend(found.into_iter().map(|delivery| (delivery.order_id as u64, delivery)));
        }
        let gifts: Vec<u64> = extras
            .values()
            .filter_map(|extra| extra.gift_coupon_id.map(|id| id as u64))
            .collect();
        let mut coupons = HashMap::new();
        for some in gifts.chunks(500) {
            let found = Coupon::query()
                .filter(Coupon::id.is_in(some.iter().copied()))
                .get()
                .await?;
            coupons.extend(found.into_iter().map(|coupon| (coupon.id, coupon)));
        }
        let of_plans: HashMap<u64, PlanExtra> = PlanExtra::query()
            .get()
            .await?
            .into_iter()
            .map(|extra| (extra.plan_id, extra))
            .collect();
        let mut plans = HashMap::new();
        for plan in Plan::query().get().await? {
            if orders.iter().any(|order| order.plan_id == plan.id) {
                let mut shown = commerce::plan_to_api_json(&plan, of_plans.get(&plan.id)).await;
                shown["is_wallet_recharge"] = json!(false);
                plans.insert(plan.id, shown);
            }
        }
        Ok(Self {
            extras,
            coupons,
            plans,
            deliveries,
        })
    }

    fn order(&self, order: &Order) -> Value {
        let extra = self.extras.get(&order.id);
        let number = |field: fn(&OrderExtra) -> i64| extra.map_or(0, field);
        let kind = Kind::of(extra);
        let mut shown = json!({
            "trade_no": extra.map_or_else(|| format!("ORD{}", order.id), |extra| extra.trade_no.clone()),
            // Orders that are not for a plan have a hidden one, which is nobody's concern.
            "plan_id": if kind == Kind::Plan { order.plan_id } else { 0 },
            "name": order.name,
            "period": extra.map_or("month_price", |extra| extra.period.as_str()),
            "type": extra.map_or(1, |extra| extra.order_type),
            "status": commerce::order_status_code(&order.status),
            "status_text": order.status,
            "total_amount": order.amount,
            "discount_amount": number(|extra| extra.discount_amount),
            "balance_amount": number(|extra| extra.balance_amount),
            "surplus_amount": number(|extra| extra.surplus_amount),
            "refund_amount": number(|extra| extra.refund_amount),
            "loyalty_points": number(|extra| extra.loyalty_points),
            "loyalty_amount": number(|extra| extra.loyalty_amount),
            "exchange_rate": number(|extra| extra.exchange_rate),
            "handling_amount": extra.and_then(|extra| extra.handling_amount),
            "surplus_order_ids": extra.map(plan_credit::order_ids).filter(|ids| !ids.is_empty()),
            "payment_id": extra.and_then(|extra| extra.payment_id),
            "callback_no": extra.and_then(|extra| extra.callback_no.as_deref()),
            "source": extra.map(|extra| extra.source.as_str()),
            "paid_at": extra.and_then(|extra| extra.paid_at),
            "created_at": order.created_at.as_second(),
            "updated_at": order.updated_at.as_second(),
        });
        let coupon = extra
            .and_then(|extra| extra.gift_coupon_id)
            .and_then(|id| self.coupons.get(&(id as u64)));
        gifts::present(&mut shown, &order.status, extra, coupon);
        match kind {
            Kind::Product => {
                if let Some(extra) = extra {
                    self.product(&mut shown, order, extra);
                }
            }
            Kind::TopUp => {
                shown["plan"] = json!({
                    "id": 0,
                    "name": "💰 شارژ کیف پول",
                    "transfer_enable": 0,
                    "is_wallet_recharge": true,
                });
            }
            Kind::Plan if shown["is_custom"] == true => {}
            Kind::Plan => shown["plan"] = self.plans.get(&order.plan_id).cloned().unwrap_or(Value::Null),
        }
        shown
    }

    fn product(&self, shown: &mut Value, order: &Order, extra: &OrderExtra) {
        let sold: Value = extra
            .product_snapshot
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        shown["is_product"] = json!(true);
        shown["product"] = json!({
            "id": extra.product_id,
            "name": sold["name"].as_str().unwrap_or(&order.name),
            "category": sold["category"],
            "image": sold["image"],
            "delivery": sold["delivery_mode"],
        });
        shown["plan"] = json!({
            "id": 0,
            "name": sold["name"].as_str().unwrap_or(&order.name),
            "transfer_enable": 0,
            "is_wallet_recharge": false,
            "is_product": true,
        });
        if commerce::order_status_code(&order.status) == 3 {
            let delivered = self
                .deliveries
                .get(&order.id)
                .is_some_and(|delivery| delivery.status == 1);
            shown["delivery_status"] = json!(if delivered { "delivered" } else { "waiting" });
        }
    }
}

/// What an order is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Plan,
    TopUp,
    Product,
}

impl Kind {
    pub(super) fn of(extra: Option<&OrderExtra>) -> Self {
        match extra {
            Some(extra) if extra.product_id.is_some() => Self::Product,
            Some(extra) if extra.order_type == 9 || extra.period == "deposit" => Self::TopUp,
            _ => Self::Plan,
        }
    }
}

/// All orders of a customer, newest first, or those in one state.
pub async fn list(user_id: u64, status: Option<&str>) -> laravel::Result<Vec<Value>> {
    let mut orders = Order::query()
        .filter(Order::user_id.eq(user_id))
        .order_by(Order::id.desc())
        .get()
        .await?;
    if let Some(wanted) = status {
        orders.retain(|order| match wanted.parse::<i32>() {
            Ok(code) => commerce::order_status_code(&order.status) == code,
            Err(_) => order.status.eq_ignore_ascii_case(wanted),
        });
    }
    let shown = Shown::with(&orders).await?;
    Ok(orders.iter().map(|order| shown.order(order)).collect())
}

/// One order of a customer with everything the app shows on its page.
pub async fn detail(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    let gone = || laravel::abort_with(404, "سفارش یافت نشد.");
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(gone)?;
    let order = Order::find(extra.order_id).await?.ok_or_else(gone)?;
    if order.user_id != user_id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    let shown = Shown::with(std::slice::from_ref(&order)).await?;
    let mut detail = shown.order(&order);
    detail["id"] = json!(order.id);
    detail["user_id"] = json!(order.user_id);
    match Kind::of(Some(&extra)) {
        Kind::Product => {
            detail["delivery"] = json!(content::delivery_view_for_order(order.id, Some(user_id)).await?);
        }
        Kind::TopUp => {
            let bonus = commerce::deposit_bonus(order.amount).await?;
            detail["period"] = json!("—");
            detail["bounus"] = json!(bonus);
            detail["get_amount"] = json!(order.amount + bonus);
        }
        Kind::Plan => {
            detail["try_out_plan_id"] = json!(settings::get_i64("try_out_plan_id", 0).await?);
            let credited = plan_credit::order_ids(&extra);
            if !credited.is_empty() {
                let orders = Order::query()
                    .filter(Order::user_id.eq(user_id) & Order::id.is_in(credited))
                    .get()
                    .await?;
                let shown = Shown::with(&orders).await?;
                detail["surplus_orders"] = orders.iter().map(|order| shown.order(order)).collect();
            }
        }
    }
    Ok(detail)
}

/// What waits for the current plan to end, the next one first.
pub async fn waiting(user_id: u64) -> laravel::Result<Vec<Value>> {
    let queue = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0_i32))
        .order_by(ReservedPlan::id.asc())
        .get()
        .await?;
    let mut shown = Vec::with_capacity(queue.len());
    for item in queue {
        let package = item.custom_snapshot.as_deref().and_then(Package::read);
        let plan = Plan::find(item.plan_id as u64).await?;
        let (name, volume) = match (&package, &plan) {
            (Some(package), _) => (PACKAGE_NAME, package.volume_gb),
            (None, Some(plan)) => (plan.name.as_str(), plan.quota_gib),
            (None, None) => ("نامشخص", 0),
        };
        shown.push(json!({
            "id": item.id,
            "plan_name": name,
            "transfer_enable": volume,
            "is_custom": package.is_some(),
            "custom_volume_gb": package.as_ref().map(|package| package.volume_gb),
            "custom_duration_days": package.as_ref().map(|package| package.duration_days),
            "period": item.period,
            "months": commerce::period_months(&item.period).unwrap_or(0),
            "created_at": calendar::zulu(item.created_at.as_second()),
        }));
    }
    Ok(shown)
}
