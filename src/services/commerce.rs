use crate::models::{
    CardPayment, CommissionLog, Coupon, CouponUsage, Giftcard, GiftcardUsage, InviteCode, LoyaltyLog, Order,
    OrderExtra, Payment, PaymentTrack, Plan, PlanExtra, Posting, Product, ProductDelivery, ProductItem, ReservedPlan,
    ServerGroup, Subscription, User, UserGroup, UserGroupUsage, UserProfile,
};
use crate::services::{access, auth_api, billing, protocols::BYTES_PER_GB, settings};
use icu_calendar::{Date, cal::Persian};
use laravel::{
    crypt, db,
    http::client,
    model::{create, update},
    time::{Timestamp, ToSpan},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MAX_RESERVED_PLANS: usize = 10;
const STREAK_GAP_SECONDS: i64 = 2 * 86400;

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

pub fn visible_to(plan: &Plan, extra: Option<&PlanExtra>, sub: Option<&Subscription>) -> bool {
    match extra {
        None => plan.enabled,
        Some(e) => {
            e.custom_key.is_none()
                && ((plan.enabled && e.show) || (!e.show && e.renew && sub.is_some_and(|s| s.plan_id == plan.id)))
        }
    }
}

pub fn wait_for_plan(sub: &Subscription) -> bool {
    sub.expires != 0 && access::active(sub) && sub.quota_bytes.saturating_sub(sub.used_bytes) > 100 * 1024 * 1024
}

async fn check_reservations(user_id: u64) -> laravel::Result<()> {
    if ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0_i32))
        .get()
        .await?
        .len()
        >= MAX_RESERVED_PLANS
    {
        return Err(laravel::abort_with(422, "حداکثر ۱۰ بسته رزرو مجاز است."));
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
    let rate = settings::current_exchange_rate().await?;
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
            let (c, d) = validate_coupon(code, user_id, None, Some("custom_price"), tariff).await?;
            if c.is_gift {
                return Err(laravel::abort_with(422, "کد هدیه روی بسته دست‌دوز قابل استفاده نیست."));
            }
            discount = discount.saturating_add(d);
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

// Fixed gifts carry the purchased terms even when the public tariff changes.
#[derive(Serialize, Deserialize, PartialEq)]
struct FixedGift {
    kind: String,
    version: u8,
    source_plan_id: u64,
    period: String,
    name: String,
    quota_gib: i64,
    group_id: Option<i64>,
    device_limit: Option<i32>,
    speed_limit: Option<i32>,
    reset_traffic_method: Option<i32>,
    carry_over_days: bool,
}

impl FixedGift {
    fn capture(plan: &Plan, ex: Option<&PlanExtra>, period: &str) -> Self {
        Self {
            kind: "fixed_gift".into(),
            version: 1,
            source_plan_id: plan.id,
            period: period.into(),
            name: plan.name.clone(),
            quota_gib: plan.quota_gib,
            group_id: ex.and_then(|e| e.group_id),
            device_limit: ex.and_then(|e| e.device_limit),
            speed_limit: ex.and_then(|e| e.speed_limit),
            reset_traffic_method: ex.and_then(|e| e.reset_traffic_method),
            carry_over_days: ex.is_some_and(|e| e.carry_over_days),
        }
    }

    async fn resolve(&self, period: &str) -> laravel::Result<u64> {
        if self.version != 1 || self.kind != "fixed_gift" || self.period != period {
            return Err(laravel::abort(422));
        }
        if let Some(current) = Plan::find(self.source_plan_id).await? {
            let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(current.id)).await?;
            if Self::capture(&current, extra.as_ref(), period) == *self {
                return Ok(current.id);
            }
        }
        let key = format!("gift-{}", access::hash(&json!(self).to_string()));
        if let Some(ex) = PlanExtra::first_where(PlanExtra::custom_key.eq(&key)).await? {
            return Ok(ex.plan_id);
        }
        let plan = create!(Plan {
            name: &self.name,
            quota_gib: self.quota_gib,
            months: period_months(period).unwrap_or(1),
            price: 0_i64,
            enabled: false,
        })
        .await?;
        create!(PlanExtra {
            plan_id: plan.id,
            group_id: self.group_id,
            content: "",
            sort: 0_i32,
            capacity_limit: None::<i32>,
            speed_limit: self.speed_limit,
            device_limit: self.device_limit,
            reset_traffic_method: self.reset_traffic_method,
            renew: false,
            show: false,
            carry_over_days: self.carry_over_days,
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
        Ok(plan.id)
    }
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

pub async fn validate_coupon(
    code: &str,
    user_id: u64,
    plan_id: Option<u64>,
    period: Option<&str>,
    amount: i64,
) -> laravel::Result<(Coupon, i64)> {
    let clean = code.trim();
    let coupon = Coupon::first_where(Coupon::code.eq(clean))
        .await?
        .ok_or_else(|| laravel::abort_with(422, "کد تخفیف معتبر نیست."))?;
    let now = laravel::now().timestamp().as_second();
    if coupon.is_gift
        && (coupon.gift_plan_id.map(|id| id as u64) != plan_id
            || coupon.gift_period.as_deref() != period
            || plan_id.is_none())
    {
        return Err(laravel::abort_with(
            422,
            "این هدیه فقط برای پلن و دورهٔ خریداری‌شده معتبر است.",
        ));
    }
    if !coupon.show && !coupon.is_gift {
        return Err(laravel::abort_with(422, "این کد تخفیف غیرفعال است."));
    }
    if coupon.started_at > now || coupon.ended_at < now {
        return Err(laravel::abort_with(422, "کد تخفیف منقضی شده یا هنوز شروع نشده است."));
    }
    if let Some(owner) = coupon.owner_user_id
        && owner as u64 != user_id
    {
        return Err(laravel::abort_with(422, "این کد تخفیف اختصاصی حساب دیگری است."));
    }
    if let Some(limit) = coupon.limit_use
        && coupon.used_count >= limit
    {
        return Err(laravel::abort_with(422, "ظرفیت استفاده از کد تخفیف تکمیل شده است."));
    }
    if let Some(per_user) = coupon.limit_use_with_user {
        let count = CouponUsage::query()
            .filter(CouponUsage::coupon_id.eq(coupon.id) & CouponUsage::user_id.eq(user_id))
            .get()
            .await?
            .len() as i32;
        if count >= per_user {
            return Err(laravel::abort_with(422, "سقف استفاده شما از این کد تخفیف پر شده است."));
        }
    }
    let allowed_plans: Vec<u64> = serde_json::from_str::<Vec<Value>>(&coupon.limit_plan_ids)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .collect();
    if !allowed_plans.is_empty()
        && let Some(pid) = plan_id
        && !allowed_plans.contains(&pid)
    {
        return Err(laravel::abort_with(422, "کد تخفیف شامل این پلن نمی‌شود."));
    }
    let allowed_periods: Vec<String> = serde_json::from_str(&coupon.limit_period).unwrap_or_default();
    if !allowed_periods.is_empty()
        && let Some(per) = period
        && !allowed_periods.iter().any(|p| p == per)
    {
        return Err(laravel::abort_with(422, "کد تخفیف شامل این دوره نیست."));
    }
    let discount = match coupon.coupon_type {
        1 => coupon.value.min(amount),
        2 => ((amount as f64) * (coupon.value.clamp(0, 100) as f64) / 100.0).round() as i64,
        _ => 0,
    }
    .min(amount)
    .max(0);
    Ok((coupon, discount))
}

// ── Order Creation & Fulfillment ───────────────────────────────────────────

pub async fn create_api_order(
    user_id: u64,
    plan_id: u64,
    period: &str,
    coupon_code: Option<&str>,
    deposit_amount: Option<i64>,
    is_gift: bool,
    source: &str,
) -> laravel::Result<(Order, OrderExtra)> {
    create_order_with_options(
        user_id,
        plan_id,
        period,
        coupon_code,
        deposit_amount,
        is_gift,
        OrderOptions {
            source,
            use_wallet: false,
        },
    )
    .await
}

pub struct OrderOptions<'a> {
    pub source: &'a str,
    pub use_wallet: bool,
}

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
    let rate = settings::current_exchange_rate().await?;
    db::transaction(async |_| {
        if Order::query()
            .filter(Order::user_id.eq(user_id) & Order::status.eq("pending"))
            .first()
            .await?
            .is_some()
        {
            return Err(laravel::abort_with(422, "ابتدا سفارش باز قبلی را پرداخت یا لغو کنید."));
        }
        let profile = auth_api::ensure_profile(user_id).await?;
        let trade_no = generate_trade_no();

        // Wallet deposit order (plan_id == 0)
        if is_gift && (plan_id == 0 || matches!(period, "deposit" | "reset_price")) {
            return Err(laravel::abort_with(422, "فقط اشتراک قابل هدیه است."));
        }
        if plan_id == 0 || period == "deposit" {
            let amt = deposit_amount.unwrap_or(0);
            if !(1_000..=1_000_000_000_000).contains(&amt) {
                return Err(laravel::abort_with(422, "مبلغ شارژ کیف پول معتبر نیست."));
            }
            let sys_plan = ensure_system_zero_plan().await?;
            let order = create!(Order {
                user_id,
                plan_id: sys_plan.id,
                name: "شارژ کیف پول",
                amount: amt,
                status: "pending",
            })
            .await?;
            let extra = create!(OrderExtra {
                order_id: order.id,
                trade_no: &trade_no,
                period: "deposit",
                order_type: 9_i32,
                coupon_id: None::<i64>,
                discount_amount: 0_i64,
                balance_amount: 0_i64,
                surplus_amount: 0_i64,
                refund_amount: 0_i64,
                loyalty_points: 0_i64,
                loyalty_amount: 0_i64,
                payment_id: None::<i64>,
                callback_no: None::<String>,
                is_gift: false,
                gift_coupon_id: None::<i64>,
                gift_code: None::<String>,
                custom_snapshot: None::<String>,
                product_id: None::<i64>,
                product_snapshot: None::<String>,
                exchange_rate: rate,
                source,
                paid_at: None::<i64>,
                commission_status: 0_i32,
                commission_balance: 0_i64,
                invite_user_id: profile.invite_user_id,
            })
            .await?;
            return Ok((order, extra));
        }

        let plan = Plan::find_or_fail(plan_id).await?;
        let plan_extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
        let existing_sub = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let same = existing_sub.as_ref().filter(|s| s.plan_id == plan.id);
        let ex = plan_extra.as_ref();
        if period == "reset_price" {
            if !same.is_some_and(access::active) {
                return Err(laravel::abort_with(422, "بازنشانی فقط برای اشتراک فعال فعلی مجاز است."));
            }
        } else {
            if !visible_to(
                &plan,
                ex,
                if is_gift {
                    None
                } else {
                    same.filter(|s| access::active(s))
                },
            ) || (!is_gift && same.is_some() && ex.is_some_and(|e| !e.renew))
            {
                return Err(laravel::abort_with(422, "امکان خرید یا تمدید این پلن وجود ندارد."));
            }
            if (is_gift || same.is_none())
                && let Some(limit) = ex.and_then(|e| e.capacity_limit)
                && plan_counts().await?.get(&plan_id).copied().unwrap_or(0) >= i64::from(limit)
            {
                return Err(laravel::abort_with(422, "ظرفیت این پلن تکمیل است."));
            }
            if !is_gift && existing_sub.as_ref().is_some_and(wait_for_plan) {
                check_reservations(user_id).await?;
            }
        }
        let raw_price = plan_period_price(&plan, plan_extra.as_ref(), period)
            .filter(|v| *v >= 0)
            .ok_or_else(|| laravel::abort_with(422, "دوره انتخابی برای این پلن موجود نیست."))?;
        if is_gift && coupon_code.is_some_and(|c| !c.trim().is_empty()) {
            return Err(laravel::abort_with(422, "کد تخفیف برای خرید هدیه مجاز نیست."));
        }

        let mut coupon_id = None;
        let mut discount = 0_i64;
        if !is_gift {
            if let Some(code) = coupon_code.map(str::trim).filter(|s| !s.is_empty()) {
                let (mut coupon, d) = validate_coupon(code, user_id, Some(plan.id), Some(period), raw_price).await?;
                coupon_id = Some(coupon.id as i64);
                discount += d;
                let used = coupon.used_count + 1;
                update!(coupon { used_count: used }).await?;
            }
            if profile.discount > 0 {
                let vip = ((raw_price as f64) * (profile.discount.min(100) as f64) / 100.0).round() as i64;
                discount += vip;
            }
        }
        discount = discount.min(raw_price);
        let net = raw_price - discount;
        let wallet = if use_wallet && !profile.is_staff && net > 0 {
            billing::balance(user_id).await?.clamp(0, net)
        } else {
            0
        };
        let final_amount = net - wallet;
        let order_type = if is_gift {
            8
        } else if period == "reset_price" {
            4
        } else if let Some(sub) = &existing_sub {
            if access::active(sub) {
                if sub.plan_id == plan.id { 2 } else { 3 }
            } else {
                1
            }
        } else {
            1
        };

        let order = create!(Order {
            user_id,
            plan_id: plan.id,
            name: &plan.name,
            amount: final_amount,
            status: "pending",
        })
        .await?;
        if wallet > 0 {
            create!(Posting {
                user_id,
                amount: -wallet,
                reference: &format!("order_wallet:{}", order.id)
            })
            .await?;
        }
        if let Some(cid) = coupon_id {
            create!(CouponUsage {
                coupon_id: cid as u64,
                user_id,
                order_id: Some(order.id as i64),
            })
            .await?;
        }
        let gift_snapshot = is_gift.then(|| json!(FixedGift::capture(&plan, ex, period)).to_string());
        let extra = create!(OrderExtra {
            order_id: order.id,
            trade_no: &trade_no,
            period,
            order_type,
            coupon_id,
            discount_amount: discount,
            balance_amount: wallet,
            surplus_amount: 0_i64,
            refund_amount: 0_i64,
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
            payment_id: None::<i64>,
            callback_no: None::<String>,
            is_gift,
            gift_coupon_id: None::<i64>,
            gift_code: None::<String>,
            custom_snapshot: gift_snapshot,
            product_id: None::<i64>,
            product_snapshot: None::<String>,
            exchange_rate: rate,
            source,
            paid_at: None::<i64>,
            commission_status: 0_i32,
            commission_balance: 0_i64,
            invite_user_id: profile.invite_user_id,
        })
        .await?;
        Ok((order, extra))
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
    let raw =
        crypt::decrypt_string(quote_token).map_err(|_| laravel::abort_with(422, "توکن قیمت‌گذاری نامعتبر است."))?;
    let quote: CustomQuotePayload =
        serde_json::from_str(&raw).map_err(|_| laravel::abort_with(422, "توکن قیمت‌گذاری نامعتبر است."))?;
    let now = laravel::now().timestamp().as_second();
    if quote.kind != "custom-quote-v1" || quote.user_id != user_id || quote.expires_at < now || quote.is_gift != is_gift
    {
        return Err(laravel::abort_with(422, "توکن قیمت‌گذاری منقضی یا نامعتبر است."));
    }
    db::transaction(async |_| {
        if Order::query()
            .filter(Order::user_id.eq(user_id) & Order::status.eq("pending"))
            .first()
            .await?
            .is_some()
        {
            return Err(laravel::abort_with(422, "ابتدا سفارش باز قبلی را پرداخت یا لغو کنید."));
        }
        if !is_gift
            && Subscription::first_where(Subscription::user_id.eq(user_id))
                .await?
                .as_ref()
                .is_some_and(wait_for_plan)
        {
            check_reservations(user_id).await?;
        }
        let template = ensure_custom_template_plan(quote.group_id, quote.device_limit, quote.speed_limit).await?;
        let profile = auth_api::ensure_profile(user_id).await?;
        let wallet = if use_wallet && !profile.is_staff {
            billing::balance(user_id).await?.max(0).min(quote.total_amount)
        } else {
            0
        };
        let payable = quote.total_amount - wallet;
        let name = format!("بسته دست‌دوز {}GB / {} روز", quote.volume_gb, quote.duration_days);
        let order = create!(Order {
            user_id,
            plan_id: template.id,
            name: &name,
            amount: payable,
            status: "pending",
        })
        .await?;
        let snap = serde_json::to_string(&quote).unwrap_or_default();
        let extra = create!(OrderExtra {
            order_id: order.id,
            trade_no: &quote.trade_no,
            period: "custom_price",
            order_type: if is_gift { 8 } else { 1 },
            coupon_id: None::<i64>,
            discount_amount: quote.discount_amount,
            balance_amount: wallet,
            surplus_amount: 0_i64,
            refund_amount: 0_i64,
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
            payment_id: None::<i64>,
            callback_no: None::<String>,
            is_gift,
            gift_coupon_id: None::<i64>,
            gift_code: None::<String>,
            custom_snapshot: Some(snap),
            product_id: None::<i64>,
            product_snapshot: None::<String>,
            exchange_rate: quote.exchange_rate,
            source,
            paid_at: None::<i64>,
            commission_status: 0_i32,
            commission_balance: 0_i64,
            invite_user_id: profile.invite_user_id,
        })
        .await?;
        if wallet > 0 {
            let reference = format!("order_wallet:{}", order.id);
            create!(Posting {
                user_id,
                amount: -wallet,
                reference: &reference,
            })
            .await?;
        }
        Ok((order, extra))
    })
    .await
}

pub async fn create_product_order(user_id: u64, product_id: u64, source: &str) -> laravel::Result<(Order, OrderExtra)> {
    let rate = settings::current_exchange_rate().await?;
    db::transaction(async |_| {
        if Order::query()
            .filter(Order::user_id.eq(user_id) & Order::status.eq("pending"))
            .first()
            .await?
            .is_some()
        {
            return Err(laravel::abort_with(422, "ابتدا سفارش باز قبلی را پرداخت یا لغو کنید."));
        }
        let product = Product::find_or_fail(product_id).await?;
        if !product.show {
            return Err(laravel::abort_with(422, "این محصول در دسترس نیست."));
        }
        let mut reserved_item = None;
        if product.delivery_mode == "stock" {
            let item = ProductItem::query()
                .filter(ProductItem::product_id.eq(product.id) & ProductItem::status.eq(0_i32))
                .order_by(ProductItem::id.asc())
                .first()
                .await?
                .ok_or_else(|| laravel::abort_with(422, "موجودی این محصول تمام شده است."))?;
            reserved_item = Some(item);
        }
        let sys_plan = ensure_system_zero_plan().await?;
        let profile = auth_api::ensure_profile(user_id).await?;
        let trade_no = generate_trade_no();
        let order = create!(Order {
            user_id,
            plan_id: sys_plan.id,
            name: &product.name,
            amount: product.price,
            status: "pending",
        })
        .await?;
        let now = laravel::now().timestamp().as_second();
        if let Some(mut item) = reserved_item {
            update!(item {
                status: 1_i32,
                order_id: Some(order.id as i64),
                reserved_at: Some(now),
            })
            .await?;
        }
        let snap = json!({
            "id": product.id,
            "name": product.name,
            "category": product.category,
            "delivery_mode": product.delivery_mode,
            "price": product.price,
        })
        .to_string();
        let extra = create!(OrderExtra {
            order_id: order.id,
            trade_no: &trade_no,
            period: "product",
            order_type: 10_i32,
            coupon_id: None::<i64>,
            discount_amount: 0_i64,
            balance_amount: 0_i64,
            surplus_amount: 0_i64,
            refund_amount: 0_i64,
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
            payment_id: None::<i64>,
            callback_no: None::<String>,
            is_gift: false,
            gift_coupon_id: None::<i64>,
            gift_code: None::<String>,
            custom_snapshot: None::<String>,
            product_id: Some(product.id as i64),
            product_snapshot: Some(snap),
            exchange_rate: rate,
            source,
            paid_at: None::<i64>,
            commission_status: 0_i32,
            commission_balance: 0_i64,
            invite_user_id: profile.invite_user_id,
        })
        .await?;
        Ok((order, extra))
    })
    .await
}

pub async fn cancel_order_by_id(user_id: u64, order_id: u64, allow_any: bool) -> laravel::Result<()> {
    db::transaction(async |_| {
        let mut order = if allow_any {
            Order::find_or_fail(order_id).await?
        } else {
            Order::query()
                .filter(Order::id.eq(order_id) & Order::user_id.eq(user_id))
                .first_or_fail()
                .await?
        };
        if order.status != "pending" {
            return Err(laravel::abort_with(422, "فقط سفارش در انتظار قابل لغو است."));
        }
        if let Some(cp) = CardPayment::query()
            .filter(CardPayment::order_id.eq(order.id as i64) & CardPayment::status.eq("claimed"))
            .first()
            .await?
        {
            let _ = cp;
            return Err(laravel::abort_with(
                422,
                "رسید کارت به کارت در حال بررسی است و لغو ممکن نیست.",
            ));
        }
        if let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? {
            // Release reserved stock item
            if extra.period == "product"
                && let Some(mut item) = ProductItem::query()
                    .filter(ProductItem::order_id.eq(Some(order.id as i64)) & ProductItem::status.eq(1_i32))
                    .first()
                    .await?
            {
                update!(item {
                    status: 0_i32,
                    order_id: None::<i64>,
                    reserved_at: None::<i64>,
                })
                .await?;
            }
            // Refund reserved wallet amount if any
            if extra.balance_amount > 0 {
                let ref_id = format!("order_cancel_refund:{}", order.id);
                if Posting::first_where(Posting::reference.eq(&ref_id)).await?.is_none() {
                    create!(Posting {
                        user_id: order.user_id,
                        amount: extra.balance_amount,
                        reference: &ref_id,
                    })
                    .await?;
                }
            }
            // Refund locked loyalty points
            if extra.loyalty_points > 0 {
                let _ = adjust_loyalty_points(
                    order.user_id,
                    extra.loyalty_points,
                    "order_cancel",
                    &extra.trade_no,
                    Some(order.id as i64),
                )
                .await;
            }
        }
        update!(order { status: "cancelled" }).await?;
        Ok(())
    })
    .await
}

pub async fn deposit_bonus(amount: i64) -> laravel::Result<i64> {
    let raw = settings::get_or("deposit_bounus", "[]").await?;
    let tiers: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
    let mut best = 0_i64;
    for entry in tiers {
        if let Some((min_s, bonus_s)) = entry.split_once(':')
            && let (Ok(min_v), Ok(bonus_v)) = (min_s.trim().parse::<i64>(), bonus_s.trim().parse::<i64>())
            && amount >= min_v
        {
            best = best.max(bonus_v);
        }
    }
    Ok(best)
}

pub async fn open_order(order_id: u64, callback_no: Option<&str>, use_wallet_now: bool) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        let mut order = Order::find_or_fail(order_id).await?;
        if order.status == "paid" {
            return Ok(());
        }
        if order.status != "pending" {
            return Err(laravel::abort_with(422, "این سفارش لغو شده است."));
        }
        let mut extra = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await?;

        if use_wallet_now && extra.as_ref().is_some_and(|ex| ex.period == "deposit") {
            return Err(laravel::abort_with(422, "شارژ کیف پول از موجودی کیف پول ممکن نیست."));
        }
        if use_wallet_now && order.amount > 0 {
            let bal = billing::balance(order.user_id).await?;
            if bal < order.amount {
                return Err(laravel::abort_with(422, "اعتبار حساب کافی نیست."));
            }
            let reference = format!("order:{}", order.id);
            create!(Posting {
                user_id: order.user_id,
                amount: -order.amount,
                reference: &reference,
            })
            .await?;
            if let Some(ref mut ex) = extra {
                let nb = ex.balance_amount + order.amount;
                update!(ex { balance_amount: nb }).await?;
            }
        }

        let period = extra
            .as_ref()
            .map(|e| e.period.clone())
            .unwrap_or_else(|| "month_price".into());
        let is_gift = extra.as_ref().is_some_and(|e| e.is_gift);
        let order_type = extra.as_ref().map(|e| e.order_type).unwrap_or(1);
        let prior_sub = Subscription::first_where(Subscription::user_id.eq(order.user_id)).await?;

        // 1. Wallet Deposit
        if order_type == 9 || period == "deposit" {
            let bonus = deposit_bonus(order.amount).await?;
            let credit = order.amount.saturating_add(bonus);
            let reference = format!("deposit:{}", order.id);
            create!(Posting {
                user_id: order.user_id,
                amount: credit,
                reference: &reference,
            })
            .await?;
        }
        // 2. Digital Product Order
        else if period == "product"
            && let Some(pid) = extra.as_ref().and_then(|e| e.product_id)
        {
            let product = Product::find_or_fail(pid as u64).await?;
            match product.delivery_mode.as_str() {
                "unlimited" => {
                    create!(ProductDelivery {
                        order_id: order.id as i64,
                        user_id: order.user_id,
                        product_id: product.id,
                        item_id: None::<i64>,
                        sealed_data: product.unlimited_sealed.as_deref(),
                        status: 1_i32,
                        delivered_at: Some(now),
                    })
                    .await?;
                }
                "stock" => {
                    let mut chosen = ProductItem::query()
                        .filter(ProductItem::order_id.eq(Some(order.id as i64)) & ProductItem::status.eq(1_i32))
                        .first()
                        .await?;
                    if chosen.is_none() {
                        chosen = ProductItem::query()
                            .filter(ProductItem::product_id.eq(product.id) & ProductItem::status.eq(0_i32))
                            .order_by(ProductItem::id.asc())
                            .first()
                            .await?;
                    }
                    if let Some(mut item) = chosen {
                        let sealed = item.sealed_data.clone();
                        let item_id = item.id;
                        update!(item {
                            status: 2_i32,
                            order_id: Some(order.id as i64),
                            sold_at: Some(now),
                        })
                        .await?;
                        create!(ProductDelivery {
                            order_id: order.id as i64,
                            user_id: order.user_id,
                            product_id: product.id,
                            item_id: Some(item_id as i64),
                            sealed_data: Some(sealed),
                            status: 1_i32,
                            delivered_at: Some(now),
                        })
                        .await?;
                    } else {
                        create!(ProductDelivery {
                            order_id: order.id as i64,
                            user_id: order.user_id,
                            product_id: product.id,
                            item_id: None::<i64>,
                            sealed_data: None::<String>,
                            status: 0_i32,
                            delivered_at: None::<i64>,
                        })
                        .await?;
                    }
                }
                _ => {
                    create!(ProductDelivery {
                        order_id: order.id as i64,
                        user_id: order.user_id,
                        product_id: product.id,
                        item_id: None::<i64>,
                        sealed_data: None::<String>,
                        status: 0_i32,
                        delivered_at: None::<i64>,
                    })
                    .await?;
                }
            }
        }
        // 3. Purchased Gift Order -> mint single-use gift code
        else if is_gift {
            let code = format!("GIFT-{}", Uuid::new_v4().simple().to_string().to_uppercase());
            let custom_snap = extra.as_ref().and_then(|e| e.custom_snapshot.clone());
            let coupon = create!(Coupon {
                code: &code,
                name: &format!("هدیه: {}", order.name),
                coupon_type: 2_i32,
                value: 100_i64,
                show: false,
                limit_use: Some(1_i32),
                limit_use_with_user: Some(1_i32),
                limit_plan_ids: "[]",
                limit_period: "[]",
                owner_user_id: None::<i64>,
                is_gift: true,
                gift_plan_id: Some(order.plan_id as i64),
                gift_period: Some(period.clone()),
                gift_custom_snapshot: custom_snap,
                used_count: 0_i32,
                started_at: now - 60,
                ended_at: now + 365 * 86400,
            })
            .await?;
            if let Some(ref mut ex) = extra {
                update!(ex {
                    gift_coupon_id: Some(coupon.id as i64),
                    gift_code: Some(code),
                })
                .await?;
            }
        }
        // 4. Custom Plan or Standard Plan Subscription (with Reserved Plans queue)
        else {
            let custom_quote = extra
                .as_ref()
                .and_then(|e| e.custom_snapshot.as_deref())
                .and_then(|s| serde_json::from_str::<CustomQuotePayload>(s).ok());
            let plan = Plan::find_or_fail(order.plan_id).await?;
            let (quota_bytes, duration_days, months_opt) = if let Some(ref q) = custom_quote {
                (q.volume_gb * BYTES_PER_GB, q.duration_days, None)
            } else {
                let m = period_months(&period).unwrap_or(plan.months);
                (plan.quota_gib * BYTES_PER_GB, m * 30, Some(m))
            };

            let should_reserve = period != "reset_price" && prior_sub.as_ref().is_some_and(wait_for_plan);

            if should_reserve {
                let queued = ReservedPlan::query()
                    .filter(ReservedPlan::user_id.eq(order.user_id) & ReservedPlan::status.eq(0_i32))
                    .get()
                    .await?
                    .len();
                if queued >= MAX_RESERVED_PLANS {
                    return Err(laravel::abort_with(422, "حداکثر ۱۰ بسته رزرو مجاز است."));
                }
                create!(ReservedPlan {
                    user_id: order.user_id,
                    order_id: Some(order.id as i64),
                    plan_id: plan.id as i64,
                    period: &period,
                    quota_bytes,
                    duration_days,
                    custom_snapshot: extra.as_ref().and_then(|e| e.custom_snapshot.clone()),
                    status: 0_i32,
                    activated_at: None::<i64>,
                })
                .await?;
            } else {
                apply_plan_to_user(
                    order.user_id,
                    plan.id,
                    &period,
                    quota_bytes,
                    duration_days,
                    months_opt,
                    now,
                )
                .await?;
            }
        }

        if let Some(ref mut ex) = extra {
            update!(ex {
                paid_at: Some(now),
                callback_no: callback_no.map(ToOwned::to_owned),
            })
            .await?;
        }
        update!(order { status: "paid" }).await?;

        // Commission & Loyalty rewards (non-deposit orders)
        if order_type != 9 && period != "deposit" {
            let trade_no = extra
                .as_ref()
                .map(|e| e.trade_no.clone())
                .unwrap_or_else(|| format!("ORD{}", order.id));
            let net_paid = extra
                .as_ref()
                .map(|e| {
                    let total = if use_wallet_now {
                        e.balance_amount
                    } else {
                        order.amount + e.balance_amount
                    };
                    (total - e.refund_amount).max(0)
                })
                .unwrap_or(order.amount);
            if net_paid > 0 {
                award_commissions(order.user_id, &trade_no, net_paid).await?;
                award_loyalty_for_order(order.user_id, order.id, &trade_no, net_paid, prior_sub.as_ref()).await?;
            }
        }
        Ok(())
    })
    .await
}

