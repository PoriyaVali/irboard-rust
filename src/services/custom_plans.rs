//! Tailored packages: as much traffic for as many days as the customer wants, at a price worked
//! out here. PHP Irboard's `CustomPlanService`.
//!
//! A quote is a sealed note of what was offered to whom. An order is placed from the note alone,
//! and only while everything the price was made of still holds: nobody pays another price than the
//! one they agreed to.

use crate::models::{Coupon, Order, OrderExtra, Plan, PlanExtra, Subscription};
use crate::services::{
    auth_api, billing, commerce,
    custom_plan_pricing::{self as pricing, Access, DAYS, Model, Pricing, VOLUMES},
    delivery::{self, PACKAGE_NAME, PACKAGE_PERIOD, Package},
    exchange,
    refusal::refuse,
};
use laravel::{crypt, db, model::create};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KIND: &str = "custom-quote-v1";
/// How long a quote is good.
const QUOTE_SECONDS: i64 = 900;
/// The highest price the apps and PHP Irboard can keep.
const MAX_PRICE: i64 = i32::MAX as i64;

fn unavailable() -> laravel::Error {
    refuse(503, "custom_unavailable", "خرید تعرفه دست‌دوز در حال حاضر ممکن نیست.")
}

fn price_changed() -> laravel::Error {
    refuse(
        409,
        "custom_price_changed",
        "تعرفه‌ها تغییر کرده‌اند؛ لطفاً قیمت را دوباره بگیرید.",
    )
}

fn invalid_quote() -> laravel::Error {
    refuse(422, "custom_invalid_quote", "پیش‌فاکتور تعرفه دست‌دوز معتبر نیست.")
}

fn quote_changed(why: &str) -> laravel::Error {
    refuse(
        409,
        "custom_quote_changed",
        format!("{why}؛ لطفاً پیش‌فاکتور تازه بگیرید."),
    )
}

/// What was bought, in the form its order keeps it in.
#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    volume_gb: i64,
    duration_days: i64,
    price_usd: f64,
    tariff_amount: i64,
    exchange_rate: i64,
    source_plan_id: u64,
    access: Access,
    pricing_revision: String,
    model: Model,
}

/// The coupon a price was worked out with.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Reduction {
    id: u64,
    r#type: i32,
    value: i64,
}

/// What a package costs this customer.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Money {
    coupon: Option<Reduction>,
    vip_discount: i32,
    discount_amount: i64,
    total_amount: i64,
    /// What the wallet can pay of it.
    balance_amount: i64,
}

impl Money {
    async fn work_out(
        user_id: u64,
        template_plan_id: u64,
        tariff: i64,
        code: &str,
        is_gift: bool,
    ) -> laravel::Result<(Self, Option<Coupon>)> {
        let profile = auth_api::ensure_profile(user_id).await?;
        let mut coupon = None;
        let mut discount = 0;
        if is_gift {
            // What can be passed on costs its full price: a personal discount is not for others.
            if !code.is_empty() {
                return Err(laravel::abort_with(422, "کد تخفیف برای خرید هدیه مجاز نیست."));
            }
        } else {
            if !code.is_empty() {
                let found =
                    commerce::validate_coupon(code, user_id, Some(template_plan_id), Some(PACKAGE_PERIOD)).await?;
                // A gift is for the plan it was bought as, not for as much traffic as one likes.
                if found.is_gift {
                    return Err(laravel::abort_with(
                        422,
                        "با کد هدیه نمی‌توان تعرفه دست‌دوز خرید؛ کد را در بخش کد هدیه وارد کنید.",
                    ));
                }
                if !matches!(found.coupon_type, 1 | 2) || found.value < 0 {
                    return Err(laravel::abort_with(422, "کد تخفیف معتبر نیست."));
                }
                discount = commerce::coupon_value(&found, tariff).round() as i64;
                coupon = Some(found);
            }
            let own = f64::from(profile.discount.clamp(0, 100));
            discount += (tariff as f64 * own / 100.0).round() as i64;
        }
        let discount_amount = discount.min(tariff);
        let total_amount = tariff - discount_amount;
        // What staff have in their wallet is the money they sell with.
        let balance_amount = if profile.is_staff {
            0
        } else {
            billing::balance(user_id).await?.clamp(0, total_amount)
        };
        let money = Self {
            coupon: coupon.as_ref().map(|coupon| Reduction {
                id: coupon.id,
                r#type: coupon.coupon_type,
                value: coupon.value,
            }),
            vip_discount: profile.discount,
            discount_amount,
            total_amount,
            balance_amount,
        };
        Ok((money, coupon))
    }
}

