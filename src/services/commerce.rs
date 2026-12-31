use crate::models::{
    CardPayment, Coupon, CouponUsage, Giftcard, GiftcardUsage, InviteCode, Order, OrderExtra, Plan, PlanExtra, Posting,
    Product, ProductDelivery, ProductItem, ReservedPlan, ServerGroup, Subscription, User, UserGroup, UserGroupUsage,
    UserProfile,
};
use crate::services::{
    access, auth_api, billing, calendar, commissions,
    delivery::{self, PACKAGE_PERIOD, wait_for_plan},
    exchange,
    gifts::{self, FixedGift},
    loyalty,
    plan_credit::{self, Credit},
    platform, settings,
};
use icu_calendar::{Date, cal::Persian};
use laravel::{
    crypt, db,
    model::{create, update},
    time::{Timestamp, ToSpan},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, ops::RangeInclusive, pin::Pin};
use uuid::Uuid;

const MAX_RESERVED_PLANS: u64 = 10;
/// What can be added to a wallet at a time.
const DEPOSITS: RangeInclusive<i64> = 1..=9_999_998;

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(422, why)
}

/// An order's status as the PHP API numbers it. 4 is an order that was settled without being
/// opened: used up as credit for another plan, or paid after it had been cancelled and put into the
/// wallet.
pub fn order_status_code(status: &str) -> i32 {
    match status {
        "processing" => 1,
        "cancelled" => 2,
        "paid" | "completed" => 3,
        "discounted" | "refunded" => 4,
        _ => 0,
    }
}

pub fn generate_trade_no() -> String {
    let now = laravel::now().timestamp().as_second();
    let short = &Uuid::new_v4().simple().to_string()[..12];
    format!("IRB{now}{short}")
}

pub fn period_months(period: &str) -> Option<i32> {
    match period {
        "month_price" => Some(1),
        "quarter_price" => Some(3),
        "half_year_price" => Some(6),
        "year_price" => Some(12),
        "two_year_price" => Some(24),
        "three_year_price" => Some(36),
        _ => None,
    }
}

/// The days a period adds where they are counted one by one: automatic renewals, and what resellers
/// sell.
pub fn period_days(period: &str) -> Option<i64> {
    Some(match period {
        "month_price" => 30,
        "quarter_price" => 90,
        "half_year_price" => 180,
        "year_price" => 365,
        "two_year_price" => 730,
        "three_year_price" => 1095,
        _ => return None,
    })
}

/// Months of the Persian calendar, from the moment they begin.
pub fn add_persian_months(mut start: i64, months: i32) -> laravel::Result<i64> {
    for _ in 0..months {
        let date = Timestamp::from_second(start)
            .and_then(|t| t.in_tz("Asia/Tehran"))
            .map_err(|_| laravel::abort(500))?;
        let iso = Date::try_new_iso(date.year().into(), date.month() as u8, date.day() as u8)
            .map_err(|_| laravel::abort(500))?;
        start += i64::from(iso.to_calendar(Persian).days_in_month()) * 86400;
    }
    Ok(start)
}

pub fn plan_period_price(plan: &Plan, extra: Option<&PlanExtra>, period: &str) -> Option<i64> {
    if let Some(e) = extra {
        let exact = match period {
            "month_price" => e.month_price,
            "quarter_price" => e.quarter_price,
            "half_year_price" => e.half_year_price,
            "year_price" => e.year_price,
            "two_year_price" => e.two_year_price,
            "three_year_price" => e.three_year_price,
            "onetime_price" => e.onetime_price,
            "reset_price" => e.reset_price,
            _ => None,
        };
        return exact;
    }
    if period_months(period) == Some(plan.months) {
        return Some(plan.price);
    }
    if period == "month_price" && plan.months == 1 {
        return Some(plan.price);
    }
    None
}

/// Whether a plan is on sale to everybody, and whether its customers may renew it.
fn on_sale(plan: &Plan, extra: Option<&PlanExtra>) -> (bool, bool) {
    extra.map_or((plan.enabled, plan.enabled), |extra| {
        (plan.enabled && extra.show, extra.renew)
    })
}

pub fn visible_to(plan: &Plan, extra: Option<&PlanExtra>, sub: Option<&Subscription>) -> bool {
    match extra {
        None => plan.enabled,
        Some(e) => {
            e.custom_key.is_none()
                && ((plan.enabled && e.show) || (!e.show && e.renew && sub.is_some_and(|s| s.plan_id == plan.id)))
        }
    }
}

/// Ten plans may wait for the current one to run out. Asked before an order that would be the
/// eleventh is placed.
pub(super) async fn check_reservations(
    user_id: u64,
    period: &str,
    current: Option<&Subscription>,
) -> laravel::Result<()> {
    if matches!(period, "reset_price" | "deposit") || !current.is_some_and(wait_for_plan) {
        return Ok(());
    }
    let waiting = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0_i32))
        .count()
        .await?;
    if waiting >= MAX_RESERVED_PLANS {
        return Err(refuse("حداکثر ۱۰ بسته رزرو مجاز است."));
    }
    Ok(())
}

pub async fn plan_counts() -> laravel::Result<BTreeMap<u64, i64>> {
    let now = laravel::now().timestamp().as_second();
    let mut counts = BTreeMap::new();
    for sub in Subscription::query()
        .filter(Subscription::expires.gt(now - 1) | Subscription::expires.eq(0_i64))
        .get()
        .await?
    {
        *counts.entry(sub.plan_id).or_default() += 1;
    }
    Ok(counts)
}

pub async fn plan_to_api_json(plan: &Plan, extra: Option<&PlanExtra>) -> Value {
    let mp = plan_period_price(plan, extra, "month_price");
    let qp = plan_period_price(plan, extra, "quarter_price");
    let hp = plan_period_price(plan, extra, "half_year_price");
    let yp = plan_period_price(plan, extra, "year_price");
    let typ = plan_period_price(plan, extra, "two_year_price");
    let thyp = plan_period_price(plan, extra, "three_year_price");
    let mut data = json!({
        "id": plan.id,
        "name": plan.name,
        "transfer_enable": plan.quota_gib,
        "quota_gib": plan.quota_gib,
        "months": plan.months,
        "price": plan.price,
        "enabled": plan.enabled,
        "show": extra.map(|e| e.show).unwrap_or(plan.enabled),
        "renew": extra.map(|e| e.renew).unwrap_or(true),
        "group_id": extra.and_then(|e| e.group_id),
        "content": extra.map(|e| e.content.clone()).unwrap_or_default(),
        "sort": extra.map(|e| e.sort).unwrap_or(0),
        "capacity_limit": extra.and_then(|e| e.capacity_limit),
        "speed_limit": extra.and_then(|e| e.speed_limit),
        "device_limit": extra.and_then(|e| e.device_limit),
        "reset_traffic_method": extra.and_then(|e| e.reset_traffic_method),
        "carry_over_days": extra.map(|e| e.carry_over_days).unwrap_or(false),
        "month_price": mp,
        "quarter_price": qp,
        "half_year_price": hp,
        "year_price": yp,
        "two_year_price": typ,
        "three_year_price": thyp,
        "onetime_price": extra.and_then(|e| e.onetime_price),
        "reset_price": extra.and_then(|e| e.reset_price),
        "usd_prices": extra.and_then(|e| serde_json::from_str::<Value>(&e.usd_prices_json).ok()).unwrap_or_else(|| json!({})),
        "custom_key": extra.and_then(|e| e.custom_key.clone()),
    });
    if let Some(ex) = extra
        && data["usd_prices"].as_object().is_some_and(|m| !m.is_empty())
    {
        for key in [
            "month_price",
            "quarter_price",
            "half_year_price",
            "year_price",
            "two_year_price",
            "three_year_price",
            "onetime_price",
            "reset_price",
        ] {
            data[format!("{key}_usd")] = data["usd_prices"][key].clone();
        }
        data["last_exchange_rate"] = json!(ex.last_exchange_rate);
    }
    data
}