pub async fn apply_plan_to_user(
    user_id: u64,
    plan_id: u64,
    period: &str,
    quota_bytes: i64,
    duration_days: i32,
    months_opt: Option<i32>,
    now: i64,
) -> laravel::Result<Subscription> {
    let sub = if let Some(mut existing) = Subscription::first_where(Subscription::user_id.eq(user_id)).await? {
        if period == "reset_price" {
            update!(existing {
                used_bytes: 0_i64,
                uploaded: 0_i64,
            })
            .await?;
            existing
        } else {
            let is_same_active = period != "onetime_price" && wait_for_plan(&existing) && existing.plan_id == plan_id;
            let quota_bytes = if period == "onetime_price" && existing.expires == 0 {
                quota_bytes.saturating_add(existing.quota_bytes.saturating_sub(existing.used_bytes).max(0))
            } else {
                quota_bytes
            };
            let base = if is_same_active { existing.expires } else { now };
            let end = if period == "onetime_price" {
                0_i64
            } else if let Some(months) = months_opt {
                add_persian_months(base, months)?
            } else {
                base + i64::from(duration_days) * 86400
            };
            let used = if is_same_active { existing.used_bytes } else { 0 };
            let uploaded = if is_same_active { existing.uploaded } else { 0 };
            update!(existing {
                plan_id,
                expires: end,
                quota_bytes,
                used_bytes: used,
                uploaded: uploaded,
            })
            .await?;
            existing
        }
    } else {
        let end = if period == "onetime_price" {
            0_i64
        } else if let Some(months) = months_opt {
            add_persian_months(now, months)?
        } else {
            now + i64::from(duration_days) * 86400
        };
        create!(Subscription {
            user_id,
            plan_id,
            expires: end,
            quota_bytes,
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?
    };

    access::issue(user_id, false).await?;
    // Sync paid add-on grant expiry to match subscription expiry
    let grants = UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id) & UserGroup::is_paid.eq(true))
        .get()
        .await?;
    for mut g in grants {
        update!(g {
            expired_at: (sub.expires > 0).then_some(sub.expires),
        })
        .await?;
    }
    // Copy plan group_id / device_limit / speed_limit to profile
    if let Some(pe) = PlanExtra::first_where(PlanExtra::plan_id.eq(plan_id)).await? {
        let mut prof = auth_api::ensure_profile(user_id).await?;
        let gid = pe.group_id.or(prof.group_id);
        let dlim = pe.device_limit.unwrap_or(prof.device_limit);
        let slim = pe.speed_limit.unwrap_or(prof.speed_limit);
        update!(prof {
            group_id: gid,
            device_limit: dlim,
            speed_limit: slim,
        })
        .await?;
    }
    Ok(sub)
}