#[derive(Serialize, Deserialize)]
struct Quote {
    kind: String,
    user_id: u64,
    /// The number of the order that will come of it: placing it twice finds the first one.
    trade_no: String,
    expires_at: i64,
    template_plan_id: u64,
    coupon_code: String,
    is_gift: bool,
    snapshot: Snapshot,
    money: Money,
}

/// The plan behind all packages with this access. It is hidden and says nothing about traffic,
/// time or price: those are the order's.
async fn template_plan(access: &Access) -> laravel::Result<Plan> {
    // The same key as PHP Irboard's, so that imported packages keep their plan.
    let terms = json!([access.group_id, access.device_limit, access.speed_limit]).to_string();
    let key: String = Sha256::digest(terms).iter().map(|byte| format!("{byte:02x}")).collect();
    if let Some(extra) = PlanExtra::first_where(PlanExtra::custom_key.eq(&key)).await? {
        return Plan::find_or_fail(extra.plan_id).await;
    }
    let plan = create!(Plan {
        name: PACKAGE_NAME,
        quota_gib: 0_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: false,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id: Some(access.group_id),
        content: "",
        sort: 0_i32,
        speed_limit: access.speed_limit,
        device_limit: access.device_limit,
        reset_traffic_method: Some(2_i32),
        renew: false,
        show: false,
        carry_over_days: false,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
        custom_key: Some(key),
    })
    .await?;
    Ok(plan)
}

/// What the app draws its price chart from.
pub async fn catalogue() -> laravel::Result<Value> {
    let Some(on_sale) = pricing::on_sale().await? else {
        return Ok(json!({ "enabled": false }));
    };
    let mut catalogue = json!(on_sale);
    catalogue["supports_custom_gift"] = json!(true);
    Ok(catalogue)
}

/// What a customer asks the price of.
pub struct Wish<'a> {
    pub volume_gb: i64,
    pub duration_days: i64,
    /// Of the chart the customer has in front of them.
    pub pricing_revision: &'a str,
    pub coupon_code: &'a str,
    pub is_gift: bool,
}

pub async fn quote(user_id: u64, wish: Wish<'_>) -> laravel::Result<Value> {
    if !VOLUMES.contains(&wish.volume_gb) || !DAYS.contains(&wish.duration_days) {
        return Err(laravel::abort_with(
            422,
            "حجم صحیح بین ۱ تا ۱۰۲۴ گیگابایت و مدت صحیح بین ۱ تا ۳۶۵ روز وارد کنید.",
        ));
    }
    let coupon_code = wish.coupon_code.trim();
    db::transaction(async |_| {
        let on_sale = pricing::on_sale().await?.ok_or_else(unavailable)?;
        if on_sale.pricing_revision != wish.pricing_revision {
            return Err(price_changed());
        }
        let snapshot = Snapshot::of(&on_sale, wish.volume_gb, wish.duration_days);
        let tariff = snapshot.tariff_amount;
        if !(1..=MAX_PRICE).contains(&tariff) {
            return Err(laravel::abort_with(
                503,
                "قیمت این بسته قابل محاسبه نیست؛ حجم یا مدت دیگری انتخاب کنید.",
            ));
        }
        let template = template_plan(&on_sale.cohort).await?;
        let (money, _) = Money::work_out(user_id, template.id, tariff, coupon_code, wish.is_gift).await?;
        let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        let profile = auth_api::ensure_profile(user_id).await?;
        let quote = Quote {
            kind: KIND.into(),
            user_id,
            trade_no: commerce::generate_trade_no(),
            expires_at: laravel::now().timestamp().as_second() + QUOTE_SECONDS,
            template_plan_id: template.id,
            coupon_code: coupon_code.into(),
            is_gift: wish.is_gift,
            snapshot,
            money,
        };
        let sealed = crypt::encrypt_string(&json!(quote).to_string()).map_err(|_| laravel::abort(500))?;
        Ok(json!({
            "quote_token": sealed,
            "expires_at": quote.expires_at,
            "volume_gb": wish.volume_gb,
            "duration_days": wish.duration_days,
            "price_usd": (quote.snapshot.price_usd * 1e8).round() / 1e8,
            "tariff_amount": tariff,
            "discount_amount": quote.money.discount_amount,
            "total_amount": quote.money.total_amount,
            "balance_amount": quote.money.balance_amount,
            "payable_amount": quote.money.total_amount - quote.money.balance_amount,
            "wallet_balance": billing::balance(user_id).await?.max(0),
            "wallet_eligible": !profile.is_staff,
            "template_plan_id": template.id,
            "pricing_revision": on_sale.pricing_revision,
            "is_gift": wish.is_gift,
            "purpose": if wish.is_gift { "gift" } else { "self" },
            "will_reserve": !wish.is_gift && current.as_ref().is_some_and(delivery::wait_for_plan),
        }))
    })
    .await
}