// ── Custom / Tailored Plans ────────────────────────────────────────────────

pub fn custom_factor(volume_gb: i64, days: i32) -> f64 {
    (((volume_gb as f64) + 150.0) / 185.0).powf(1.13) * ((days as f64) / 30.0).powf(0.20)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomQuotePayload {
    pub kind: String,
    pub user_id: u64,
    pub trade_no: String,
    pub expires_at: i64,
    pub volume_gb: i64,
    pub duration_days: i32,
    pub price_usd: f64,
    pub tariff_amount: i64,
    pub discount_amount: i64,
    pub total_amount: i64,
    pub exchange_rate: i64,
    pub is_gift: bool,
    pub coupon_code: String,
    pub group_id: Option<i64>,
    pub device_limit: i32,
    pub speed_limit: i32,
}

pub async fn custom_plan_catalogue() -> laravel::Result<Value> {
    let enabled = settings::get_bool("custom_plan_enabled", true).await?;
    let base_usd: f64 = settings::get_or("custom_plan_base_usd", "1.5")
        .await?
        .parse()
        .unwrap_or(1.5);
    let min_gb = settings::get_i64("custom_plan_min_gb", 5).await?.clamp(1, 1024);
    let max_gb = settings::get_i64("custom_plan_max_gb", 500).await?.clamp(min_gb, 1024);
    let min_days = settings::get_i64("custom_plan_min_days", 7).await?.clamp(1, 365);
    let max_days = settings::get_i64("custom_plan_max_days", 365)
        .await?
        .clamp(min_days, 365);
    let group_id = settings::get_i64("custom_plan_group_id", 0).await?;
    let device_limit = settings::get_i64("custom_plan_device_limit", 0).await?;
    let speed_limit = settings::get_i64("custom_plan_speed_limit", 0).await?;
    let rate = exchange::current().await?;
    let rev = access::hash(&format!(
        "{enabled}:{base_usd:.6}:{rate}:{min_gb}:{max_gb}:{min_days}:{max_days}:{group_id}"
    ));
    Ok(json!({
        "enabled": enabled,
        "supports_custom_gift": true,
        "exchange_rate": rate,
        "pricing_revision": rev,
        "min_gb": min_gb,
        "max_gb": max_gb,
        "min_days": min_days,
        "max_days": max_days,
        "model": { "base_usd": base_usd },
        "cohort": {
            "group_id": (group_id > 0).then_some(group_id),
            "device_limit": device_limit,
            "speed_limit": speed_limit,
        }
    }))
}

pub async fn custom_plan_quote(
    user_id: u64,
    volume_gb: i64,
    days: i32,
    coupon_code: Option<&str>,
    is_gift: bool,
) -> laravel::Result<Value> {
    let cat = custom_plan_catalogue().await?;
    if !cat["enabled"].as_bool().unwrap_or(false) {
        return Err(laravel::abort_with(503, "بستهٔ دست‌دوز غیرفعال است."));
    }
    let min_gb = cat["min_gb"].as_i64().unwrap_or(1);
    let max_gb = cat["max_gb"].as_i64().unwrap_or(1024);
    let min_days = cat["min_days"].as_i64().unwrap_or(1) as i32;
    let max_days = cat["max_days"].as_i64().unwrap_or(365) as i32;
    if !(min_gb..=max_gb).contains(&volume_gb) || !(min_days..=max_days).contains(&days) {
        return Err(laravel::abort_with(422, "حجم یا مدت انتخابی خارج از محدوده است."));
    }
    if is_gift && coupon_code.is_some_and(|c| !c.trim().is_empty()) {
        return Err(laravel::abort_with(
            422,
            "برای خرید هدیه نمی‌توان از کد تخفیف استفاده کرد.",
        ));
    }

    let base_usd = cat["model"]["base_usd"].as_f64().unwrap_or(1.5);
    let rate = cat["exchange_rate"].as_i64().unwrap_or(80_000);
    let usd = base_usd * custom_factor(volume_gb, days);
    let tariff = (((usd * rate as f64) / 1000.0).floor() as i64 * 1000).max(1000);
    let profile = auth_api::ensure_profile(user_id).await?;

    let mut discount = 0_i64;
    if !is_gift {
        if let Some(code) = coupon_code.map(str::trim).filter(|s| !s.is_empty()) {
            let coupon = validate_coupon(code, user_id, None, Some(PACKAGE_PERIOD)).await?;
            if coupon.is_gift {
                return Err(laravel::abort_with(422, "کد هدیه روی بسته دست‌دوز قابل استفاده نیست."));
            }
            discount = coupon_value(&coupon, tariff).round() as i64;
        }
        if profile.discount > 0 {
            let vip = ((tariff as f64) * (profile.discount.min(100) as f64) / 100.0).round() as i64;
            discount = discount.saturating_add(vip);
        }
    }
    discount = discount.min(tariff);
    let total = tariff - discount;
    let wallet = billing::balance(user_id).await?.max(0);
    let balance_amount = if profile.is_staff { 0 } else { wallet.min(total) };
    let expires_at = laravel::now().timestamp().as_second() + 900;
    let payload = CustomQuotePayload {
        kind: "custom-quote-v1".into(),
        user_id,
        trade_no: generate_trade_no(),
        expires_at,
        volume_gb,
        duration_days: days,
        price_usd: usd,
        tariff_amount: tariff,
        discount_amount: discount,
        total_amount: total,
        exchange_rate: rate,
        is_gift,
        coupon_code: coupon_code.unwrap_or("").trim().to_owned(),
        group_id: cat["cohort"]["group_id"].as_i64(),
        device_limit: cat["cohort"]["device_limit"].as_i64().unwrap_or(0) as i32,
        speed_limit: cat["cohort"]["speed_limit"].as_i64().unwrap_or(0) as i32,
    };
    let token =
        crypt::encrypt_string(&serde_json::to_string(&payload).unwrap_or_default()).map_err(|_| laravel::abort(500))?;
    let sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
    let will_reserve = !is_gift && sub.as_ref().is_some_and(wait_for_plan);

    Ok(json!({
        "quote_token": token,
        "expires_at": expires_at,
        "volume_gb": volume_gb,
        "duration_days": days,
        "price_usd": (usd * 10000.0).round() / 10000.0,
        "tariff_amount": tariff,
        "discount_amount": discount,
        "total_amount": total,
        "balance_amount": balance_amount,
        "payable_amount": total - balance_amount,
        "wallet_balance": wallet,
        "wallet_eligible": !profile.is_staff,
        "pricing_revision": cat["pricing_revision"],
        "is_gift": is_gift,
        "purpose": if is_gift { "gift" } else { "self" },
        "will_reserve": will_reserve,
    }))
}

async fn ensure_custom_template_plan(
    group_id: Option<i64>,
    device_limit: i32,
    speed_limit: i32,
) -> laravel::Result<Plan> {
    let key = access::hash(&format!("custom:{group_id:?}:{device_limit}:{speed_limit}"));
    if let Some(pe) = PlanExtra::first_where(PlanExtra::custom_key.eq(&key)).await?
        && let Some(p) = Plan::find(pe.plan_id).await?
    {
        return Ok(p);
    }
    let plan = create!(Plan {
        name: "تعرفه دست‌دوز",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: false,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id,
        content: "تعرفه اختصاصی",
        sort: 999_i32,
        capacity_limit: None::<i32>,
        speed_limit: (speed_limit > 0).then_some(speed_limit),
        device_limit: (device_limit > 0).then_some(device_limit),
        reset_traffic_method: Some(2_i32),
        renew: false,
        show: false,
        carry_over_days: false,
        month_price: None::<i64>,
        quarter_price: None::<i64>,
        half_year_price: None::<i64>,
        year_price: None::<i64>,
        two_year_price: None::<i64>,
        three_year_price: None::<i64>,
        onetime_price: None::<i64>,
        reset_price: None::<i64>,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
        custom_key: Some(key),
    })
    .await?;
    Ok(plan)
}

async fn ensure_system_zero_plan() -> laravel::Result<Plan> {
    let key = "system_zero_plan";
    if let Some(pe) = PlanExtra::first_where(PlanExtra::custom_key.eq(key)).await?
        && let Some(p) = Plan::find(pe.plan_id).await?
    {
        return Ok(p);
    }
    let plan = create!(Plan {
        name: "سفارش غیرپلنی",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: false,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id: None::<i64>,
        content: "",
        sort: 9999_i32,
        capacity_limit: None::<i32>,
        speed_limit: None::<i32>,
        device_limit: None::<i32>,
        reset_traffic_method: None::<i32>,
        renew: false,
        show: false,
        carry_over_days: false,
        month_price: None::<i64>,
        quarter_price: None::<i64>,
        half_year_price: None::<i64>,
        year_price: None::<i64>,
        two_year_price: None::<i64>,
        three_year_price: None::<i64>,
        onetime_price: None::<i64>,
        reset_price: None::<i64>,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
        custom_key: Some(key.to_owned()),
    })
    .await?;
    Ok(plan)
}

// ── Coupons ────────────────────────────────────────────────────────────────

/// Look a discount code up and check that this customer may use it now, for this plan and period.
pub async fn validate_coupon(
    code: &str,
    user_id: u64,
    plan_id: Option<u64>,
    period: Option<&str>,
) -> laravel::Result<Coupon> {
    let coupon = Coupon::first_where(Coupon::code.eq(code.trim()))
        .await?
        .ok_or_else(|| refuse("کد تخفیف معتبر نیست."))?;
    let now = laravel::now().timestamp().as_second();
    if coupon.is_gift
        && (coupon.gift_plan_id.map(|id| id as u64) != plan_id
            || coupon.gift_period.as_deref() != period
            || plan_id.is_none())
    {
        return Err(refuse("این هدیه فقط برای پلن و دورهٔ خریداری‌شده معتبر است."));
    }
    if !coupon.show {
        return Err(refuse("این کد تخفیف غیرفعال است."));
    }
    if coupon.started_at > now || coupon.ended_at < now {
        return Err(refuse("کد تخفیف منقضی شده یا هنوز شروع نشده است."));
    }
    if coupon.owner_user_id.is_some_and(|owner| owner as u64 != user_id) {
        return Err(refuse("این کد تخفیف اختصاصی حساب دیگری است."));
    }
    if coupon.limit_use.is_some_and(|limit| coupon.used_count >= limit) {
        return Err(refuse("ظرفیت استفاده از کد تخفیف تکمیل شده است."));
    }
    if !coupon_uses_left(&coupon, user_id).await? {
        return Err(refuse("سقف استفاده شما از این کد تخفیف پر شده است."));
    }
    let allowed_plans: Vec<u64> = serde_json::from_str::<Vec<Value>>(&coupon.limit_plan_ids)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .collect();
    if !allowed_plans.is_empty() && plan_id.is_some_and(|id| !allowed_plans.contains(&id)) {
        return Err(refuse("کد تخفیف شامل این پلن نمی‌شود."));
    }
    let allowed_periods: Vec<String> = serde_json::from_str(&coupon.limit_period).unwrap_or_default();
    if !allowed_periods.is_empty() && period.is_some_and(|period| !allowed_periods.iter().any(|p| p == period)) {
        return Err(refuse("کد تخفیف شامل این دوره نیست."));
    }
    Ok(coupon)
}

/// What a coupon takes off this price. It is rounded together with the customer's own discount.
fn coupon_value(coupon: &Coupon, price: i64) -> f64 {
    let value = coupon.value.max(0) as f64;
    match coupon.coupon_type {
        1 => value,
        2 => price as f64 * value / 100.0,
        _ => 0.0,
    }
    .min(price as f64)
}

/// Whether this customer may use a coupon once more. An order holds its use until it is cancelled.
pub async fn coupon_uses_left(coupon: &Coupon, user_id: u64) -> laravel::Result<bool> {
    let Some(limit) = coupon.limit_use_with_user else {
        return Ok(true);
    };
    let used = CouponUsage::query()
        .filter(CouponUsage::coupon_id.eq(coupon.id) & CouponUsage::user_id.eq(user_id))
        .count()
        .await?;
    Ok((used as i64) < i64::from(limit))
}

/// Count a coupon as used by an order.
pub(super) async fn use_coupon(coupon: &mut Coupon, user_id: u64, order_id: u64) -> laravel::Result<()> {
    create!(CouponUsage {
        coupon_id: coupon.id,
        user_id,
        order_id: Some(order_id as i64),
    })
    .await?;
    let used_count = coupon.used_count + 1;
    update!(coupon { used_count }).await?;
    Ok(())
}

/// Why a discount code cannot be put on an order that was placed without one.
fn refuses_coupon(extra: &OrderExtra) -> Option<&'static str> {
    if extra.order_type == 9 || extra.period == "deposit" {
        Some("کد تخفیف برای شارژ کیف پول قابل استفاده نیست.")
    } else if extra.is_gift {
        Some("کد تخفیف برای خرید هدیه مجاز نیست.")
    } else if extra.product_id.is_some() || extra.custom_snapshot.is_some() {
        Some("کد تخفیف برای این سفارش قابل استفاده نیست.")
    } else if extra.coupon_id.is_some() {
        Some("برای این سفارش قبلاً کد تخفیف ثبت شده است.")
    } else if extra.loyalty_points > 0 {
        Some("این سفارش با امتیاز پرداخت شده است؛ اول امتیاز را برگردانید، بعد کد تخفیف را وارد کنید.")
    } else {
        None
    }
}