pub async fn activate_due_reserved_plans() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let waiting = ReservedPlan::query()
        .filter(ReservedPlan::status.eq(0_i32))
        .order_by(ReservedPlan::id.asc())
        .get()
        .await?;
    let mut activated = 0;
    for item in waiting {
        activated += db::transaction(async |_| {
            let mut res = ReservedPlan::find_or_fail(item.id).await?;
            if res.status != 0 {
                return Ok(0_usize);
            }
            let sub = Subscription::first_where(Subscription::user_id.eq(res.user_id)).await?;
            let need_activate = sub.as_ref().is_none_or(|s| !wait_for_plan(s));
            if !need_activate {
                return Ok(0_usize);
            }
            let mut pid = res.plan_id as u64;
            if let Some(raw) = &res.custom_snapshot
                && let Ok(gift) = serde_json::from_str::<FixedGift>(raw)
            {
                pid = gift.resolve(&res.period).await?;
            }
            let months = period_months(&res.period);
            apply_plan_to_user(
                res.user_id,
                pid,
                &res.period,
                res.quota_bytes,
                res.duration_days,
                months,
                now,
            )
            .await?;
            update!(res {
                status: 1_i32,
                activated_at: Some(now),
            })
            .await?;
            Ok(1_usize)
        })
        .await?;
    }
    Ok(activated)
}

