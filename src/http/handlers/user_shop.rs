//! What a customer can buy or earn beside an order, in the app's API: plans, coupons, invitations,
//! groups paid by the gigabyte, digital goods.

use crate::http::input::{self, Query};
use crate::models::{CommissionLog, InviteCode, Order, OrderExtra, Plan, PlanExtra, Subscription};
use crate::services::{addons, auth_api, codes, commerce, commissions, products, protocols::val_to_bool};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::prelude::*;
use serde_json::{Value, json};
use std::collections::HashMap;

// ── Plans and coupons ──────────────────────────────────────────────────────

/// One plan that the customer may see, or all that are on sale with the places left in them.
pub async fn plan_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let data = match input::asked_number(&query, "id") {
        Some(id) => one_plan(auth.user.id, id).await?,
        None => json!(all_plans().await?),
    };
    Ok(Json(json!({ "data": data, "gift_purchase_enabled": true })))
}

async fn one_plan(user_id: u64, id: u64) -> laravel::Result<Value> {
    let gone = || laravel::abort_with(404, "پلن یافت نشد.");
    let plan = Plan::find(id).await?.ok_or_else(gone)?;
    let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
    let current = Subscription::first_where(Subscription::user_id.eq(user_id)).await?;
    if !commerce::visible_to(&plan, extra.as_ref(), current.as_ref()) {
        return Err(gone());
    }
    Ok(commerce::plan_to_api_json(&plan, extra.as_ref()).await)
}

async fn all_plans() -> laravel::Result<Vec<Value>> {
    let mut plans = Plan::query()
        .filter(Plan::enabled.eq(true))
        .order_by(Plan::id.asc())
        .get()
        .await?;
    let extras: HashMap<u64, PlanExtra> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.plan_id, extra))
        .collect();
    plans.retain(|plan| {
        extras
            .get(&plan.id)
            .is_none_or(|extra| extra.show && extra.custom_key.is_none())
    });
    plans.sort_by_key(|plan| extras.get(&plan.id).map_or(0, |extra| extra.sort));
    // Counting accounts is most of the work, and only a plan with a limit needs it.
    let limited = plans
        .iter()
        .any(|plan| extras.get(&plan.id).is_some_and(|extra| extra.capacity_limit.is_some()));
    let taken = if limited {
        commerce::plan_counts().await?
    } else {
        Default::default()
    };
    let mut shown = Vec::new();
    for plan in &plans {
        let extra = extras.get(&plan.id);
        let mut data = commerce::plan_to_api_json(plan, extra).await;
        if let Some(limit) = extra.and_then(|extra| extra.capacity_limit) {
            data["capacity_limit"] = json!(i64::from(limit) - taken.get(&plan.id).copied().unwrap_or(0));
        }
        shown.push(data);
    }
    Ok(shown)
}

pub async fn coupon_check(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let code = input::text_or_number(&body, "code");
    if code.is_empty() {
        return Err(laravel::abort_with(422, "کد تخفیف الزامی است."));
    }
    let plan = Some(input::id(&body, "plan_id")).filter(|plan| *plan > 0);
    let period = Some(input::text(&body, "period")).filter(|period| !period.is_empty());
    let coupon = commerce::validate_coupon(&code, auth.user.id, plan, period).await?;
    Ok(Json(json!({
        "data": codes::coupon_row(&coupon),
        "is_gift": coupon.is_gift,
    })))
}

// ── Invitations ────────────────────────────────────────────────────────────

pub async fn invite_save(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    commissions::new_invitation(auth.user.id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn invite_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let codes: Vec<Value> = InviteCode::query()
        .filter(InviteCode::user_id.eq(auth.user.id) & InviteCode::status.eq(0_i32))
        .order_by(InviteCode::id.asc())
        .get()
        .await?
        .iter()
        .map(|code| {
            json!({
                "id": code.id,
                "user_id": code.user_id,
                "code": code.code,
                "status": code.status,
                "pv": code.pv,
                "created_at": code.created_at.as_second(),
                "updated_at": code.updated_at.as_second(),
            })
        })
        .collect();
    let stat = commissions::summary(auth.user.id).await?;
    Ok(Json(json!({ "data": { "codes": codes, "stat": stat } })))
}

/// What the invited customers' orders have earned, newest first.
pub async fn invite_details(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let asked = |names: [&str; 2]| names.into_iter().find_map(|name| input::asked_number(&query, name));
    let page = asked(["current", "page"]).unwrap_or(1).max(1);
    let size = asked(["page_size", "pageSize"]).unwrap_or(10).clamp(10, 200);
    let earned = CommissionLog::query()
        .filter(CommissionLog::invite_user_id.eq(auth.user.id) & CommissionLog::get_amount.gt(0_i64))
        .order_by(CommissionLog::id.desc())
        .paginate(size)
        .page(page)
        .await?;
    let shown: Vec<Value> = earned
        .items()
        .iter()
        .map(|log| {
            json!({
                "id": log.id,
                "trade_no": log.trade_no,
                "order_amount": log.order_amount,
                "get_amount": log.get_amount,
                "created_at": log.created_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": shown, "total": earned.total() })))
}

// ── Groups paid by the gigabyte ────────────────────────────────────────────

pub async fn addon_list(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": addons::list(auth.user.id).await? })))
}

pub async fn addon_enable(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    addons::enable(auth.user.id, input::id(&body, "group_id")).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn addon_disable(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    addons::disable(auth.user.id, input::id(&body, "group_id")).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn addon_usage(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": addons::usage(auth.user.id).await? })))
}

// ── Digital goods ──────────────────────────────────────────────────────────

pub async fn product_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": products::on_sale().await? })))
}

pub async fn product_order(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let options = commerce::OrderOptions {
        source: body.get("source").and_then(Value::as_str).unwrap_or("api"),
        use_wallet: body.get("use_wallet").and_then(val_to_bool).unwrap_or(true),
    };
    let (_, extra) = products::order(auth.user.id, input::id(&body, "product_id"), options).await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn product_purchases(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": products::purchases(auth.user.id).await? })))
}

/// One purchase with what it delivered.
pub async fn product_delivery(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let gone = || laravel::abort_with(404, "سفارش یافت نشد");
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(input::asked(&query, "trade_no")))
        .await?
        .filter(|extra| extra.product_id.is_some())
        .ok_or_else(gone)?;
    let order = Order::find(extra.order_id)
        .await?
        .filter(|order| order.user_id == auth.user.id)
        .ok_or_else(gone)?;
    Ok(Json(json!({
        "data": {
            "trade_no": extra.trade_no,
            "status": commerce::order_status_code(&order.status),
            "product": products::sold(&extra, &order.name),
            "paid_at": extra.paid_at,
            "delivery": products::delivery(extra.order_id).await?,
        }
    })))
}