pub fn takes_coupon(extra: &OrderExtra) -> bool {
    refuses_coupon(extra).is_none()
}

pub struct AppliedCoupon {
    pub order: Order,
    pub discount: i64,
    /// What went back to the wallet: the order had taken more from it than is left to pay.
    pub refund: i64,
}

/// Put a discount code on an unpaid order. The discount is taken from the plan's price, as when an
/// order is placed with a code, and what it covers beyond the part still due goes back to the wallet
/// the order was partly paid from.
pub async fn apply_coupon(user_id: u64, trade_no: &str, code: &str) -> laravel::Result<AppliedCoupon> {
    Box::pin(db::transaction(async |_| {
        let gone = || refuse("سفارش یافت نشد یا دیگر در انتظار پرداخت نیست.");
        let mut extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
            .await?
            .ok_or_else(gone)?;
        let mut order = Order::find(extra.order_id)
            .await?
            .filter(|order| order.user_id == user_id && order.status == "pending")
            .ok_or_else(gone)?;
        if let Some(why) = refuses_coupon(&extra) {
            return Err(refuse(why));
        }
        if has_claimed_card(order.id).await? {
            return Err(refuse("واریز این سفارش ثبت شده و در انتظار تأیید ادمین است."));
        }
        let plan = Plan::find_or_fail(order.plan_id).await?;
        let plan_extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
        let price = plan_period_price(&plan, plan_extra.as_ref(), &extra.period)
            .ok_or_else(|| refuse("این دوره از پلن دیگر قابل خرید نیست."))?;
        let mut coupon = validate_coupon(code, user_id, Some(plan.id), Some(&extra.period)).await?;

        let (discount, refund);
        if coupon.is_gift {
            // The whole order was paid for by somebody else: the wallet gets its part back, and
            // what was to be credited for the current plan is not turned into money.
            discount = price;
            refund = extra.balance_amount;
            let now = laravel::now().timestamp().as_second();
            let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
            let exchange_rate = gifts::exchange_rate(&coupon).await?.unwrap_or(extra.exchange_rate);
            update!(order { amount: 0_i64 }).await?;
            update!(extra {
                discount_amount: price,
                balance_amount: 0_i64,
                surplus_amount: 0_i64,
                surplus_order_ids: None::<String>,
                refund_amount: 0_i64,
                order_type: gifts::redemption_type(current.as_ref(), plan.id, now),
                custom_snapshot: coupon.gift_custom_snapshot.clone(),
                exchange_rate,
            })
            .await?;
        } else {
            let worth = coupon_value(&coupon, price).round() as i64;
            discount = worth.min(order.amount + extra.balance_amount);
            refund = (discount - order.amount).max(0);
            let amount = (order.amount - discount).max(0);
            let (discount_amount, balance_amount) = (extra.discount_amount + discount, extra.balance_amount - refund);
            update!(order { amount }).await?;
            update!(extra {
                discount_amount,
                balance_amount,
            })
            .await?;
        }
        // The commission follows what is paid, as when the code had been there from the beginning.
        let share = commissions::on(user_id, order.amount).await?;
        update!(extra {
            coupon_id: Some(coupon.id as i64),
            invite_user_id: share.inviter,
            commission_balance: share.amount,
        })
        .await?;
        if refund > 0 {
            create!(Posting {
                user_id,
                amount: refund,
                reference: &format!("coupon_refund:{}", order.id),
            })
            .await?;
        }
        use_coupon(&mut coupon, user_id, order.id).await?;
        Ok(AppliedCoupon {
            order,
            discount,
            refund,
        })
    }))
    .await
}