// ── Giftcards & Purchased Gift Redemption ──────────────────────────────────

pub async fn redeem_giftcard(user_id: u64, code: &str) -> laravel::Result<Value> {
    let clean = code.trim();
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        // 1. Check purchased gift coupon first
        if let Some(mut coupon) = Coupon::query()
            .filter(Coupon::code.eq(clean) & Coupon::is_gift.eq(true))
            .first()
            .await?
        {
            if coupon.started_at > now || coupon.ended_at < now {
                return Err(laravel::abort_with(422, "کد هدیه منقضی شده است."));
            }
            if coupon.limit_use.is_some_and(|l| coupon.used_count >= l) {
                return Err(laravel::abort_with(422, "این کد هدیه قبلاً استفاده شده است."));
            }
            let mut pid = coupon
                .gift_plan_id
                .filter(|id| *id > 0)
                .ok_or_else(|| laravel::abort(422))? as u64;
            let period = coupon.gift_period.clone().unwrap_or_else(|| "month_price".into());
            let (quota_bytes, duration_days, months) = match coupon.gift_custom_snapshot.as_deref() {
                Some(raw) => {
                    if let Ok(q) = serde_json::from_str::<CustomQuotePayload>(raw) {
                        (q.volume_gb * BYTES_PER_GB, q.duration_days, None)
                    } else {
                        let gift: FixedGift = serde_json::from_str(raw).map_err(|_| laravel::abort(422))?;
                        if gift.source_plan_id != pid {
                            return Err(laravel::abort(422));
                        }
                        pid = gift.resolve(&period).await?;
                        let m = period_months(&period);
                        (gift.quota_gib * BYTES_PER_GB, m.unwrap_or(1) * 30, m)
                    }
                }
                None => {
                    let plan = Plan::find_or_fail(pid).await?;
                    let m = period_months(&period).unwrap_or(plan.months);
                    (plan.quota_gib * BYTES_PER_GB, m * 30, Some(m))
                }
            };
            let existing = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
            let queued = existing.as_ref().is_some_and(wait_for_plan);
            if queued {
                check_reservations(user_id).await?;
                create!(ReservedPlan {
                    user_id,
                    order_id: None::<i64>,
                    plan_id: pid as i64,
                    period: &period,
                    quota_bytes,
                    duration_days,
                    custom_snapshot: coupon.gift_custom_snapshot.clone(),
                    status: 0_i32,
                    activated_at: None::<i64>,
                })
                .await?;
            } else {
                apply_plan_to_user(user_id, pid, &period, quota_bytes, duration_days, months, now).await?;
            }
            let used = coupon.used_count + 1;
            update!(coupon { used_count: used }).await?;
            create!(CouponUsage {
                coupon_id: coupon.id,
                user_id,
                order_id: None::<i64>,
            })
            .await?;
            return Ok(json!({
                "type": "gift_plan",
                "reserved": queued,
                "message": if queued { "بسته هدیه در صف رزرو ثبت شد." } else { "اشتراک هدیه با موفقیت فعال شد." }
            }));
        }

        // 2. Standard admin giftcards (types 1..5)
        let mut card = Giftcard::first_where(Giftcard::code.eq(clean))
            .await?
            .ok_or_else(|| laravel::abort_with(422, "کد هدیه معتبر نیست."))?;
        if card.started_at > now || card.ended_at < now {
            return Err(laravel::abort_with(422, "کد هدیه منقضی شده است."));
        }
        if card.used_count >= card.limit_use {
            return Err(laravel::abort_with(422, "ظرفیت استفاده از این کد هدیه پر شده است."));
        }
        if GiftcardUsage::query()
            .filter(GiftcardUsage::giftcard_id.eq(card.id) & GiftcardUsage::user_id.eq(user_id))
            .first()
            .await?
            .is_some()
        {
            return Err(laravel::abort_with(422, "شما قبلاً از این کد هدیه استفاده کرده‌اید."));
        }
        let message = match card.card_type {
            1 => {
                let reference = format!("giftcard:{}:{}", card.id, user_id);
                create!(Posting {
                    user_id,
                    amount: card.value,
                    reference: &reference,
                })
                .await?;
                "اعتبار هدیه به کیف پول شما اضافه شد."
            }
            2 => {
                let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id))
                    .await?
                    .ok_or_else(|| laravel::abort_with(422, "ابتدا باید اشتراک داشته باشید."))?;
                let next = sub.expires.max(now) + card.value * 86400;
                update!(sub { expires: next }).await?;
                "روزهای هدیه به اشتراک شما اضافه شد."
            }
            3 => {
                let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id))
                    .await?
                    .ok_or_else(|| laravel::abort_with(422, "ابتدا باید اشتراک داشته باشید."))?;
                let next = sub.quota_bytes.saturating_add(card.value * BYTES_PER_GB);
                update!(sub { quota_bytes: next }).await?;
                "حجم هدیه به اشتراک شما اضافه شد."
            }
            4 => {
                let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id))
                    .await?
                    .ok_or_else(|| laravel::abort_with(422, "ابتدا باید اشتراک داشته باشید."))?;
                update!(sub {
                    used_bytes: 0_i64,
                    uploaded: 0_i64,
                })
                .await?;
                "حجم مصرف‌شده اشتراک شما بازنشانی شد."
            }
            5 => {
                let pid = card
                    .plan_id
                    .ok_or_else(|| laravel::abort_with(422, "پلن کارت هدیه نامشخص است."))?
                    as u64;
                let plan = Plan::find_or_fail(pid).await?;
                let days = if card.value > 0 { card.value as i32 } else { 3650 };
                apply_plan_to_user(user_id, plan.id, "gift", plan.quota_gib * BYTES_PER_GB, days, None, now).await?;
                "پلن هدیه برای شما فعال شد."
            }
            _ => return Err(laravel::abort_with(422, "نوع کارت هدیه نامعتبر است.")),
        };
        let used = card.used_count + 1;
        update!(card { used_count: used }).await?;
        create!(GiftcardUsage {
            giftcard_id: card.id,
            user_id,
        })
        .await?;
        Ok(json!({ "type": card.card_type, "value": card.value, "message": message }))
    })
    .await
}

// ── Invites & Commissions ──────────────────────────────────────────────────

