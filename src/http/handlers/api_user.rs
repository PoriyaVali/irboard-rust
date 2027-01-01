use crate::models::{Order, OrderExtra, Payment};
use crate::services::payments::{self, Checkout, cards, receipts};
use crate::services::{
    auth_api, billing, commerce, content, custom_plans, loyalty, node_list, order_view, platform, protocols, settings,
};
use axum::{
    extract::Query as UrlQuery,
    http::{HeaderMap, header},
};
use laravel::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn q_auth(q: &BTreeMap<String, String>) -> Option<&str> {
    q.get("auth_data").map(String::as_str)
}

fn j_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0).or_else(|| n.as_f64().map(|f| f != 0.0)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// A whole number. A fraction is refused, not rounded.
fn j_whole(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}

pub async fn comm_config(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": settings::user_comm_config().await? })))
}

// ── Plans & Custom Plans ───────────────────────────────────────────────────

pub async fn plan_custom_catalogue(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": custom_plans::catalogue().await? })))
}

pub async fn plan_custom_quote(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let wish = custom_plans::Wish {
        volume_gb: body.get("volume_gb").and_then(j_whole).unwrap_or(0),
        duration_days: body.get("duration_days").and_then(j_whole).unwrap_or(0),
        pricing_revision: body
            .get("pricing_revision")
            .and_then(Value::as_str)
            .ok_or_else(|| laravel::abort_with(422, "نسخهٔ تعرفه‌ها فرستاده نشده است."))?,
        coupon_code: body.get("coupon_code").and_then(Value::as_str).unwrap_or(""),
        is_gift: body.get("is_gift").and_then(j_bool).unwrap_or(false),
    };
    let quote = custom_plans::quote(auth.user.id, wish).await?;
    Ok(Json(json!({ "data": quote })))
}

// ── Orders & Checkout ──────────────────────────────────────────────────────

pub async fn order_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let plan_id = body.get("plan_id").and_then(protocols::val_to_u64).unwrap_or(0);
    let period = body.get("period").and_then(Value::as_str).unwrap_or("month_price");
    let coupon = body.get("coupon_code").and_then(Value::as_str);
    let deposit_amount = body.get("deposit_amount").and_then(j_whole);
    let is_gift = body.get("is_gift").and_then(j_bool).unwrap_or(false);
    let source = body.get("source").and_then(Value::as_str).unwrap_or("api");
    let use_wallet = body.get("use_wallet").and_then(j_bool).unwrap_or(true);
    let (_order, extra) = commerce::create_order_with_options(
        auth.user.id,
        plan_id,
        period,
        coupon,
        deposit_amount,
        is_gift,
        commerce::OrderOptions { source, use_wallet },
    )
    .await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn order_save_gift(
    headers: HeaderMap,
    axum::Json(mut body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    body["is_gift"] = json!(true);
    order_save(headers, axum::Json(body)).await
}

pub async fn order_save_custom(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    if body.get("is_gift").and_then(j_bool).unwrap_or(false) {
        return Err(laravel::abort_with(422, "برای هدیه از بخش خرید هدیه استفاده کنید."));
    }
    save_custom(headers, body, false).await
}

pub async fn order_save_custom_gift(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    save_custom(headers, body, true).await
}

async fn save_custom(headers: HeaderMap, body: Value, is_gift: bool) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let text = |key: &str| body.get(key).and_then(Value::as_str);
    let purchase = custom_plans::Purchase {
        quote_token: text("quote_token").ok_or_else(|| laravel::abort_with(422, "پیش‌فاکتور فرستاده نشده است."))?,
        coupon_code: text("coupon_code").unwrap_or(""),
        is_gift,
        use_wallet: body.get("use_wallet").and_then(j_bool).unwrap_or(true),
        source: text("source").unwrap_or("api"),
    };
    let (_order, extra) = custom_plans::save(auth.user.id, purchase).await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn order_checkout(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != auth.user.id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    if commerce::order_status_code(&order.status) == 3 {
        return Ok(Json(json!({ "type": -1, "data": true })));
    }
    if order.status != "pending" {
        return Err(laravel::abort_with(422, "این سفارش قابل پرداخت نیست."));
    }
    let use_wallet = body.get("use_wallet").and_then(j_bool).unwrap_or(false);
    let method_id = body.get("method").and_then(protocols::val_to_u64);
    if order.amount == 0
        || (extra.period != "deposit"
            && (use_wallet || (method_id.is_none() && matches!(extra.period.as_str(), "custom_price" | "product")))
            && billing::balance(auth.user.id).await? >= order.amount)
    {
        commerce::open_order(order.id, Some("wallet"), order.amount > 0).await?;
        return Ok(Json(json!({ "type": -1, "data": true })));
    }
    let source = body.get("source").and_then(Value::as_str);
    let (kind, data) = match payments::start(auth.user.id, trade_no, method_id, source).await? {
        Checkout::Opened => (-1, json!(true)),
        Checkout::Card(card) => (0, card),
        Checkout::Redirect(url) => (1, json!(url)),
    };
    Ok(Json(json!({ "type": kind, "data": data })))
}

pub async fn order_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let status = q
        .get("status")
        .map(|status| status.trim())
        .filter(|status| !status.is_empty());
    Ok(Json(json!({ "data": order_view::list(auth.user.id, status).await? })))
}

pub async fn order_detail(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    Ok(Json(
        json!({ "data": order_view::detail(auth.user.id, trade_no).await? }),
    ))
}

pub async fn order_check(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != auth.user.id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    Ok(Json(json!({ "data": commerce::order_status_code(&order.status) })))
}

pub async fn order_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    commerce::cancel_order_by_id(auth.user.id, extra.order_id, false).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn payment_methods(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = Payment::query()
        .filter(Payment::enable.eq(true))
        .order_by(Payment::sort.asc())
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "payment": p.payment,
                "icon": p.icon,
                "handling_fee_fixed": p.handling_fee_fixed,
                "handling_fee_percent": p.handling_fee_percent,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

// ── Card-to-Card ───────────────────────────────────────────────────────────

fn missing_trade_no() -> laravel::Error {
    laravel::abort_with(400, "شماره سفارش الزامی است")
}

/// A field the app sends as text and a form may have turned into a number.
fn text_field(body: &Value, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| match body.get(*name)? {
            Value::String(text) => Some(text.trim().to_owned()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .filter(|text| !text.is_empty())
}

pub async fn card_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q.get("trade_no").ok_or_else(missing_trade_no)?;
    Ok(Json(json!({ "data": cards::info(auth.user.id, trade_no).await? })))
}

pub async fn card_claim(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = text_field(&body, &["trade_no"]).ok_or_else(missing_trade_no)?;
    let tracking = text_field(&body, &["tracking_number", "reference_code"]);
    let receipt = match text_field(&body, &["receipt", "receipt_base64"]) {
        Some(picture) => Some(receipts::decode(&picture)?),
        None => None,
    };
    let card = cards::claim(
        auth.user.id,
        &trade_no,
        cards::Claim {
            tracking_number: tracking.as_deref(),
            receipt,
            telegram_file: None,
            ip: Some(auth_api::client_ip(&headers)),
            user_agent: headers
                .get(header::USER_AGENT)
                .and_then(|agent| agent.to_str().ok())
                .map(|agent| agent.chars().take(500).collect()),
        },
    )
    .await?;
    Ok(Json(json!({
        "data": {
            "success": true,
            "message": "درخواست شما ثبت شد. پس از تأیید ادمین، سفارش فعال می‌شود.",
            "status": card.status,
            "status_label": cards::label(&card.status),
            "receipt": receipts::attached(&card),
        }
    })))
}

pub async fn card_receipt(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = text_field(&body, &["trade_no"]).ok_or_else(missing_trade_no)?;
    let picture = text_field(&body, &["receipt", "receipt_base64"]).unwrap_or_default();
    cards::attach_receipt(auth.user.id, &trade_no, receipts::decode(&picture)?).await?;
    Ok(Json(json!({ "data": { "receipt": true } })))
}

pub async fn card_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = text_field(&body, &["trade_no"]).ok_or_else(missing_trade_no)?;
    cards::cancel(auth.user.id, &trade_no).await?;
    Ok(Json(json!({ "data": { "success": true, "message": "پرداخت لغو شد" } })))
}

// ── Coupons, Invites, Loyalty, Add-ons ─────────────────────────────────────

pub async fn loyalty_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": loyalty::info(auth.user.id).await? })))
}

pub async fn loyalty_history(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let page = q.get("page").and_then(|page| page.parse().ok()).unwrap_or(1);
    Ok(Json(loyalty::history(auth.user.id, page, None).await?))
}

pub async fn loyalty_redeem(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let kind = body.get("type").and_then(Value::as_str).unwrap_or("");
    let size = body.get("size").and_then(protocols::val_to_i64).unwrap_or(0);
    Ok(Json(
        json!({ "data": loyalty::redeem(auth.user.id, kind, size).await? }),
    ))
}

pub async fn loyalty_pay(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    Ok(Json(
        json!({ "data": loyalty::pay_order(auth.user.id, trade_no).await? }),
    ))
}

pub async fn loyalty_unpay(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    Ok(Json(
        json!({ "data": loyalty::unpay_order(auth.user.id, trade_no).await? }),
    ))
}

// ── Digital Storefront, Appstore, Music, Servers, Tickets, Notices, Docs ───

pub async fn appstore_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": content::appstore_catalog_json(false).await? })))
}

