//! Subscriptions bought for somebody else, PHP Irboard's `GiftOrderService`.
//!
//! A paid gift order makes a code that works once. Whoever uses it gets what was paid for, also
//! when the plan has been changed or taken off sale since.

use crate::models::{Coupon, Order, OrderExtra, Plan, PlanExtra, ReservedPlan, Subscription};
use crate::services::{
    access, commerce,
    delivery::{self, PACKAGE_NAME, Package},
};
use laravel::model::{create, update};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// What a purchased gift order's `callback_no` says in place of a payment's number.
const REDEMPTION: &str = "gift-redemption";
/// PHP Irboard's gift codes do not run out either.
const NEVER: i64 = 2_147_483_647;

/// The terms of a plan on the day somebody paid for it as a gift.
#[derive(Serialize, Deserialize, PartialEq)]
pub struct FixedGift {
    kind: String,
    version: u8,
    pub source_plan_id: u64,
    period: String,
    pub name: String,
    pub quota_gib: i64,
    group_id: Option<i64>,
    device_limit: Option<i32>,
    speed_limit: Option<i32>,
    reset_traffic_method: Option<i32>,
    carry_over_days: bool,
}

impl FixedGift {
    pub fn capture(plan: &Plan, extra: Option<&PlanExtra>, period: &str) -> Self {
        Self {
            kind: "fixed_gift".into(),
            version: 1,
            source_plan_id: plan.id,
            period: period.into(),
            name: plan.name.clone(),
            quota_gib: plan.quota_gib,
            group_id: extra.and_then(|e| e.group_id),
            device_limit: extra.and_then(|e| e.device_limit),
            speed_limit: extra.and_then(|e| e.speed_limit),
            reset_traffic_method: extra.and_then(|e| e.reset_traffic_method),
            carry_over_days: extra.is_some_and(|e| e.carry_over_days),
        }
    }

    pub fn read(raw: &str) -> Option<Self> {
        serde_json::from_str::<Self>(raw)
            .ok()
            .filter(|gift| gift.kind == "fixed_gift")
    }

    /// The plan that still has these terms: the one that was bought while nobody has changed it,
    /// otherwise a hidden one made for them.
    pub async fn plan_id(&self, period: &str) -> laravel::Result<u64> {
        if self.version != 1 || self.period != period {
            return Err(laravel::abort_with(422, "اطلاعات این هدیه معتبر نیست."));
        }
        if let Some(current) = Plan::find(self.source_plan_id).await? {
            let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(current.id)).await?;
            if Self::capture(&current, extra.as_ref(), period) == *self {
                return Ok(current.id);
            }
        }
        let key = format!("gift-{}", access::hash(&json!(self).to_string()));
        if let Some(extra) = PlanExtra::first_where(PlanExtra::custom_key.eq(&key)).await? {
            return Ok(extra.plan_id);
        }
        let plan = create!(Plan {
            name: &self.name,
            quota_gib: self.quota_gib,
            months: commerce::period_months(period).unwrap_or(1),
            price: 0_i64,
            enabled: false,
        })
        .await?;
        create!(PlanExtra {
            plan_id: plan.id,
            group_id: self.group_id,
            content: "",
            sort: 0_i32,
            speed_limit: self.speed_limit,
            device_limit: self.device_limit,
            reset_traffic_method: self.reset_traffic_method,
            renew: false,
            show: false,
            carry_over_days: self.carry_over_days,
            usd_prices_json: "{}",
            last_exchange_rate: 0_i64,
            custom_key: Some(key),
        })
        .await?;
        Ok(plan.id)
    }
}

/// A gift order has been paid: make the code its buyer passes on.
pub(super) async fn mint(order: &Order, extra: &mut OrderExtra, now: i64) -> laravel::Result<()> {
    if extra.gift_coupon_id.is_some() {
        return Ok(());
    }
    let package = Package::of(extra).is_some();
    let code = if package {
        access::secret().to_uppercase()
    } else {
        format!("GIFT-{}", Uuid::new_v4().simple().to_string().to_uppercase())
    };
    // What is passed on of a tailored package is what was sold, not how this order was priced.
    let snapshot = match extra.custom_snapshot.as_deref() {
        Some(raw) if package => Some(commercial(raw)),
        raw => raw.map(ToOwned::to_owned),
    };
    let coupon = create!(Coupon {
        code: &code,
        name: &format!("هدیه: {}", order.name),
        coupon_type: 2_i32,
        value: 100_i64,
        show: true,
        limit_use: Some(1_i32),
        limit_plan_ids: json!([order.plan_id.to_string()]).to_string(),
        limit_period: json!([extra.period]).to_string(),
        is_gift: true,
        gift_plan_id: Some(order.plan_id as i64),
        gift_period: Some(extra.period.clone()),
        gift_custom_snapshot: snapshot,
        used_count: 0_i32,
        started_at: now,
        ended_at: NEVER,
    })
    .await?;
    update!(extra {
        gift_coupon_id: Some(coupon.id as i64),
        gift_code: Some(code),
    })
    .await?;
    Ok(())
}