async fn award_commissions(buyer_id: u64, trade_no: &str, net_amount: i64) -> laravel::Result<()> {
    let buyer_prof = auth_api::ensure_profile(buyer_id).await?;
    let Some(mut inviter_id) = buyer_prof.invite_user_id else {
        return Ok(());
    };
    let multi_level = settings::get_bool("commission_distribution_enable", false).await?;
    let rates: Vec<i64> = if multi_level {
        vec![
            settings::get_i64("commission_distribution_l1", 10).await?,
            settings::get_i64("commission_distribution_l2", 5).await?,
            settings::get_i64("commission_distribution_l3", 2).await?,
        ]
    } else {
        vec![settings::get_i64("invite_commission", 10).await?]
    };
    for (idx, default_rate) in rates.into_iter().enumerate() {
        if inviter_id <= 0 || inviter_id as u64 == buyer_id {
            break;
        }
        let mut inviter_prof = auth_api::ensure_profile(inviter_id as u64).await?;
        let eff_rate = if idx == 0 {
            inviter_prof.commission_rate.map(i64::from).unwrap_or(default_rate)
        } else {
            default_rate
        };
        let reward = ((net_amount as f64) * (eff_rate.clamp(0, 100) as f64) / 100.0).round() as i64;
        if reward > 0 {
            let next_bal = inviter_prof.commission_balance.saturating_add(reward);
            update!(inviter_prof {
                commission_balance: next_bal,
            })
            .await?;
            create!(CommissionLog {
                invite_user_id: inviter_id as u64,
                user_id: buyer_id,
                trade_no,
                order_amount: net_amount,
                get_amount: reward,
                level: (idx + 1) as i32,
            })
            .await?;
        }
        match inviter_prof.invite_user_id {
            Some(next) if next > 0 && next != inviter_id => inviter_id = next,
            _ => break,
        }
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

pub async fn transfer_commission_to_wallet(user_id: u64, amount: i64) -> laravel::Result<()> {
    if amount <= 0 {
        return Err(laravel::abort_with(422, "مبلغ انتقال معتبر نیست."));
    }
    db::transaction(async |_| {
        let mut prof = auth_api::ensure_profile(user_id).await?;
        if prof.commission_balance < amount {
            return Err(laravel::abort_with(422, "موجودی کمیسیون کافی نیست."));
        }
        let next = prof.commission_balance - amount;
        update!(prof {
            commission_balance: next,
        })
        .await?;
        let reference = format!("commission_transfer:{user_id}:{}", Uuid::new_v4().simple());
        create!(Posting {
            user_id,
            amount,
            reference: &reference,
        })
        .await?;
        Ok(())
    })
    .await
}

// ── Loyalty Points ─────────────────────────────────────────────────────────

async fn adjust_loyalty_points(
    user_id: u64,
    delta: i64,
    reason: &str,
    reference: &str,
    order_id: Option<i64>,
) -> laravel::Result<i64> {
    let mut prof = auth_api::ensure_profile(user_id).await?;
    let next = prof.loyalty_points.saturating_add(delta);
    update!(prof { loyalty_points: next }).await?;
    create!(LoyaltyLog {
        user_id,
        points: delta,
        balance_after: next,
        reason,
        reference,
        order_id,
        meta_json: "{}",
    })
    .await?;
    Ok(next)
}

async fn award_loyalty_for_order(
    user_id: u64,
    order_id: u64,
    trade_no: &str,
    net_amount: i64,
    prior_sub: Option<&Subscription>,
) -> laravel::Result<()> {
    if !settings::get_bool("loyalty_enable", false).await? {
        return Ok(());
    }
    let already = LoyaltyLog::query()
        .filter(LoyaltyLog::order_id.eq(Some(order_id as i64)) & LoyaltyLog::reason.eq("order"))
        .first()
        .await?
        .is_some();
    if already {
        return Ok(());
    }
    let per_pt = settings::get_i64("loyalty_toman_per_point", 1000).await?.max(1);
    let pts = net_amount / per_pt;
    if pts > 0 {
        adjust_loyalty_points(user_id, pts, "order", trade_no, Some(order_id as i64)).await?;
    }
    let mut prof = auth_api::ensure_profile(user_id).await?;
    if order_id as i64 > prof.loyalty_streak_order {
        let now = laravel::now().timestamp().as_second();
        let continues = prior_sub.is_some_and(|s| s.expires + STREAK_GAP_SECONDS >= now);
        let streak = if continues { prof.loyalty_streak + 1 } else { 1 };
        let bonus = if streak % 6 == 0 {
            settings::get_i64("loyalty_streak6_points", 300).await?
        } else if streak % 3 == 0 {
            settings::get_i64("loyalty_streak3_points", 100).await?
        } else {
            0
        };
        update!(prof {
            loyalty_streak: streak,
            loyalty_streak_order: order_id as i64,
        })
        .await?;
        if bonus > 0 {
            adjust_loyalty_points(user_id, bonus, "streak", trade_no, Some(order_id as i64)).await?;
        }
    }
    Ok(())
}

pub async fn loyalty_info(user_id: u64) -> laravel::Result<Value> {
    let enabled = settings::get_bool("loyalty_enable", false).await?;
    let prof = auth_api::ensure_profile(user_id).await?;
    Ok(json!({
        "enabled": enabled,
        "points": prof.loyalty_points,
        "streak": prof.loyalty_streak,
        "toman_per_point": settings::get_i64("loyalty_toman_per_point", 1000).await?,
        "point_toman": settings::get_i64("loyalty_point_toman", 40).await?,
        "gb_points": settings::get_i64("loyalty_gb_points", 100).await?,
        "day_points": settings::get_i64("loyalty_day_points", 150).await?,
        "daily_limit": settings::get_i64("loyalty_daily_limit", 3).await?,
        "packs": {
            "gb": [1, 5, 10],
            "day": [1, 7, 30],
            "coupon": [250, 500, 1000],
        }
    }))
}

pub async fn loyalty_redeem(user_id: u64, kind: &str, pack: i64) -> laravel::Result<Value> {
    if !settings::get_bool("loyalty_enable", false).await? {
        return Err(laravel::abort_with(422, "باشگاه وفاداری غیرفعال است."));
    }
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        let prof = auth_api::ensure_profile(user_id).await?;
        let (cost, outcome) = match kind {
            "gb" => {
                if !matches!(pack, 1 | 5 | 10) {
                    return Err(laravel::abort_with(422, "بسته حجم معتبر نیست."));
                }
                let unit = settings::get_i64("loyalty_gb_points", 100).await?;
                let cost = unit * pack;
                if prof.loyalty_points < cost {
                    return Err(laravel::abort_with(422, "امتیاز کافی نیست."));
                }
                let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id))
                    .await?
                    .ok_or_else(|| laravel::abort_with(422, "اشتراک فعالی ندارید."))?;
                let next_q = sub.quota_bytes.saturating_add(pack * BYTES_PER_GB);
                update!(sub { quota_bytes: next_q }).await?;
                (cost, json!({ "kind": "gb", "pack": pack }))
            }
            "day" => {
                if !matches!(pack, 1 | 7 | 30) {
                    return Err(laravel::abort_with(422, "بسته روز معتبر نیست."));
                }
                let unit = settings::get_i64("loyalty_day_points", 150).await?;
                let cost = unit * pack;
                if prof.loyalty_points < cost {
                    return Err(laravel::abort_with(422, "امتیاز کافی نیست."));
                }
                let mut sub = Subscription::first_where(Subscription::user_id.eq(user_id))
                    .await?
                    .ok_or_else(|| laravel::abort_with(422, "اشتراک فعالی ندارید."))?;
                let next_exp = sub.expires.max(now) + pack * 86400;
                update!(sub { expires: next_exp }).await?;
                (cost, json!({ "kind": "day", "pack": pack }))
            }
            "coupon" => {
                if !matches!(pack, 250 | 500 | 1000) {
                    return Err(laravel::abort_with(422, "بسته کد تخفیف معتبر نیست."));
                }
                let pt_val = settings::get_i64("loyalty_point_toman", 40).await?;
                if pt_val <= 0 || prof.loyalty_points < pack {
                    return Err(laravel::abort_with(
                        422,
                        "امتیاز کافی نیست یا تبدیل به کوپن غیرفعال است.",
                    ));
                }
                let value = pack * pt_val;
                let code = format!("LOY-{}", Uuid::new_v4().simple().to_string()[..8].to_uppercase());
                create!(Coupon {
                    code: &code,
                    name: "کد تخفیف وفاداری",
                    coupon_type: 1_i32,
                    value,
                    show: true,
                    limit_use: Some(1_i32),
                    limit_use_with_user: Some(1_i32),
                    limit_plan_ids: "[]",
                    limit_period: "[]",
                    owner_user_id: Some(user_id as i64),
                    is_gift: false,
                    gift_plan_id: None::<i64>,
                    gift_period: None::<String>,
                    gift_custom_snapshot: None::<String>,
                    used_count: 0_i32,
                    started_at: now - 60,
                    ended_at: now + 30 * 86400,
                })
                .await?;
                (pack, json!({ "kind": "coupon", "code": code, "value": value }))
            }
            _ => return Err(laravel::abort_with(422, "نوع جایزه معتبر نیست.")),
        };
        let remaining =
            adjust_loyalty_points(user_id, -cost, &format!("redeem_{kind}"), &pack.to_string(), None).await?;
        Ok(json!({ "points": remaining, "spent": cost, "reward": outcome }))
    })
    .await
}

pub async fn loyalty_pay_order(user_id: u64, trade_no: &str, points: i64) -> laravel::Result<Value> {
    let pt_val = settings::get_i64("loyalty_point_toman", 40).await?;
    if pt_val <= 0 || points <= 0 {
        return Err(laravel::abort_with(422, "پرداخت با امتیاز فعال یا معتبر نیست."));
    }
    db::transaction(async |_| {
        let mut extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
            .await?
            .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
        let mut order = Order::find_or_fail(extra.order_id).await?;
        if order.user_id != user_id || order.status != "pending" {
            return Err(laravel::abort_with(422, "سفارش قابل تغییر نیست."));
        }
        if extra.loyalty_points > 0 {
            return Err(laravel::abort_with(422, "امتیاز قبلاً روی این سفارش اعمال شده است."));
        }
        let prof = auth_api::ensure_profile(user_id).await?;
        let max_pts = (order.amount / pt_val).min(prof.loyalty_points.max(0));
        let spend = points.min(max_pts);
        if spend <= 0 {
            return Err(laravel::abort_with(422, "امتیاز کافی برای اعمال وجود ندارد."));
        }
        let discount = spend * pt_val;
        let next_amount = (order.amount - discount).max(0);
        update!(order { amount: next_amount }).await?;
        update!(extra {
            loyalty_points: spend,
            loyalty_amount: discount,
        })
        .await?;
        let rem = adjust_loyalty_points(user_id, -spend, "order_pay", trade_no, Some(order.id as i64)).await?;
        Ok(json!({ "points": rem, "loyalty_points": spend, "loyalty_amount": discount, "total_amount": next_amount }))
    })
    .await
}

pub async fn loyalty_unpay_order(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    db::transaction(async |_| {
        let mut extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
            .await?
            .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
        let mut order = Order::find_or_fail(extra.order_id).await?;
        if order.user_id != user_id || order.status != "pending" {
            return Err(laravel::abort_with(422, "سفارش قابل تغییر نیست."));
        }
        let pts = extra.loyalty_points;
        let amt = extra.loyalty_amount;
        if pts <= 0 {
            return Ok(json!({ "total_amount": order.amount }));
        }
        let restored = order.amount + amt;
        update!(order { amount: restored }).await?;
        update!(extra {
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
        })
        .await?;
        let rem = adjust_loyalty_points(user_id, pts, "order_unpay", trade_no, Some(order.id as i64)).await?;
        Ok(json!({ "points": rem, "total_amount": restored }))
    })
    .await
}

pub async fn admin_adjust_loyalty(user_id: u64, delta: i64, reason: &str) -> laravel::Result<i64> {
    if delta == 0 {
        return Err(laravel::abort_with(422, "مقدار تغییر نمی‌تواند صفر باشد."));
    }
    adjust_loyalty_points(user_id, delta, "admin_adjust", reason.trim(), None).await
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

// ── Payment Gateways: Zibal (+ Iran PaymentProxy) & Card-to-Card ───────────

const PAYMENT_PROXY_DEFAULT_URL: &str = "https://127.0.0.1:19443/payment_proxy.php";
const PAYMENT_PROXY_DERIVE_LABEL: &str = "drmobjay-payment-proxy-v1";
const PAYMENT_PROXY_LEGACY_SECRET: &str = "DrMobj_Proxy_Secret_2026_XyZ";
pub const PAYMENT_PROXY_KEY_CACHE: &str = "payment_proxy_working_key";
pub const PAYMENT_PROXY_HEALTH_CACHE: &str = "payment_proxy_health";

async fn payment_proxy_credentials() -> laravel::Result<Vec<(String, &'static str)>> {
    let mut keys: Vec<(String, &'static str)> = Vec::new();
    let cached = laravel::cache::get::<String>(PAYMENT_PROXY_KEY_CACHE)
        .await
        .ok()
        .flatten();
    if let Some(mirror) = settings::get("mirror_secret")
        .await?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        let mac = auth_api::hmac_sha256(mirror.as_bytes(), PAYMENT_PROXY_DERIVE_LABEL.as_bytes());
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        keys.push((hex, "derived"));
    }
    if let Some(typed) = settings::get("payment_proxy_secret")
        .await?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        && !keys.iter().any(|(k, _)| k == &typed)
    {
        keys.push((typed, "typed"));
    }
    if !keys.iter().any(|(k, _)| k == PAYMENT_PROXY_LEGACY_SECRET) {
        keys.push((PAYMENT_PROXY_LEGACY_SECRET.to_owned(), "legacy"));
    }
    if let Some(working) = cached
        && let Some(pos) = keys.iter().position(|(k, _)| k == &working)
        && pos > 0
    {
        let item = keys.remove(pos);
        keys.insert(0, item);
    }
    Ok(keys)
}

async fn zibal_post(action: &str, direct_url: &str, payload: Value) -> laravel::Result<Value> {
    if settings::get_bool("payment_proxy_enable", false).await? {
        let proxy_url = settings::get("payment_proxy_url")
            .await?
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| PAYMENT_PROXY_DEFAULT_URL.to_owned());
        if !(proxy_url.starts_with("http://") || proxy_url.starts_with("https://")) {
            return Err(laravel::abort_with(502, "نشانی پروکسی درگاه پرداخت معتبر نیست."));
        }
        let creds = payment_proxy_credentials().await?;
        for (secret, _) in creds {
            let mut body = payload.as_object().cloned().unwrap_or_default();
            body.insert("_action".into(), json!(action));
            body.insert("_secret".into(), json!(secret));
            let resp = client::post(&proxy_url)
                .json(Value::Object(body))
                .accept_json()
                .await
                .map_err(|_| laravel::abort_with(502, "ارتباط با پروکسی درگاه پرداخت برقرار نشد."))?;
            if resp.status().as_u16() == 403 {
                continue;
            }
            let parsed: Value = resp.json().unwrap_or_else(|_| json!({}));
            if parsed.get("result").is_some() {
                let _ = laravel::cache::put(PAYMENT_PROXY_KEY_CACHE, &secret, 24.hours()).await;
                return Ok(parsed);
            }
            return Err(laravel::abort_with(502, "پاسخ پروکسی درگاه پرداخت نامعتبر است."));
        }
        return Err(laravel::abort_with(502, "کلید پروکسی درگاه پرداخت پذیرفته نشد."));
    }

    let resp = client::post(direct_url)
        .json(payload)
        .accept_json()
        .await
        .map_err(|_| laravel::abort_with(502, "ارتباط با درگاه زیبال برقرار نشد."))?;
    resp.json()
        .map_err(|_| laravel::abort_with(502, "پاسخ درگاه زیبال نامعتبر است."))
}