impl Snapshot {
    fn of(on_sale: &Pricing, volume_gb: i64, duration_days: i64) -> Self {
        let price_usd = on_sale.model.price_usd(volume_gb, duration_days);
        Self {
            version: 1,
            volume_gb,
            duration_days,
            price_usd,
            tariff_amount: exchange::toman(price_usd, on_sale.exchange_rate),
            exchange_rate: on_sale.exchange_rate,
            source_plan_id: on_sale.source_plan_id,
            access: on_sale.cohort.clone(),
            pricing_revision: on_sale.pricing_revision.clone(),
            model: on_sale.model.clone(),
        }
    }
}

/// A customer's yes to a quote.
pub struct Purchase<'a> {
    pub quote_token: &'a str,
    /// The code as the customer has it in their form now.
    pub coupon_code: &'a str,
    pub is_gift: bool,
    pub use_wallet: bool,
    pub source: &'a str,
}

/// Place the order of a quote. Asking again with the same quote gives the same order, also when it
/// has been paid and prices have changed since.
pub async fn save(user_id: u64, purchase: Purchase<'_>) -> laravel::Result<(Order, OrderExtra)> {
    let quote = crypt::decrypt_string(purchase.quote_token)
        .ok()
        .and_then(|raw| serde_json::from_str::<Quote>(&raw).ok())
        .filter(|quote| quote.kind == KIND && quote.user_id == user_id && quote.is_gift == purchase.is_gift)
        .ok_or_else(invalid_quote)?;
    Box::pin(db::transaction(async |_| {
        if let Some(placed) = OrderExtra::first_where(OrderExtra::trade_no.eq(&quote.trade_no)).await? {
            let order = Order::find_or_fail(placed.order_id).await?;
            if order.user_id != user_id || Package::of(&placed).is_none() || placed.is_gift != purchase.is_gift {
                return Err(invalid_quote());
            }
            return Ok((order, placed));
        }
        if purchase.coupon_code.trim() != quote.coupon_code {
            return Err(quote_changed("کد تخفیف تغییر کرده است"));
        }
        let now = laravel::now().timestamp().as_second();
        if quote.expires_at <= now {
            return Err(refuse(
                409,
                "custom_quote_expired",
                "مهلت این پیش‌فاکتور تمام شده است؛ لطفاً پیش‌فاکتور تازه بگیرید.",
            ));
        }
        let on_sale = pricing::on_sale().await?;
        if on_sale.is_none_or(|on_sale| on_sale.pricing_revision != quote.snapshot.pricing_revision) {
            return Err(price_changed());
        }
        if commerce::has_open_order(user_id).await? {
            return Err(refuse(
                409,
                "pending_order",
                "ابتدا سفارش باز قبلی را پرداخت یا لغو کنید.",
            ));
        }
        let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
        if !purchase.is_gift {
            commerce::check_reservations(user_id, PACKAGE_PERIOD, current.as_ref()).await?;
        }
        let template = template_plan(&quote.snapshot.access).await?;
        if template.id != quote.template_plan_id {
            return Err(price_changed());
        }
        let tariff = quote.snapshot.tariff_amount;
        let (money, coupon) = Money::work_out(user_id, template.id, tariff, &quote.coupon_code, purchase.is_gift)
            .await
            .map_err(|error| {
                if error.status().is_client_error() {
                    quote_changed("کد تخفیف دیگر قابل استفاده نیست")
                } else {
                    error
                }
            })?;
        let agreed = &quote.money;
        if (&money.coupon, money.vip_discount, money.total_amount)
            != (&agreed.coupon, agreed.vip_discount, agreed.total_amount)
        {
            return Err(quote_changed("تخفیف‌ها تغییر کرده‌اند"));
        }
        if purchase.use_wallet && money.balance_amount != agreed.balance_amount {
            return Err(quote_changed("موجودی کیف پول تغییر کرده است"));
        }
        let snapshot = &quote.snapshot;
        commerce::place(commerce::NewOrder {
            user_id,
            plan_id: template.id,
            name: &format!(
                "{PACKAGE_NAME}: {} گیگابایت، {} روز",
                snapshot.volume_gb, snapshot.duration_days
            ),
            period: PACKAGE_PERIOD,
            order_type: match current {
                _ if purchase.is_gift => 8,
                Some(_) => 3,
                None => 1,
            },
            due: money.total_amount,
            discount: money.discount_amount,
            coupon,
            is_gift: purchase.is_gift,
            snapshot: Some(json!(snapshot).to_string()),
            exchange_rate: snapshot.exchange_rate,
            source: purchase.source,
            use_wallet: purchase.use_wallet,
            trade_no: Some(quote.trade_no.clone()),
            ..commerce::NewOrder::default()
        })
        .await
    }))
    .await
}