/// The parts of a tailored package that belong to whoever gets it.
pub(super) fn commercial(raw: &str) -> String {
    const KEYS: [&str; 10] = [
        "version",
        "volume_gb",
        "duration_days",
        "price_usd",
        "tariff_amount",
        "exchange_rate",
        "source_plan_id",
        "access",
        "pricing_revision",
        "model",
    ];
    let Ok(Value::Object(mut snapshot)) = serde_json::from_str(raw) else {
        return raw.to_owned();
    };
    // An order of the first versions of this panel has its limits beside the volume.
    if snapshot.contains_key("access") {
        snapshot.retain(|key, _| KEYS.contains(&key.as_str()));
    }
    Value::Object(snapshot).to_string()
}

/// The dollar rate a gift was bought at.
pub(super) async fn exchange_rate(coupon: &Coupon) -> laravel::Result<Option<i64>> {
    let source = OrderExtra::first_where(OrderExtra::gift_coupon_id.eq(Some(coupon.id as i64))).await?;
    Ok(source.map(|extra| extra.exchange_rate))
}

/// What an order becomes when it is paid with a gift's code: PHP Irboard's `setRedemptionType`.
pub(super) fn redemption_type(sub: Option<&Subscription>, plan_id: u64, now: i64) -> i32 {
    match sub {
        Some(sub) if sub.plan_id == plan_id && sub.expires > now => 2,
        Some(_) => 3,
        None => 1,
    }
}

/// Use a gift's code outside an order: the customer gets a paid order of nothing for it, so that
/// the plan is delivered, queued and shown like any other.
pub(super) async fn redeem(user_id: u64, coupon: &mut Coupon) -> laravel::Result<OrderExtra> {
    let now = laravel::now().timestamp().as_second();
    if !coupon.show || coupon.started_at > now || coupon.ended_at < now {
        return Err(laravel::abort_with(422, "کد هدیه منقضی شده است."));
    }
    if coupon.limit_use.is_some_and(|limit| coupon.used_count >= limit) {
        return Err(laravel::abort_with(422, "این کد هدیه قبلاً استفاده شده است."));
    }
    let source = OrderExtra::first_where(OrderExtra::gift_coupon_id.eq(Some(coupon.id as i64))).await?;
    let bought = match &source {
        Some(extra) => Order::find(extra.order_id).await?,
        None => None,
    };
    if bought
        .as_ref()
        .is_some_and(|order| commerce::order_status_code(&order.status) != 3)
    {
        return Err(laravel::abort_with(422, "کد هدیه معتبر نیست."));
    }
    let plan_id = coupon
        .gift_plan_id
        .filter(|id| *id > 0)
        .ok_or_else(|| laravel::abort_with(422, "کد هدیه معتبر نیست."))? as u64;
    let period = coupon.gift_period.clone().unwrap_or_else(|| "month_price".into());
    let plan = Plan::find(plan_id).await?;
    if plan.is_none() && coupon.gift_custom_snapshot.is_none() {
        return Err(laravel::abort_with(422, "پلن این هدیه دیگر وجود ندارد."));
    }
    let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
    commerce::check_reservations(user_id, &period, current.as_ref()).await?;

    let name = bought
        .map(|order| order.name)
        .or_else(|| plan.map(|plan| plan.name))
        .unwrap_or_else(|| "اشتراک هدیه".into());
    // Not "pending": a customer may use a code while an order of theirs waits for its payment.
    let order = create!(Order {
        user_id,
        plan_id,
        name: &name,
        amount: 0_i64,
        status: "processing",
    })
    .await?;
    let extra = create!(OrderExtra {
        order_id: order.id,
        trade_no: &commerce::generate_trade_no(),
        period: &period,
        order_type: redemption_type(current.as_ref(), plan_id, now),
        coupon_id: Some(coupon.id as i64),
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        is_gift: false,
        custom_snapshot: coupon.gift_custom_snapshot.clone(),
        exchange_rate: source.map_or(0, |extra| extra.exchange_rate),
        source: "web",
        commission_status: 0_i32,
        commission_balance: 0_i64,
    })
    .await?;
    commerce::use_coupon(coupon, user_id, order.id).await?;
    Box::pin(commerce::open_order(order.id, Some(REDEMPTION), false)).await?;
    Ok(extra)
}