pub async fn initiate_zibal(order: &Order, extra: &OrderExtra, payment: &Payment) -> laravel::Result<String> {
    let cfg: Value = serde_json::from_str(&payment.config_json).unwrap_or_else(|_| json!({}));
    let merchant = cfg
        .get("zibal_merchant")
        .or_else(|| cfg.get("merchant"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| laravel::abort_with(422, "تنظیمات مرچنت زیبال ناقص است."))?;
    let base_cb = cfg
        .get("zibal_callback")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            let domain = payment
                .notify_domain
                .clone()
                .unwrap_or_else(|| laravel::config().app.url.clone());
            format!(
                "{}/api/v1/guest/payment/notify/ZibalPayment/{}",
                domain.trim_end_matches('/'),
                payment.uuid
            )
        });
    let endpoint = cfg
        .get("zibal_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("https://gateway.zibal.ir/v1/request");

    let amount_rial = order.amount * 10;
    let body = zibal_post(
        "request",
        endpoint,
        json!({
            "merchant": merchant,
            "amount": amount_rial,
            "callbackUrl": format!("{}/{}", base_cb.trim_end_matches('/'), extra.trade_no),
            "orderId": extra.trade_no,
            "description": format!("پرداخت سفارش {}", extra.trade_no),
        }),
    )
    .await?;
    if body.get("result").and_then(Value::as_i64) != Some(100) {
        return Err(laravel::abort_with(502, "درخواست پرداخت زیبال رد شد."));
    }
    let track_id = body
        .get("trackId")
        .map(|v| v.as_str().map(ToOwned::to_owned).unwrap_or_else(|| v.to_string()))
        .ok_or_else(|| laravel::abort_with(502, "شناسه پیگیری زیبال دریافت نشد."))?;

    if PaymentTrack::first_where(PaymentTrack::track_id.eq(&track_id))
        .await?
        .is_none()
    {
        create!(PaymentTrack {
            track_id: &track_id,
            order_id: order.id as i64,
            user_id: order.user_id as i64,
            trade_no: &extra.trade_no,
            amount: order.amount,
            method: "zibal",
            is_used: false,
            used_at: None::<i64>,
            status: "pending",
            inquiry_fails: 0_i32,
            last_checked_at: None::<i64>,
        })
        .await?;
    }
    let start_url = format!("https://gateway.zibal.ir/start/{track_id}");
    if settings::get_bool("payment_transit_enable", false).await?
        && let Some(transit) = settings::get("payment_transit_url")
            .await?
            .filter(|s| s.starts_with("https://"))
    {
        use base64::prelude::{BASE64_STANDARD, Engine as _};
        return Ok(format!(
            "{}?url={}",
            transit.trim_end_matches('/'),
            BASE64_STANDARD.encode(&start_url)
        ));
    }
    Ok(start_url)
}

pub async fn verify_zibal_callback(
    payment_uuid: &str,
    track_id: &str,
    order_id_param: Option<&str>,
) -> laravel::Result<bool> {
    let payment = Payment::first_where(Payment::uuid.eq(payment_uuid))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "درگاه پرداخت یافت نشد."))?;
    let cfg: Value = serde_json::from_str(&payment.config_json).unwrap_or_else(|_| json!({}));
    let merchant = cfg
        .get("zibal_merchant")
        .or_else(|| cfg.get("merchant"))
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "مرچنت زیبال تنظیم نشده است."))?;
    let verify_url = cfg
        .get("zibal_verify_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("https://gateway.zibal.ir/v1/verify");

    let track = PaymentTrack::first_where(PaymentTrack::track_id.eq(track_id)).await?;
    let trade_no = order_id_param
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| track.as_ref().map(|t| t.trade_no.clone()))
        .ok_or_else(|| laravel::abort_with(422, "شناسه سفارش مشخص نیست."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;

    let body = zibal_post(
        "verify",
        verify_url,
        json!({
            "merchant": merchant,
            "trackId": track_id.parse::<i64>().unwrap_or(0),
        }),
    )
    .await?;
    let result = body.get("result").and_then(Value::as_i64).unwrap_or(0);
    if !matches!(result, 100 | 201) {
        return Ok(false);
    }
    let verified_amount = body.get("amount").and_then(Value::as_i64).unwrap_or(0);
    if verified_amount != order.amount * 10 {
        return Ok(false);
    }

    let now = laravel::now().timestamp().as_second();
    if let Some(mut tr) = track {
        update!(tr {
            is_used: true,
            used_at: Some(now),
            status: "verified",
        })
        .await?;
    }

    // Late callback on cancelled order -> refund safely to wallet once
    if order.status == "cancelled" {
        let ref_id = format!("zibal_late_refund:{track_id}");
        if Posting::first_where(Posting::reference.eq(&ref_id)).await?.is_none() {
            create!(Posting {
                user_id: order.user_id,
                amount: order.amount,
                reference: &ref_id,
            })
            .await?;
        }
        return Ok(true);
    }

    open_order(order.id, Some(track_id), false).await?;
    Ok(true)
}

pub async fn card_payment_info(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != user_id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    let now = laravel::now().timestamp().as_second();
    let card_number = settings::get_or("card_number", "6037-9975-0000-0000").await?;
    let card_holder = settings::get_or("card_holder", "پشتیبانی ایربورد").await?;
    let expire_min = settings::get_i64("card_expire_minutes", 30).await?.max(5);

    let cp = if let Some(existing) = CardPayment::first_where(CardPayment::trade_no.eq(trade_no)).await? {
        existing
    } else {
        create!(CardPayment {
            order_id: order.id as i64,
            user_id,
            trade_no,
            expected_amount: order.amount,
            paid_amount: None::<i64>,
            card_number: &card_number,
            card_holder: &card_holder,
            tracking_number: None::<String>,
            tracking_fingerprint: None::<String>,
            amount_fingerprint: None::<String>,
            receipt_path: None::<String>,
            receipt_file_id: None::<String>,
            status: "pending",
            duplicate_warning: false,
            reject_reason: None::<String>,
            claimed_at: None::<i64>,
            verified_at: None::<i64>,
            verified_by: None::<i64>,
            expires_at: now + expire_min * 60,
            telegram_message_id: None::<i64>,
            telegram_chat_id: None::<String>,
        })
        .await?
    };
    Ok(json!({
        "id": cp.id,
        "trade_no": cp.trade_no,
        "expected_amount": cp.expected_amount,
        "card_number": cp.card_number,
        "card_holder": cp.card_holder,
        "status": cp.status,
        "expires_at": cp.expires_at,
        "tracking_number": cp.tracking_number,
        "has_receipt": cp.receipt_path.is_some(),
        "duplicate_warning": cp.duplicate_warning,
    }))
}

pub async fn card_payment_claim(
    user_id: u64,
    trade_no: &str,
    tracking_number: Option<&str>,
    receipt_path: Option<&str>,
) -> laravel::Result<CardPayment> {
    card_payment_claim_with_receipt(user_id, trade_no, tracking_number, receipt_path, None).await
}

pub async fn card_payment_claim_with_receipt(
    user_id: u64,
    trade_no: &str,
    tracking_number: Option<&str>,
    receipt_path: Option<&str>,
    receipt_file_id: Option<&str>,
) -> laravel::Result<CardPayment> {
    let now = laravel::now().timestamp().as_second();
    let mut cp = CardPayment::query()
        .filter(CardPayment::trade_no.eq(trade_no) & CardPayment::user_id.eq(user_id))
        .first_or_fail()
        .await?;
    if cp.status != "pending" {
        return Err(laravel::abort_with(422, "این پرداخت دیگر در وضعیت انتظار نیست."));
    }
    if cp.expires_at < now {
        update!(cp { status: "expired" }).await?;
        return Err(laravel::abort_with(422, "مهلت پرداخت کارت به کارت تمام شده است."));
    }
    let clean_track = tracking_number.map(str::trim).filter(|s| !s.is_empty());
    let clean_file_id = receipt_file_id.map(str::trim).filter(|s| !s.is_empty());
    let has_receipt =
        receipt_path.is_some() || cp.receipt_path.is_some() || clean_file_id.is_some() || cp.receipt_file_id.is_some();
    if clean_track.is_none() && !has_receipt {
        return Err(laravel::abort_with(422, "شماره پیگیری یا تصویر رسید الزامی است."));
    }
    let track_fp = clean_track.filter(|t| *t != "receipt_photo").map(access::hash);
    if let Some(ref fp) = track_fp
        && CardPayment::query()
            .filter(CardPayment::tracking_fingerprint.eq(Some(fp.clone())) & CardPayment::id.ne(cp.id))
            .first()
            .await?
            .is_some()
    {
        return Err(laravel::abort_with(422, "این شماره پیگیری قبلاً ثبت شده است."));
    }
    let amt_fp = access::hash(&format!("{}:{}", cp.expected_amount, now / 600));
    let dup_warn = CardPayment::query()
        .filter(CardPayment::amount_fingerprint.eq(Some(amt_fp.clone())) & CardPayment::id.ne(cp.id))
        .first()
        .await?
        .is_some();
    let final_receipt = receipt_path.map(ToOwned::to_owned).or(cp.receipt_path.clone());
    let final_file_id = clean_file_id.map(ToOwned::to_owned).or(cp.receipt_file_id.clone());
    update!(cp {
        tracking_number: clean_track.map(ToOwned::to_owned),
        tracking_fingerprint: track_fp,
        amount_fingerprint: Some(amt_fp),
        receipt_path: final_receipt,
        receipt_file_id: final_file_id,
        duplicate_warning: dup_warn,
        status: "claimed",
        claimed_at: Some(now),
    })
    .await?;
    let _ = crate::services::platform::notify_admins_card_claim(&cp).await;
    Ok(cp)
}

pub async fn card_verify_full(admin_id: u64, card_payment_id: u64) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let mut cp = CardPayment::find_or_fail(card_payment_id).await?;
    if cp.status != "claimed" && cp.status != "pending" {
        return Err(laravel::abort_with(422, "این درخواست قبلاً تعیین تکلیف شده است."));
    }
    let order_id = cp.order_id as u64;
    let expected = cp.expected_amount;
    open_order(order_id, Some(&format!("card:{}", cp.id)), false).await?;
    update!(cp {
        paid_amount: Some(expected),
        status: "verified",
        verified_at: Some(now),
        verified_by: Some(admin_id as i64),
    })
    .await?;
    let _ = crate::services::platform::notify_user_card_decision(&cp, "verified", None).await;
    Ok(())
}