/// Give a cancelled order's use of its coupon back to the customer. A code that belongs to one
/// person or works once, a purchased gift or a loyalty reward, can be redeemed again; the total
/// of a public code is not raised, as in PHP Irboard.
async fn release_coupon(order_id: u64, coupon_id: u64) -> laravel::Result<()> {
    let released = CouponUsage::query()
        .filter(CouponUsage::order_id.eq(Some(order_id as i64)) & CouponUsage::coupon_id.eq(coupon_id))
        .delete()
        .await?;
    if released > 0
        && let Some(mut coupon) = Coupon::find(coupon_id).await?
        && (coupon.is_gift || coupon.owner_user_id.is_some())
    {
        let used = (coupon.used_count - 1).max(0);
        update!(coupon { used_count: used }).await?;
    }
    Ok(())
}

// ── Placing orders ─────────────────────────────────────────────────────────

/// An order about to be written.
#[derive(Default)]
struct NewOrder<'a> {
    user_id: u64,
    plan_id: u64,
    name: &'a str,
    period: &'a str,
    order_type: i32,
    /// What is to be paid, from the wallet or from outside.
    due: i64,
    discount: i64,
    coupon: Option<Coupon>,
    /// What is left of the current plan and was taken off the price.
    credit: Option<Credit>,
    /// The part of it the price did not need: it goes into the wallet when the order is paid.
    refund: i64,
    is_gift: bool,
    /// The terms that were bought, where they are not simply those of the plan.
    snapshot: Option<String>,
    product: Option<(u64, String)>,
    exchange_rate: i64,
    source: &'a str,
    use_wallet: bool,
    trade_no: Option<String>,
}

/// Write an order, take the wallet's part of it, and note what it will earn whoever invited the
/// customer.
async fn place(new: NewOrder<'_>) -> laravel::Result<(Order, OrderExtra)> {
    // What staff have in their wallet is the money they sell with.
    let wallet = if new.use_wallet && new.due > 0 && !auth_api::ensure_profile(new.user_id).await?.is_staff {
        billing::balance(new.user_id).await?.clamp(0, new.due)
    } else {
        0
    };
    let amount = new.due - wallet;
    let share = commissions::on(new.user_id, amount).await?;
    let order = create!(Order {
        user_id: new.user_id,
        plan_id: new.plan_id,
        name: new.name,
        amount,
        status: "pending",
    })
    .await?;
    if wallet > 0 {
        create!(Posting {
            user_id: new.user_id,
            amount: -wallet,
            reference: &format!("order_wallet:{}", order.id),
        })
        .await?;
    }
    let coupon_id = new.coupon.as_ref().map(|coupon| coupon.id as i64);
    if let Some(mut coupon) = new.coupon {
        use_coupon(&mut coupon, new.user_id, order.id).await?;
    }
    let (product_id, product_snapshot) = new.product.unzip();
    let extra = create!(OrderExtra {
        order_id: order.id,
        trade_no: &new.trade_no.unwrap_or_else(generate_trade_no),
        period: new.period,
        order_type: new.order_type,
        coupon_id,
        discount_amount: new.discount,
        balance_amount: wallet,
        surplus_amount: new.credit.as_ref().map_or(0, |credit| credit.amount),
        surplus_order_ids: new.credit.map(|credit| json!(credit.order_ids).to_string()),
        refund_amount: new.refund,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        is_gift: new.is_gift,
        custom_snapshot: new.snapshot,
        product_id: product_id.map(|id| id as i64),
        product_snapshot,
        exchange_rate: new.exchange_rate,
        source: new.source,
        commission_status: 0_i32,
        commission_balance: share.amount,
        invite_user_id: share.inviter,
    })
    .await?;
    Ok((order, extra))
}

async fn has_open_order(user_id: u64) -> laravel::Result<bool> {
    Order::query()
        .filter(Order::user_id.eq(user_id) & Order::status.is_in(["pending", "processing"]))
        .exists()
        .await
}

async fn refuse_second_order(user_id: u64) -> laravel::Result<()> {
    if has_open_order(user_id).await? {
        return Err(refuse("ابتدا سفارش باز قبلی را پرداخت یا لغو کنید."));
    }
    Ok(())
}

pub struct OrderOptions<'a> {
    pub source: &'a str,
    pub use_wallet: bool,
}

/// An order that leaves the wallet alone.
pub async fn create_api_order(
    user_id: u64,
    plan_id: u64,
    period: &str,
    coupon_code: Option<&str>,
    deposit_amount: Option<i64>,
    is_gift: bool,
    source: &str,
) -> laravel::Result<(Order, OrderExtra)> {
    let options = OrderOptions {
        source,
        use_wallet: false,
    };
    create_order_with_options(user_id, plan_id, period, coupon_code, deposit_amount, is_gift, options).await
}