/// The nodes an account reaches. An app that still has the list, by its `ETag`, is told so.
pub async fn server_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Response> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let key = auth_api::ensure_access_key(auth.user.id).await?;
    let list = node_list::of(&key, &auth.profile).await?;
    let has_it = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|tags| tags.to_str().ok())
        .is_some_and(|tags| tags.contains(&list.tag));
    let answer = if has_it {
        Response::new("").with_status(304)
    } else {
        Response::new(json!({ "data": list.nodes }).to_string()).with_header("Content-Type", "application/json")
    };
    Ok(answer.with_header("ETag", format!("\"{}\"", list.tag)))
}

pub async fn telegram_bot_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({
        "data": {
            "username": platform::telegram_bot_username().await?,
            "enabled": settings::get_bool("telegram_bot_enable", false).await?,
        }
    })))
}

pub async fn telegram_link(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, None).await?;
    let code = platform::issue_telegram_link_code(auth.user.id).await?;
    let username = platform::telegram_bot_username().await?;
    let link = if username.is_empty() {
        None
    } else {
        Some(format!("https://t.me/{username}?start=bind_{code}"))
    };
    Ok(Json(json!({ "data": { "code": code, "link": link } })))
}

pub async fn comm_stripe_pk(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let pk = resolve_stripe_pk(q.get("id").and_then(|s| s.parse::<u64>().ok())).await?;
    Ok(Json(json!({ "data": pk })))
}

pub async fn comm_stripe_pk_post(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let pk = resolve_stripe_pk(body.get("id").and_then(protocols::val_to_u64)).await?;
    Ok(Json(json!({ "data": pk })))
}

async fn resolve_stripe_pk(id: Option<u64>) -> laravel::Result<String> {
    Payment::query()
        .filter(Payment::id.eq(id.unwrap_or(0)) & Payment::payment.eq("StripeCredit"))
        .first()
        .await?
        .and_then(|payment| serde_json::from_str::<Value>(&payment.config_json).ok())
        .and_then(|config| Some(config.get("stripe_pk_live")?.as_str()?.to_owned()))
        .ok_or_else(|| laravel::abort_with(404, "درگاه پرداخت یافت نشد."))
}