pub async fn card_verify_different(admin_id: u64, card_payment_id: u64, actual_amount: i64) -> laravel::Result<()> {
    if actual_amount <= 0 {
        return Err(laravel::abort_with(422, "مبلغ واقعی باید مثبت باشد."));
    }
    let now = laravel::now().timestamp().as_second();
    let order_id = db::transaction(async |_| {
        let mut cp = CardPayment::find_or_fail(card_payment_id).await?;
        if cp.status != "claimed" && cp.status != "pending" {
            return Err(laravel::abort_with(422, "این درخواست قبلاً تعیین تکلیف شده است."));
        }
        let diff = actual_amount - cp.expected_amount;
        if diff != 0 {
            let ref_id = format!("card_diff:{}", cp.id);
            create!(Posting {
                user_id: cp.user_id,
                amount: diff,
                reference: &ref_id,
            })
            .await?;
        }
        let oid = cp.order_id as u64;
        if actual_amount < cp.expected_amount {
            let ref_id = format!("card_partial_credit:{}", cp.id);
            create!(Posting {
                user_id: cp.user_id,
                amount: cp.expected_amount, // net with `diff` = actual_amount
                reference: &ref_id,
            })
            .await?;
        }
        update!(cp {
            paid_amount: Some(actual_amount),
            status: "verified",
            verified_at: Some(now),
            verified_by: Some(admin_id as i64),
        })
        .await?;
        Ok((oid, cp.user_id, actual_amount >= cp.expected_amount))
    })
    .await?;

    if order_id.2 {
        open_order(order_id.0, Some(&format!("card_diff:{card_payment_id}")), false).await?;
    } else {
        let _ = cancel_order_by_id(order_id.1, order_id.0, true).await;
    }
    if let Some(cp) = CardPayment::find(card_payment_id).await? {
        let kind = if order_id.2 { "excess" } else { "partial" };
        let actual_s = actual_amount.to_string();
        let _ = crate::services::platform::notify_user_card_decision(&cp, kind, Some(&actual_s)).await;
    }
    tracing::info!(
        target: "irboard::payment",
        admin_id,
        card_payment_id,
        actual_amount,
        "card payment verified with different amount"
    );
    Ok(())
}

pub async fn card_reject(admin_id: u64, card_payment_id: u64, reason: &str) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let mut cp = CardPayment::find_or_fail(card_payment_id).await?;
    if cp.status != "claimed" && cp.status != "pending" {
        return Err(laravel::abort_with(422, "این درخواست قبلاً تعیین تکلیف شده است."));
    }
    let clean_reason = reason.trim();
    update!(cp {
        status: "rejected",
        reject_reason: Some(clean_reason.to_owned()),
        verified_at: Some(now),
        verified_by: Some(admin_id as i64),
    })
    .await?;
    let _ = crate::services::platform::notify_user_card_decision(&cp, "rejected", Some(clean_reason)).await;
    tracing::info!(
        target: "irboard::payment",
        admin_id,
        card_payment_id,
        "card payment rejected"
    );
    Ok(())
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

pub async fn expire_pending_orders_and_cards() -> laravel::Result<(usize, usize)> {
    let now = laravel::now().timestamp().as_second();
    let mut expired_cards = 0;
    for mut cp in CardPayment::query()
        .filter(CardPayment::status.eq("pending") & CardPayment::expires_at.lt(now))
        .get()
        .await?
    {
        update!(cp { status: "expired" }).await?;
        expired_cards += 1;
    }
    let mut expired_orders = 0;
    let cutoff = now - 7200;
    for order in Order::query().filter(Order::status.eq("pending")).get().await? {
        if order.created_at.as_second() < cutoff && cancel_order_by_id(order.user_id, order.id, true).await.is_ok() {
            expired_orders += 1;
        }
    }
    Ok((expired_orders, expired_cards))
}

pub async fn run_auto_renewals() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let profiles = UserProfile::query()
        .filter(UserProfile::auto_renewal.eq(true) & UserProfile::banned.eq(false))
        .get()
        .await?;
    let mut renewed = 0;
    for prof in profiles {
        let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? else {
            continue;
        };
        let low_quota = sub.quota_bytes - sub.used_bytes < 200 * 1_048_576;
        let near_or_recent_expiry = sub.expires <= now + 3600 && sub.expires >= now - 7 * 86400;
        if !low_quota && !near_or_recent_expiry {
            continue;
        }
        let Some(plan) = Plan::find(sub.plan_id).await? else {
            continue;
        };
        if !plan.enabled {
            continue;
        }
        let bal = billing::balance(prof.user_id).await?;
        if bal < plan.price {
            if let Ok(Some(u)) = User::find(prof.user_id).await {
                let _ = auth_api::send_plain_mail(
                    &u.email,
                    "تمدید خودکار انجام نشد",
                    "موجودی کیف پول برای تمدید خودکار اشتراک کافی نبود.",
                    "auto_renewal_failed",
                )
                .await;
            }
            continue;
        }
        if let Ok((order, _)) =
            create_api_order(prof.user_id, plan.id, "month_price", None, None, false, "auto_renewal").await
            && open_order(order.id, Some("auto_renewal"), true).await.is_ok()
        {
            renewed += 1;
            let day_key = utc_ymd(now);
            let cnt_key = format!("renewal_daily:{day_key}:count");
            let rev_key = format!("renewal_daily:{day_key}:revenue");
            let prev_cnt = laravel::cache::get::<i64>(&cnt_key).await.ok().flatten().unwrap_or(0);
            let prev_rev = laravel::cache::get::<i64>(&rev_key).await.ok().flatten().unwrap_or(0);
            let _ = laravel::cache::put(&cnt_key, &(prev_cnt + 1), 72.hours()).await;
            let _ = laravel::cache::put(&rev_key, &(prev_rev + order.amount), 72.hours()).await;
            if let Ok(Some(u)) = User::find(prof.user_id).await {
                let _ = auth_api::send_plain_mail(
                    &u.email,
                    "تمدید خودکار موفق",
                    "اشتراک شما به‌صورت خودکار از کیف پول تمدید شد.",
                    "auto_renewal_success",
                )
                .await;
            }
        }
    }
    Ok(renewed)
}

pub async fn payment_proxy_check() -> laravel::Result<Value> {
    if !settings::get_bool("payment_proxy_enable", false).await? {
        let report = json!({ "ok": false, "state": "off", "routes": [] });
        let _ = laravel::cache::put(PAYMENT_PROXY_HEALTH_CACHE, &report.to_string(), 24.hours()).await;
        return Ok(report);
    }
    let proxy_url = settings::get("payment_proxy_url")
        .await?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| PAYMENT_PROXY_DEFAULT_URL.to_owned());
    let creds = payment_proxy_credentials().await?;
    let mut status = "unreachable";
    let mut detail = String::new();
    for (secret, kind) in creds {
        match client::post(&proxy_url)
            .json(json!({ "_action": "ping", "_secret": secret }))
            .accept_json()
            .await
        {
            Ok(resp) => {
                let code = resp.status().as_u16();
                let body: Value = resp.json().unwrap_or_else(|_| json!({}));
                if code == 403 {
                    status = "secret_rejected";
                    detail = kind.to_owned();
                    continue;
                }
                if code == 400
                    && body
                        .get("error")
                        .and_then(Value::as_str)
                        .is_some_and(|e| e.eq_ignore_ascii_case("Invalid action"))
                {
                    let _ = laravel::cache::put(PAYMENT_PROXY_KEY_CACHE, &secret, 24.hours()).await;
                    status = "ok_old_proxy";
                    detail = kind.to_owned();
                } else if (200..300).contains(&code) && body.get("ok").and_then(Value::as_bool) == Some(true) {
                    let _ = laravel::cache::put(PAYMENT_PROXY_KEY_CACHE, &secret, 24.hours()).await;
                    status = if body.get("gateway").and_then(Value::as_bool) == Some(true) {
                        "ok"
                    } else {
                        "gateway_unreachable"
                    };
                    detail = kind.to_owned();
                } else {
                    status = "bad_answer";
                    detail = format!("HTTP {code}");
                }
                break;
            }
            Err(e) => {
                status = "unreachable";
                detail = e.to_string();
                break;
            }
        }
    }
    let state = if matches!(status, "ok" | "ok_old_proxy") {
        "ok"
    } else {
        "down"
    };
    let report = json!({
        "ok": state == "ok",
        "state": state,
        "url": proxy_url,
        "routes": [{ "label": "proxy", "status": status, "detail": detail }],
    });
    let prev = laravel::cache::get::<String>(PAYMENT_PROXY_HEALTH_CACHE)
        .await
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("state").and_then(Value::as_str).map(ToOwned::to_owned));
    let _ = laravel::cache::put(PAYMENT_PROXY_HEALTH_CACHE, &report.to_string(), 24.hours()).await;
    if prev.as_deref() != Some(state) {
        let msg = payment_proxy_describe(&report);
        let _ = crate::services::platform::notify_admins_telegram(&msg).await;
    }
    Ok(report)
}

pub fn payment_proxy_describe(report: &Value) -> String {
    match report.get("state").and_then(Value::as_str).unwrap_or("down") {
        "off" => "⚠️ پروکسی درگاه پرداخت خاموش است؛ درخواست‌های زیبال مستقیم ارسال می‌شوند.".into(),
        "ok" => "✅ پروکسی درگاه پرداخت سالم است و به زیبال دسترسی دارد.".into(),
        _ => "❌ پروکسی درگاه پرداخت قطع یا دچار خطاست؛ تا رفع مشکل پرداخت زیبال متوقف می‌ماند.".into(),
    }
}