/// Place an order for a plan, for the customer or as a gift, or for a top-up of the wallet
/// (`plan_id` 0). What it costs and what it is, is worked out as in PHP Irboard's
/// `OrderController::createOrder`.
pub async fn create_order_with_options(
    user_id: u64,
    plan_id: u64,
    period: &str,
    coupon_code: Option<&str>,
    deposit_amount: Option<i64>,
    is_gift: bool,
    options: OrderOptions<'_>,
) -> laravel::Result<(Order, OrderExtra)> {
    let OrderOptions { source, use_wallet } = options;
    let deposit = plan_id == 0 || period == "deposit";
    let reset = period == "reset_price";
    let code = coupon_code.map(str::trim).filter(|code| !code.is_empty());
    if is_gift && (deposit || reset) {
        return Err(refuse("فقط اشتراک قابل هدیه است."));
    }
    if is_gift && code.is_some() {
        return Err(refuse("کد تخفیف برای خرید هدیه مجاز نیست."));
    }
    // The rate may have to be fetched: not while the database is locked.
    let exchange_rate = exchange::current().await?;
    Box::pin(db::transaction(async |_| {
        refuse_second_order(user_id).await?;
        if deposit {
            let amount = deposit_amount.unwrap_or(0);
            if !DEPOSITS.contains(&amount) {
                return Err(refuse("مبلغ شارژ کیف پول معتبر نیست."));
            }
            return place(NewOrder {
                user_id,
                plan_id: ensure_system_zero_plan().await?.id,
                name: "شارژ کیف پول",
                period: "deposit",
                order_type: 9,
                due: amount,
                exchange_rate,
                source,
                ..NewOrder::default()
            })
            .await;
        }

        let plan = Plan::find(plan_id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "این اشتراک یافت نشد."))?;
        let plan_extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
        let extra = plan_extra.as_ref();
        if extra.is_some_and(|extra| extra.custom_key.is_some()) {
            return Err(refuse("این بسته فقط از بخش تعرفه دست‌دوز قابل خرید است."));
        }
        let now = laravel::now().timestamp().as_second();
        let profile = auth_api::ensure_profile(user_id).await?;
        let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let owns_it = current.as_ref().is_some_and(|sub| sub.plan_id == plan.id);
        // Running, however much of its traffic has been used.
        let available = !profile.banned
            && current
                .as_ref()
                .is_some_and(|sub| sub.quota_bytes > 0 && delivery::unexpired(sub, now));

        if (is_gift || !owns_it)
            && !reset
            && let Some(limit) = extra.and_then(|extra| extra.capacity_limit)
            && plan_counts().await?.get(&plan.id).copied().unwrap_or(0) >= i64::from(limit)
        {
            return Err(refuse("ظرفیت این پلن تکمیل است."));
        }
        let price = plan_period_price(&plan, extra, period)
            .filter(|price| *price >= 0)
            .ok_or_else(|| refuse("دوره انتخابی برای این پلن موجود نیست."))?;
        let (show, renew) = on_sale(&plan, extra);
        if reset {
            if !available || !owns_it {
                return Err(refuse("بازنشانی فقط برای اشتراک فعال فعلی مجاز است."));
            }
        } else if !show && (is_gift || !renew || !owns_it) {
            return Err(refuse("این اشتراک فروخته شده است، لطفاً اشتراک دیگری انتخاب کنید."));
        } else if !is_gift && !renew && owns_it {
            return Err(refuse("این اشتراک قابل تمدید نیست، لطفاً اشتراک دیگری انتخاب کنید."));
        } else if !is_gift && !show && !available {
            return Err(refuse("این اشتراک منقضی شده است، لطفاً اشتراک دیگری انتخاب کنید."));
        }

        let mut new = NewOrder {
            user_id,
            plan_id: plan.id,
            name: &plan.name,
            period,
            due: price,
            exchange_rate,
            source,
            use_wallet,
            ..NewOrder::default()
        };
        if is_gift {
            new.is_gift = true;
            new.order_type = 8;
            new.snapshot = Some(json!(FixedGift::capture(&plan, extra, period)).to_string());
            return place(new).await;
        }
        // Refused here, before any money moves: what has been paid for is always delivered.
        check_reservations(user_id, period, current.as_ref()).await?;

        let coupon = match code {
            Some(code) => Some(validate_coupon(code, user_id, Some(plan.id), Some(period)).await?),
            None => None,
        };
        if let Some(coupon) = coupon.as_ref().filter(|coupon| coupon.is_gift) {
            // Somebody has paid for all of it, on the terms of that day.
            new.due = 0;
            new.discount = price;
            new.order_type = gifts::redemption_type(current.as_ref(), plan.id, now);
            new.snapshot = coupon.gift_custom_snapshot.clone();
            new.exchange_rate = gifts::exchange_rate(coupon).await?.unwrap_or(exchange_rate);
            new.coupon = Some(coupon.clone());
            return place(new).await;
        }
        // The coupon's discount and the customer's own are both taken from the full price.
        let own = price as f64 * f64::from(profile.discount.clamp(0, 100)) / 100.0;
        let discount = coupon.as_ref().map_or(0.0, |coupon| coupon_value(coupon, price)) + own;
        new.discount = (discount.round() as i64).clamp(0, price);
        new.due = price - new.discount;
        new.coupon = coupon;

        new.order_type = match &current {
            _ if reset => 4,
            Some(sub) if !owns_it && delivery::unexpired(sub, now) => 3,
            Some(sub) if owns_it && sub.expires > now => 2,
            _ => 1,
        };
        if new.order_type == 3
            && let Some(sub) = &current
        {
            if !settings::get_bool("plan_change_enable", true).await? {
                return Err(refuse(
                    "در حال حاضر تغییر اشتراک مجاز نیست؛ لطفاً با پشتیبانی تماس بگیرید یا تیکت ثبت کنید",
                ));
            }
            // A plan that will wait for the current one leaves it to its customer until the end.
            if settings::get_bool("surplus_enable", true).await?
                && !wait_for_plan(sub)
                && let Some(credit) = plan_credit::of(sub, now).await?
            {
                new.refund = (credit.amount - new.due).max(0);
                new.due = (new.due - credit.amount).max(0);
                new.credit = Some(credit);
            }
        }
        place(new).await
    }))
    .await
}

/// An order an admin writes for a customer, for the amount the admin names. It waits for its payment
/// like any other.
pub async fn assign_order(
    user_id: u64,
    plan_id: u64,
    period: &str,
    amount: i64,
) -> laravel::Result<(Order, OrderExtra)> {
    if period_months(period).is_none() && !matches!(period, "onetime_price" | "reset_price") {
        return Err(refuse("دوره‌ی اشتراک دارای فرمت نامعتبر است."));
    }
    let exchange_rate = exchange::current().await?;
    db::transaction(async |_| {
        let plan = Plan::find(plan_id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "این اشتراک یافت نشد."))?;
        if has_open_order(user_id).await? {
            return Err(refuse("این کاربر سفارش پرداخت‌نشده دارد؛ امکان تخصیص نیست."));
        }
        let now = laravel::now().timestamp().as_second();
        let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let order_type = match &current {
            _ if period == "reset_price" => 4,
            Some(sub) if sub.plan_id != plan.id => 3,
            Some(sub) if sub.expires > now => 2,
            _ => 1,
        };
        place(NewOrder {
            user_id,
            plan_id: plan.id,
            name: &plan.name,
            period,
            order_type,
            due: amount.max(0),
            exchange_rate,
            source: "admin",
            ..NewOrder::default()
        })
        .await
    })
    .await
}

pub async fn create_custom_order(
    user_id: u64,
    quote_token: &str,
    use_wallet: bool,
    is_gift: bool,
    source: &str,
) -> laravel::Result<(Order, OrderExtra)> {
    let raw = crypt::decrypt_string(quote_token).map_err(|_| refuse("توکن قیمت‌گذاری نامعتبر است."))?;
    let quote: CustomQuotePayload = serde_json::from_str(&raw).map_err(|_| refuse("توکن قیمت‌گذاری نامعتبر است."))?;
    let now = laravel::now().timestamp().as_second();
    if quote.kind != "custom-quote-v1" || quote.user_id != user_id || quote.expires_at < now || quote.is_gift != is_gift
    {
        return Err(refuse("توکن قیمت‌گذاری منقضی یا نامعتبر است."));
    }
    db::transaction(async |_| {
        refuse_second_order(user_id).await?;
        let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        if !is_gift {
            check_reservations(user_id, PACKAGE_PERIOD, current.as_ref()).await?;
        }
        let template = ensure_custom_template_plan(quote.group_id, quote.device_limit, quote.speed_limit).await?;
        place(NewOrder {
            user_id,
            plan_id: template.id,
            name: &format!("بسته دست‌دوز {}GB / {} روز", quote.volume_gb, quote.duration_days),
            period: PACKAGE_PERIOD,
            order_type: match current {
                _ if is_gift => 8,
                Some(_) => 3,
                None => 1,
            },
            due: quote.total_amount,
            discount: quote.discount_amount,
            is_gift,
            snapshot: Some(serde_json::to_string(&quote).map_err(|_| laravel::abort(500))?),
            exchange_rate: quote.exchange_rate,
            source,
            use_wallet,
            trade_no: Some(quote.trade_no.clone()),
            ..NewOrder::default()
        })
        .await
    })
    .await
}