/// What somebody who used a gift's code has got.
pub async fn redemption(extra: &OrderExtra) -> laravel::Result<Value> {
    let order = Order::find_or_fail(extra.order_id).await?;
    let reservation = ReservedPlan::first_where(ReservedPlan::order_id.eq(Some(order.id as i64))).await?;
    let status = match (commerce::order_status_code(&order.status), reservation) {
        (3, None) => "active",
        (3, Some(item)) => match item.status {
            0 => "reserved",
            1 => "active",
            _ => "unknown",
        },
        _ => "processing",
    };
    let package = Package::of(extra);
    let (plan_name, volume_gb) = match (&package, extra.custom_snapshot.as_deref().and_then(FixedGift::read)) {
        (Some(package), _) => (PACKAGE_NAME.to_owned(), package.volume_gb),
        (None, Some(gift)) => (gift.name, gift.quota_gib),
        (None, None) => {
            let plan = Plan::find_or_fail(order.plan_id).await?;
            (plan.name, plan.quota_gib)
        }
    };
    Ok(json!({
        "status": status,
        "plan_name": plan_name,
        "period": extra.period,
        "is_custom": package.is_some(),
        "volume_gb": volume_gb,
        "duration_days": package.map(|package| package.duration_days),
    }))
}

/// Add to an order as the app sees it what its buyer may pass on.
pub fn present(shown: &mut Value, status: &str, extra: Option<&OrderExtra>, coupon: Option<&Coupon>) {
    let (code, kind, state) = receipt(status, extra, coupon);
    shown["is_gift"] = json!(extra.is_some_and(|extra| extra.is_gift));
    shown["gift_code"] = json!(code);
    shown["gift_code_type"] = json!(kind);
    shown["gift_status"] = json!(state);
    if let Some(package) = extra.and_then(Package::of) {
        delivery::present(shown, &package);
    } else {
        shown["is_custom"] = json!(false);
    }
}

fn receipt<'a>(
    status: &str,
    extra: Option<&'a OrderExtra>,
    coupon: Option<&'a Coupon>,
) -> (Option<&'a str>, Option<&'static str>, Option<&'static str>) {
    let Some(extra) = extra.filter(|extra| extra.is_gift) else {
        return (None, None, None);
    };
    if commerce::order_status_code(status) == 3
        && extra.gift_coupon_id.is_some()
        && let Some(code) = extra
            .gift_code
            .as_deref()
            .or_else(|| coupon.map(|coupon| coupon.code.as_str()))
    {
        let state = match coupon {
            None => "unavailable",
            Some(coupon) if coupon.limit_use.is_some_and(|limit| coupon.used_count >= limit) => "redeemed",
            Some(_) => "available",
        };
        return (Some(code), Some("coupon"), Some(state));
    }
    let state = match commerce::order_status_code(status) {
        2 => "cancelled",
        4 => "refunded",
        _ => "pending",
    };
    (None, None, Some(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gift_passes_on_what_was_sold_only() {
        let raw = json!({
            "version": 1, "volume_gb": 40, "duration_days": 30, "price_usd": 1.5, "tariff_amount": 100_000,
            "exchange_rate": 80_000, "source_plan_id": 3, "access": {"group_id": 1}, "pricing_revision": "r",
            "model": {}, "trade_no": "T1", "activated_at": 5, "consumed_order_ids": [1, 2],
        });
        let passed: Value = serde_json::from_str(&commercial(&raw.to_string())).unwrap();
        assert_eq!(passed["volume_gb"], 40);
        for private in ["trade_no", "activated_at", "consumed_order_ids"] {
            assert!(passed.get(private).is_none(), "{private}");
        }
        assert!(Package::read(&passed.to_string()).is_some());
        // The first version's form has no `access` to go by.
        let old = r#"{"duration_days":30,"group_id":7,"volume_gb":40}"#;
        assert_eq!(Package::read(&commercial(old)).unwrap().group_id, Some(7));
    }
}