pub async fn check_pending_payments() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let tracks = PaymentTrack::query()
        .filter(PaymentTrack::status.eq("pending") & PaymentTrack::is_used.eq(false))
        .order_by(PaymentTrack::id.asc())
        .limit(100)
        .get()
        .await?;
    let payments = Payment::query().filter(Payment::enable.eq(true)).get().await?;
    let zibal = payments
        .into_iter()
        .find(|p| p.payment.eq_ignore_ascii_case("zibal") || p.payment.eq_ignore_ascii_case("zibalpayment"));
    let Some(payment) = zibal else {
        return Ok(json!({ "checked": 0, "settled": 0, "expired": 0 }));
    };
    let cfg: Value = serde_json::from_str(&payment.config_json).unwrap_or_else(|_| json!({}));
    let merchant = cfg
        .get("zibal_merchant")
        .or_else(|| cfg.get("merchant"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let inquiry_url = cfg
        .get("zibal_inquiry_endpoint")
        .and_then(Value::as_str)
        .unwrap_or("https://gateway.zibal.ir/v1/inquiry");
    if merchant.trim().is_empty() {
        return Ok(json!({ "checked": 0, "settled": 0, "expired": 0 }));
    }

    let mut checked = 0usize;
    let mut settled = 0usize;
    let mut expired = 0usize;
    for mut tr in tracks {
        if tr.inquiry_fails >= 10 || now - tr.created_at.as_second() > 7 * 86400 {
            update!(tr {
                status: "expired",
                last_checked_at: Some(now)
            })
            .await?;
            expired += 1;
            continue;
        }
        checked += 1;
        let res = zibal_post(
            "inquiry",
            inquiry_url,
            json!({
                "merchant": merchant,
                "trackId": tr.track_id.parse::<i64>().unwrap_or(0),
            }),
        )
        .await;
        match res {
            Ok(body) => {
                let status_code = body.get("status").and_then(Value::as_i64).unwrap_or(0);
                // Zibal status 1 = paid & verified, 2 = paid awaiting verify
                if matches!(status_code, 1 | 2) {
                    if verify_zibal_callback(&payment.uuid, &tr.track_id, Some(&tr.trade_no))
                        .await
                        .unwrap_or(false)
                    {
                        settled += 1;
                    }
                } else {
                    let fails = tr.inquiry_fails + 1;
                    update!(tr {
                        inquiry_fails: fails,
                        last_checked_at: Some(now),
                    })
                    .await?;
                }
            }
            Err(_) => {
                let fails = tr.inquiry_fails + 1;
                update!(tr {
                    inquiry_fails: fails,
                    last_checked_at: Some(now),
                })
                .await?;
            }
        }
    }
    Ok(json!({ "checked": checked, "settled": settled, "expired": expired }))
}

pub async fn local_payment_health() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let cached_proxy = laravel::cache::get::<String>(PAYMENT_PROXY_HEALTH_CACHE)
        .await
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({ "state": "unknown" }));
    let gateways = Payment::query().filter(Payment::enable.eq(true)).get().await?;
    let pending_rows = PaymentTrack::query()
        .filter(PaymentTrack::status.eq("pending"))
        .get()
        .await?;
    let pending_tracks = pending_rows.len();
    let stale_tracks = pending_rows
        .iter()
        .filter(|t| now - t.created_at.as_second() > 1800)
        .count();
    let pending_cards = CardPayment::query()
        .filter(CardPayment::status.eq("claimed"))
        .get()
        .await?
        .len();
    let proxy_state = cached_proxy.get("state").and_then(Value::as_str).unwrap_or("unknown");
    let healthy = proxy_state != "down" && stale_tracks == 0;
    Ok(json!({
        "enabled_gateways": gateways.len(),
        "proxy": cached_proxy,
        "pending_tracks": pending_tracks,
        "stale_tracks": stale_tracks,
        "pending_cards": pending_cards,
        "pending_card_claims": pending_cards,
        "healthy": healthy,
    }))
}

pub async fn payment_health_check() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let proxy = payment_proxy_check().await?;
    let gateways = Payment::query().filter(Payment::enable.eq(true)).get().await?;
    let pending_rows = PaymentTrack::query()
        .filter(PaymentTrack::status.eq("pending"))
        .get()
        .await?;
    let pending_tracks = pending_rows.len();
    let stale_tracks = pending_rows
        .iter()
        .filter(|t| now - t.created_at.as_second() > 1800)
        .count();
    let pending_cards = CardPayment::query()
        .filter(CardPayment::status.eq("claimed"))
        .get()
        .await?
        .len();
    let proxy_state = proxy.get("state").and_then(Value::as_str).unwrap_or("off");
    let healthy = proxy_state != "down" && stale_tracks == 0;
    Ok(json!({
        "enabled_gateways": gateways.len(),
        "proxy": proxy,
        "pending_tracks": pending_tracks,
        "stale_tracks": stale_tracks,
        "pending_cards": pending_cards,
        "pending_card_claims": pending_cards,
        "healthy": healthy,
    }))
}

// PHP's ResetTraffic uses Gregorian dates in config/app.php's timezone.
// This is independent of the Jalali month lengths used to price subscriptions.
const RESET_ZONE: &str = "Asia/Shanghai";

fn reset_date(seconds: i64) -> Option<laravel::time::civil::Date> {
    Some(Timestamp::from_second(seconds).ok()?.in_tz(RESET_ZONE).ok()?.date())
}

pub fn reset_days(now: i64, expires: i64, method: i32) -> Option<i64> {
    if expires <= now {
        return None;
    }
    let today = reset_date(now)?;
    let expiry = reset_date(expires)?;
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
                .in_tz(RESET_ZONE)
                .ok()?;
            Some((target.timestamp().as_second() + i64::from(day - 1) * 86400 - now) / 86400)
        }
        _ => None,
    }
}

fn should_reset(now: i64, expires: i64, method: i32) -> bool {
    let (Some(day), Some(expiry)) = (reset_date(now), reset_date(expires)) else {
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
    let day_key = reset_date(now).ok_or_else(|| laravel::abort(500))?;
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

fn utc_ymd(epoch_secs: i64) -> String {
    // Howard Hinnant's civil-from-days algorithm (UTC, zero external deps).
    let z = epoch_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

/// Settle pending affiliate commissions for paid orders whose `commission_status` is still 0/1.
pub async fn check_commissions() -> laravel::Result<Value> {
    let extras = OrderExtra::query()
        .filter(OrderExtra::commission_status.eq(0_i32) | OrderExtra::commission_status.eq(1_i32))
        .get()
        .await?;
    let mut checked = 0usize;
    let mut settled = 0usize;
    let mut total_reward = 0i64;
    for mut extra in extras {
        let Some(order) = Order::find(extra.order_id).await? else {
            continue;
        };
        if order.status != "paid" {
            continue;
        }
        checked += 1;
        // Skip orders already recorded in CommissionLog to stay idempotent.
        if CommissionLog::first_where(CommissionLog::trade_no.eq(&extra.trade_no))
            .await?
            .is_some()
        {
            update!(extra {
                commission_status: 2_i32
            })
            .await?;
            continue;
        }
        let buyer_prof = auth_api::ensure_profile(order.user_id).await?;
        let Some(inviter_id) = extra.invite_user_id.or(buyer_prof.invite_user_id) else {
            update!(extra {
                commission_status: 3_i32
            })
            .await?;
            continue;
        };
        if inviter_id <= 0 || inviter_id as u64 == order.user_id {
            update!(extra {
                commission_status: 3_i32
            })
            .await?;
            continue;
        }
        let net_amount = if extra.commission_balance > 0 {
            extra.commission_balance
        } else {
            order.amount
        };
        if net_amount <= 0 {
            update!(extra {
                commission_status: 3_i32
            })
            .await?;
            continue;
        }
        let default_rate = settings::get_i64("invite_commission", 10).await?;
        let mut inviter_prof = auth_api::ensure_profile(inviter_id as u64).await?;
        let eff_rate = inviter_prof.commission_rate.map(i64::from).unwrap_or(default_rate);
        let reward = ((net_amount as f64) * (eff_rate.clamp(0, 100) as f64) / 100.0).round() as i64;
        if reward > 0 {
            let next_bal = inviter_prof.commission_balance.saturating_add(reward);
            update!(inviter_prof {
                commission_balance: next_bal,
            })
            .await?;
            create!(CommissionLog {
                invite_user_id: inviter_id as u64,
                user_id: order.user_id,
                trade_no: &extra.trade_no,
                order_amount: net_amount,
                get_amount: reward,
                level: 1_i32,
            })
            .await?;
            total_reward = total_reward.saturating_add(reward);
        }
        update!(extra {
            commission_status: 2_i32
        })
        .await?;
        settled += 1;
    }
    Ok(json!({
        "checked": checked,
        "settled": settled,
        "total_reward": total_reward,
    }))
}

/// Backfill missing loyalty points for paid orders. Runs as a dry-run unless `apply` is true.
pub async fn loyalty_backfill(apply: bool, only_user: Option<u64>) -> laravel::Result<Value> {
    let rate = settings::get_i64("loyalty_earn_rate", 1000).await?.max(1);
    let orders = Order::query().filter(Order::status.eq("paid")).get().await?;
    let mut scanned = 0usize;
    let mut would_award = 0usize;
    let mut awarded = 0usize;
    let mut total_points = 0i64;
    for order in orders {
        if let Some(uid) = only_user
            && order.user_id != uid
        {
            continue;
        }
        scanned += 1;
        let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? else {
            continue;
        };
        if order.amount <= 0 {
            continue;
        }
        let existing = LoyaltyLog::query()
            .filter(
                LoyaltyLog::user_id.eq(order.user_id)
                    & LoyaltyLog::reason.eq("order")
                    & LoyaltyLog::reference.eq(&extra.trade_no),
            )
            .first()
            .await?;
        if existing.is_some() {
            continue;
        }
        let pts = order.amount / rate;
        if pts <= 0 {
            continue;
        }
        would_award += 1;
        total_points = total_points.saturating_add(pts);
        if apply {
            adjust_loyalty_points(order.user_id, pts, "order", &extra.trade_no, Some(order.id as i64)).await?;
            awarded += 1;
        }
    }
    Ok(json!({
        "apply": apply,
        "user": only_user,
        "scanned": scanned,
        "eligible_orders": would_award,
        "awarded_orders": awarded,
        "total_points": total_points,
    }))
}

/// Audit recent paid orders and card-to-card payment claims for common anomalies.
pub async fn audit_payments(hours: i64) -> laravel::Result<Value> {
    let window = hours.clamp(1, 24 * 90);
    let now = laravel::now().timestamp().as_second();
    let since = now - window * 3600;
    let orders = Order::query().filter(Order::status.eq("paid")).get().await?;
    let mut paid_checked = 0usize;
    let mut anomalies = Vec::new();
    for o in orders {
        let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(o.id)).await? else {
            anomalies.push(json!({ "kind": "missing_order_extra", "order_id": o.id }));
            continue;
        };
        let ts = extra.paid_at.unwrap_or_else(|| o.updated_at.as_second());
        if ts < since {
            continue;
        }
        paid_checked += 1;
        if o.amount < 0 {
            anomalies.push(json!({ "kind": "negative_amount", "order_id": o.id, "trade_no": extra.trade_no }));
        }
        if o.amount > 0 && extra.balance_amount == 0 && extra.payment_id.is_none() && extra.callback_no.is_none() {
            anomalies.push(json!({
                "kind": "paid_without_settlement_ref",
                "order_id": o.id,
                "trade_no": extra.trade_no,
                "amount": o.amount,
            }));
        }
    }
    let cards = CardPayment::query().get().await?;
    let mut stale_cards = 0usize;
    for cp in cards {
        if cp.status == "pending" && cp.expires_at > 0 && cp.expires_at < now {
            stale_cards += 1;
            anomalies.push(json!({
                "kind": "expired_pending_card_payment",
                "card_payment_id": cp.id,
                "trade_no": cp.trade_no,
            }));
        }
    }
    Ok(json!({
        "hours": window,
        "paid_checked": paid_checked,
        "stale_card_payments": stale_cards,
        "anomaly_count": anomalies.len(),
        "anomalies": anomalies,
    }))
}

/// Build and send the daily auto-renewal report from cache counters.
pub async fn renewal_daily_report() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let day_key = utc_ymd(now - 86_400);
    let cnt_key = format!("renewal_daily:{day_key}:count");
    let rev_key = format!("renewal_daily:{day_key}:revenue");
    let count = laravel::cache::get::<i64>(&cnt_key).await.ok().flatten().unwrap_or(0);
    let revenue = laravel::cache::get::<i64>(&rev_key).await.ok().flatten().unwrap_or(0);
    let currency = settings::get_or("currency_symbol", "تومان").await?;
    let report = json!({
        "day": day_key,
        "count": count,
        "revenue": revenue,
        "currency": currency,
    });
    if count > 0 {
        let msg = format!(
            "گزارش روزانه تمدید خودکار ({day_key})\nتعداد تمدید موفق: {count}\nمجموع درآمد: {revenue} {currency}"
        );
        let _ = crate::services::platform::notify_admins_telegram(&msg).await;
    }
    Ok(report)
}