/// Place an order for one unit of a product. The unit is kept for the customer until the order is
/// paid or cancelled.
pub async fn create_product_order(
    user_id: u64,
    product_id: u64,
    options: OrderOptions<'_>,
) -> laravel::Result<(Order, OrderExtra)> {
    let exchange_rate = exchange::current().await?;
    Box::pin(db::transaction(async |_| {
        let product = Product::find(product_id)
            .await?
            .filter(|product| product.show)
            .ok_or_else(|| laravel::abort_with(404, "این محصول در دسترس نیست"))?;
        if product.price < 0 {
            return Err(refuse("قیمت این محصول معتبر نیست"));
        }
        refuse_second_order(user_id).await?;
        if let Some(limit) = product.per_user_limit {
            let bought = OrderExtra::query()
                .join("orders", Order::id.eq(OrderExtra::order_id))
                .filter(Order::user_id.eq(user_id) & OrderExtra::product_id.eq(Some(product.id as i64)))
                .filter(Order::status.is_in(["pending", "processing", "paid", "completed"]))
                .count()
                .await?;
            if bought as i64 >= limit {
                return Err(refuse("به سقف خرید این محصول رسیده‌اید"));
            }
        }
        let unit = match product.delivery_mode.as_str() {
            "stock" => Some(
                free_unit(product.id)
                    .await?
                    .ok_or_else(|| refuse("موجودی این محصول تمام شده است"))?,
            ),
            _ => None,
        };
        let snapshot = json!({
            "id": product.id,
            "name": product.name,
            "category": product.category,
            "delivery_mode": product.delivery_mode,
            "price": product.price,
        });
        let (order, extra) = place(NewOrder {
            user_id,
            plan_id: ensure_system_zero_plan().await?.id,
            name: &product.name,
            period: "product",
            order_type: 10,
            due: product.price,
            product: Some((product.id, snapshot.to_string())),
            exchange_rate,
            source: options.source,
            use_wallet: options.use_wallet,
            ..NewOrder::default()
        })
        .await?;
        if let Some(mut unit) = unit {
            update!(unit {
                status: 1_i32,
                order_id: Some(order.id as i64),
                reserved_at: Some(laravel::now().timestamp().as_second()),
            })
            .await?;
        }
        Ok((order, extra))
    }))
    .await
}

async fn free_unit(product_id: u64) -> laravel::Result<Option<ProductItem>> {
    ProductItem::query()
        .filter(ProductItem::product_id.eq(product_id) & ProductItem::status.eq(0_i32))
        .order_by(ProductItem::id.asc())
        .first()
        .await
}

async fn has_claimed_card(order_id: u64) -> laravel::Result<bool> {
    CardPayment::query()
        .filter(CardPayment::order_id.eq(order_id as i64) & CardPayment::status.eq("claimed"))
        .exists()
        .await
}

/// Cancel an order nobody has paid, and give back what it held: the wallet's part, points, the use
/// of a coupon, a unit of stock.
pub async fn cancel_order_by_id(user_id: u64, order_id: u64, allow_any: bool) -> laravel::Result<()> {
    Box::pin(db::transaction(async |_| {
        let mut order = if allow_any {
            Order::find_or_fail(order_id).await?
        } else {
            Order::query()
                .filter(Order::id.eq(order_id) & Order::user_id.eq(user_id))
                .first_or_fail()
                .await?
        };
        if order.status != "pending" {
            return Err(refuse("فقط سفارش در انتظار قابل لغو است."));
        }
        if has_claimed_card(order.id).await? {
            return Err(refuse(
                "این سفارش یک پرداختِ کارت‌به‌کارتِ در انتظارِ تأیید دارد و قابلِ لغو نیست. لطفاً تا بررسیِ ادمین صبر کنید.",
            ));
        }
        if let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? {
            if let Some(coupon_id) = extra.coupon_id {
                release_coupon(order.id, coupon_id as u64).await?;
            }
            update!(
                ProductItem::query()
                    .filter(ProductItem::order_id.eq(Some(order.id as i64)) & ProductItem::status.eq(1_i32)) {
                    status: 0_i32,
                    order_id: None::<i64>,
                    reserved_at: None::<i64>,
                }
            )
            .await?;
            if extra.balance_amount > 0 {
                create!(Posting {
                    user_id: order.user_id,
                    amount: extra.balance_amount,
                    reference: &format!("order_cancel_refund:{}", order.id),
                })
                .await?;
            }
            loyalty::give_back(&order, &extra).await?;
        }
        update!(order { status: "cancelled" }).await?;
        Ok(())
    }))
    .await
}

// ── Opening orders ─────────────────────────────────────────────────────────

/// What a top-up of this amount gets on top: the highest bonus among the levels it reaches. The
/// setting lists them as `amount:bonus`, in hundreds of tomans as PHP Irboard's does.
pub async fn deposit_bonus(paid: i64) -> laravel::Result<i64> {
    let raw = settings::get_or("deposit_bounus", "[]").await?;
    let levels: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
    let money = |hundreds: &str| -> Option<i64> { Some((hundreds.trim().parse::<f64>().ok()? * 100.0).round() as i64) };
    Ok(levels
        .iter()
        .filter_map(|level| level.split_once(':'))
        .filter_map(|(amount, bonus)| Some((money(amount)?, money(bonus)?)))
        .filter(|(amount, _)| paid >= *amount)
        .map(|(_, bonus)| bonus)
        .fold(0, i64::max))
}

/// Settle an order and deliver what was bought. With `from_wallet`, what is still due is taken from
/// the customer's wallet first; otherwise it has been paid.
///
/// The future is boxed: with everything an order can set off it is a large one, and it runs inside
/// others.
pub fn open_order<'a>(
    order_id: u64,
    callback_no: Option<&'a str>,
    from_wallet: bool,
) -> Pin<Box<dyn Future<Output = laravel::Result<()>> + Send + 'a>> {
    Box::pin(open(order_id, callback_no, from_wallet))
}

async fn open(order_id: u64, callback_no: Option<&str>, from_wallet: bool) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    Box::pin(db::transaction(async |_| {
        let mut order = Order::find_or_fail(order_id).await?;
        if order_status_code(&order.status) == 3 {
            return Ok(());
        }
        if !matches!(order.status.as_str(), "pending" | "processing") {
            return Err(refuse("این سفارش لغو شده است."));
        }
        // Orders of the first version of this panel have nothing but their plan.
        let mut extra = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await?;
        if from_wallet && order.amount > 0 {
            pay_from_wallet(&mut order, extra.as_mut()).await?;
        }
        let prior = Subscription::first_where(Subscription::user_id.eq(order.user_id)).await?;
        match extra.as_mut() {
            Some(extra) if extra.order_type == 9 || extra.period == "deposit" => {
                let bonus = deposit_bonus(order.amount).await?;
                create!(Posting {
                    user_id: order.user_id,
                    amount: order.amount.saturating_add(bonus),
                    reference: &format!("deposit:{}", order.id),
                })
                .await?;
            }
            Some(extra) if extra.product_id.is_some() => deliver_product(&order, extra, now).await?,
            Some(extra) if extra.is_gift => gifts::mint(&order, extra, now).await?,
            extra => delivery::deliver(&order, extra, now).await?,
        }
        if let Some(extra) = &mut extra {
            update!(extra {
                paid_at: Some(now),
                callback_no: callback_no.map(ToOwned::to_owned),
            })
            .await?;
        }
        update!(order { status: "paid" }).await?;
        if let Some(extra) = &extra {
            loyalty::after_open(&order, extra, prior.as_ref()).await;
        }
        Ok(())
    }))
    .await
}

/// Take what is due from the wallet. Money that was in the wallet has earned its commission already.
async fn pay_from_wallet(order: &mut Order, extra: Option<&mut OrderExtra>) -> laravel::Result<()> {
    if extra.as_ref().is_some_and(|extra| extra.period == "deposit") {
        return Err(refuse("شارژ کیف پول از موجودی کیف پول ممکن نیست."));
    }
    if auth_api::ensure_profile(order.user_id).await?.is_staff {
        return Err(refuse("حساب‌های کارمند برای خرید خود از کیف پول پرداخت نمی‌کنند."));
    }
    let due = order.amount;
    if billing::balance(order.user_id).await? < due {
        return Err(refuse("اعتبار حساب کافی نیست."));
    }
    create!(Posting {
        user_id: order.user_id,
        amount: -due,
        reference: &format!("order:{}", order.id),
    })
    .await?;
    let Some(extra) = extra else {
        // There is no other place to see what an old order cost.
        return Ok(());
    };
    update!(order { amount: 0_i64 }).await?;
    let balance_amount = extra.balance_amount + due;
    update!(extra {
        balance_amount,
        invite_user_id: None::<i64>,
        commission_balance: 0_i64,
    })
    .await?;
    Ok(())
}

/// Hand a product over, once. What cannot be delivered now waits for an admin.
async fn deliver_product(order: &Order, extra: &OrderExtra, now: i64) -> laravel::Result<()> {
    let delivered = ProductDelivery::query()
        .filter(ProductDelivery::order_id.eq(order.id as i64))
        .exists()
        .await?;
    if delivered {
        return Ok(());
    }
    let product_id = extra.product_id.unwrap_or(0) as u64;
    let product = Product::find(product_id).await?;
    // The way it was sold: an admin may have changed the product since.
    let sold_as = extra
        .product_snapshot
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|snapshot| snapshot["delivery_mode"].as_str().map(ToOwned::to_owned))
        .or_else(|| product.as_ref().map(|product| product.delivery_mode.clone()))
        .unwrap_or_default();
    // The unit this order has kept is the customer's in any case. After a late payment of a
    // cancelled order it is any that is still there.
    let mut unit = ProductItem::query()
        .filter(ProductItem::order_id.eq(Some(order.id as i64)) & ProductItem::status.eq(1_i32))
        .first()
        .await?;
    if unit.is_none() && sold_as == "stock" {
        unit = free_unit(product_id).await?;
    }
    let (item_id, sealed_data) = if let Some(mut unit) = unit {
        update!(unit {
            status: 2_i32,
            order_id: Some(order.id as i64),
            sold_at: Some(now),
        })
        .await?;
        (Some(unit.id as i64), Some(unit.sealed_data))
    } else if sold_as == "unlimited" {
        (
            None,
            product.as_ref().and_then(|product| product.unlimited_sealed.clone()),
        )
    } else {
        (None, None)
    };
    let done = sealed_data.is_some();
    create!(ProductDelivery {
        order_id: order.id as i64,
        user_id: order.user_id,
        product_id,
        item_id,
        sealed_data,
        status: i32::from(done),
        delivered_at: done.then_some(now),
    })
    .await?;
    if !done {
        let text = format!(
            "🛍 سفارش محصول منتظر تحویل\nمحصول: {}\nسفارش: {}",
            order.name, extra.trade_no
        );
        db::after_commit(move || async move {
            if let Err(error) = platform::notify_admins_telegram(&text).await {
                tracing::warn!(%error, "The admins were not told about a waiting product order");
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

pub async fn create_invite_code(user_id: u64) -> laravel::Result<InviteCode> {
    let limit = settings::get_i64("invite_gen_limit", 5).await?.max(1) as usize;
    let existing = InviteCode::query()
        .filter(InviteCode::user_id.eq(user_id) & InviteCode::status.eq(0_i32))
        .get()
        .await?;
    if existing.len() >= limit {
        return Err(laravel::abort_with(422, "به سقف تعداد کدهای دعوت رسیده‌اید."));
    }
    let code = Uuid::new_v4().simple().to_string()[..8].to_uppercase();
    create!(InviteCode {
        user_id,
        code: &code,
        status: 0_i32,
        pv: 0_i64,
    })
    .await
}

// ── Metered Add-on Groups ──────────────────────────────────────────────────

pub async fn addon_list(user_id: u64) -> laravel::Result<Vec<Value>> {
    let groups = ServerGroup::query()
        .filter(ServerGroup::addon_enabled.eq(true) & ServerGroup::price_per_gb.gt(0_i64))
        .order_by(ServerGroup::id.asc())
        .get()
        .await?;
    let grants: BTreeMap<u64, UserGroup> = UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id))
        .get()
        .await?
        .into_iter()
        .map(|g| (g.group_id, g))
        .collect();
    let balance = billing::balance(user_id).await?;
    let now = laravel::now().timestamp().as_second();
    Ok(groups
        .into_iter()
        .map(|g| {
            let grant = grants.get(&g.id);
            let enabled = grant.is_some_and(|gr| gr.expired_at.is_none_or(|e| e > now));
            json!({
                "group_id": g.id,
                "name": g.name,
                "price_per_gb": g.price_per_gb,
                "note": g.addon_note,
                "enabled": enabled,
                "is_paid": grant.map(|gr| gr.is_paid).unwrap_or(false),
                "unbilled_bytes": grant.map(|gr| gr.unbilled_bytes).unwrap_or(0),
                "min_balance": g.price_per_gb,
                "wallet_balance": balance,
            })
        })
        .collect())
}

pub async fn addon_enable(user_id: u64, group_id: u64) -> laravel::Result<()> {
    let group = ServerGroup::find_or_fail(group_id).await?;
    if !group.addon_enabled || group.price_per_gb <= 0 {
        return Err(laravel::abort_with(422, "این سرویس افزونه برای فروش فعال نیست."));
    }
    let sub = Subscription::first_where(Subscription::user_id.eq(user_id))
        .await?
        .filter(access::active)
        .ok_or_else(|| laravel::abort_with(422, "ابتدا اشتراک فعال داشته باشید."))?;
    let balance = billing::balance(user_id).await?;
    if balance < group.price_per_gb {
        return Err(laravel::abort_with(422, "حداقل اعتبار معادل ۱ گیگابایت لازم است."));
    }
    if let Some(mut existing) = UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id) & UserGroup::group_id.eq(group_id))
        .first()
        .await?
    {
        update!(existing {
            is_paid: true,
            expired_at: (sub.expires > 0).then_some(sub.expires),
        })
        .await?;
    } else {
        create!(UserGroup {
            user_id,
            group_id,
            is_paid: true,
            unbilled_bytes: 0_i64,
            expired_at: (sub.expires > 0).then_some(sub.expires),
        })
        .await?;
    }
    Ok(())
}

pub async fn addon_disable(user_id: u64, group_id: u64) -> laravel::Result<()> {
    UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id) & UserGroup::group_id.eq(group_id) & UserGroup::is_paid.eq(true))
        .delete()
        .await?;
    Ok(())
}

pub async fn addon_usage(user_id: u64) -> laravel::Result<Vec<UserGroupUsage>> {
    UserGroupUsage::query()
        .filter(UserGroupUsage::user_id.eq(user_id))
        .order_by(UserGroupUsage::day.desc())
        .limit(60)
        .get()
        .await
}

/// Foreign-key safe deletion of a coupon and its usage history.
pub async fn drop_coupon(id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        CouponUsage::query()
            .filter(CouponUsage::coupon_id.eq(id))
            .delete()
            .await?;
        Coupon::query().filter(Coupon::id.eq(id)).delete().await?;
        Ok(())
    })
    .await
}

/// Foreign-key safe deletion of a giftcard and its usage history.
pub async fn drop_giftcard(id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        GiftcardUsage::query()
            .filter(GiftcardUsage::giftcard_id.eq(id))
            .delete()
            .await?;
        Giftcard::query().filter(Giftcard::id.eq(id)).delete().await?;
        Ok(())
    })
    .await
}

/// Cancel what nobody paid in time: card transfers past their own deadline, with their orders, and
/// any order after two hours. Returns how many of each.
pub async fn expire_pending_orders_and_cards() -> laravel::Result<(usize, usize)> {
    let expired_cards = super::payments::cards::expire_overdue().await?;
    let cutoff = laravel::now().timestamp().as_second() - 7200;
    let mut expired_orders = 0;
    for order in Order::query().filter(Order::status.eq("pending")).get().await? {
        if order.created_at.as_second() < cutoff && cancel_order_by_id(order.user_id, order.id, true).await.is_ok() {
            expired_orders += 1;
        }
    }
    Ok((expired_orders, expired_cards))
}

// PHP's ResetTraffic uses Gregorian dates in config/app.php's timezone.
// This is independent of the Jalali month lengths used to price subscriptions.
pub fn reset_days(now: i64, expires: i64, method: i32) -> Option<i64> {
    if expires <= now {
        return None;
    }
    let today = calendar::date(now)?;
    let expiry = calendar::date(expires)?;
    let remaining = today.days_in_month() - today.day();
    match method {
        0 => Some(remaining.into()),
        1 => Some(i64::from(if expiry.day() >= today.day() {
            expiry.day().min(today.days_in_month()) - today.day()
        } else {
            remaining + expiry.day()
        })),
        3 | 4 => {
            let (month, day) = if method == 3 {
                (1, 1)
            } else {
                (expiry.month(), expiry.day())
            };
            let year = today.year() + i16::from((month, day) <= (today.month(), today.day()));
            let target = laravel::time::civil::Date::new(year, month, 1)
                .ok()?
                .in_tz(calendar::ZONE)
                .ok()?;
            Some((target.timestamp().as_second() + i64::from(day - 1) * 86400 - now) / 86400)
        }
        _ => None,
    }
}

fn should_reset(now: i64, expires: i64, method: i32) -> bool {
    let (Some(day), Some(expiry)) = (calendar::date(now), calendar::date(expires)) else {
        return false;
    };
    expires > now
        && match method {
            0 => day.day() == 1,
            1 => day.day() == expiry.day().min(day.days_in_month()) && expires - now > 25 * 86400,
            3 => day.month() == 1 && day.day() == 1,
            4 => day.month() == expiry.month() && day.day() == expiry.day(),
            _ => false,
        }
}

pub async fn reset_monthly_traffic() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let day_key = calendar::date(now).ok_or_else(|| laravel::abort(500))?;
    let default_method = settings::get_i64("reset_traffic_method", 0).await? as i32;
    let plan_methods: BTreeMap<u64, Option<i32>> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|pe| (pe.plan_id, pe.reset_traffic_method))
        .collect();
    let subs = Subscription::query()
        .filter(Subscription::expires.gt(now))
        .get()
        .await?;

    let mut reset_count = 0usize;
    for mut sub in subs {
        if sub.used_bytes == 0 && sub.uploaded == 0 {
            continue;
        }
        let method = plan_methods
            .get(&sub.plan_id)
            .copied()
            .flatten()
            .unwrap_or(default_method);
        if !should_reset(now, sub.expires, method) {
            continue;
        }
        let dedupe = format!("traffic_reset:{}:{day_key}", sub.user_id);
        if laravel::cache::get::<i32>(&dedupe).await.ok().flatten().is_some() {
            continue;
        }
        update!(sub {
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        let _ = laravel::cache::put(&dedupe, &1_i32, 36.hours()).await;
        reset_count += 1;
    }
    Ok(reset_count)
}

/// Send expiry (<48h) and low-traffic (>=80% used) reminders to opted-in users via email and Telegram.
pub async fn send_remind_notifications() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let profiles = UserProfile::query().filter(UserProfile::banned.eq(false)).get().await?;
    let mut expire_sent = 0usize;
    let mut traffic_sent = 0usize;
    for prof in profiles {
        if !prof.remind_expire && !prof.remind_traffic {
            continue;
        }
        let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? else {
            continue;
        };
        if sub.expires <= now {
            continue;
        }
        let Some(user) = User::find(prof.user_id).await? else {
            continue;
        };
        if prof.remind_expire && sub.expires - now <= 48 * 3600 {
            let key = format!("remind_expire:{}:{}", user.id, sub.expires / 86400);
            if laravel::cache::get::<i32>(&key).await.ok().flatten().is_none() {
                let hours = ((sub.expires - now) / 3600).max(1);
                let msg = format!(
                    "اشتراک شما تا حدود {hours} ساعت دیگر منقضی می‌شود. برای جلوگیری از قطعی، نسبت به تمدید اقدام کنید."
                );
                let _ = auth_api::send_plain_mail(&user.email, "یادآوری انقضای اشتراک", &msg, "remind_expire").await;
                if let Some(tg_id) = prof.telegram_id {
                    let _ = crate::services::platform::send_telegram_text(tg_id, &msg).await;
                }
                let _ = laravel::cache::put(&key, &1_i32, 24.hours()).await;
                expire_sent += 1;
            }
        }
        if prof.remind_traffic && sub.quota_bytes > 0 && (sub.used_bytes * 100 / sub.quota_bytes) >= 80 {
            let key = format!("remind_traffic:{}:{}", user.id, sub.expires / 86400);
            if laravel::cache::get::<i32>(&key).await.ok().flatten().is_none() {
                let pct = (sub.used_bytes * 100 / sub.quota_bytes).min(100);
                let msg =
                    format!("بیش از {pct}٪ از حجم اشتراک شما مصرف شده است. می‌توانید بستهٔ حجمی یا تمدید تهیه کنید.");
                let _ = auth_api::send_plain_mail(&user.email, "یادآوری مصرف حجم اشتراک", &msg, "remind_traffic").await;
                if let Some(tg_id) = prof.telegram_id {
                    let _ = crate::services::platform::send_telegram_text(tg_id, &msg).await;
                }
                let _ = laravel::cache::put(&key, &1_i32, 24.hours()).await;
                traffic_sent += 1;
            }
        }
    }
    Ok(json!({ "expire_sent": expire_sent, "traffic_sent": traffic_sent }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_period_lasts_as_long_as_the_persian_month_it_begins_in() {
        for (day, days) in [("2024-03-01", 29), ("2025-03-01", 30), ("2025-03-22", 31)] {
            let start = format!("{day}T12:00:00Z").parse::<Timestamp>().unwrap().as_second();
            assert_eq!(add_persian_months(start, 1).unwrap() - start, days * 86400);
        }
    }
}
