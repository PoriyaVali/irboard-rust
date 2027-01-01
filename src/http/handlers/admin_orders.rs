//! The administrator's orders.

use crate::{
    http::handlers::admin_users::paging,
    models::{OrderExtra, Plan, User},
    services::{
        auth_api, commerce,
        filters::Filter,
        order_list::{self, Search},
        protocols::{val_to_bool as j_bool, val_to_i64 as j_i64, val_to_u64 as j_u64},
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{model::update, prelude::*};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn auth_in(body: &Value) -> Option<&str> {
    body.get("auth_data").and_then(Value::as_str)
}

/// The order a body names, by its trade number or its id.
async fn order_in(body: &Value) -> laravel::Result<u64> {
    let named = match body.get("trade_no").and_then(Value::as_str) {
        Some(trade_no) => OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
            .await?
            .map(|extra| extra.order_id),
        None => body.get("id").and_then(j_u64),
    };
    named.ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد"))
}

pub async fn order_fetch(
    headers: HeaderMap,
    UrlQuery(query): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, query.get("auth_data").map(String::as_str)).await?;
    let text = |name: &str| query.get(name).map_or("", |value| value.trim());
    let mut found = Search::filtered(&Filter::of_query(&query))?
        .in_state(text("status"))?
        .containing(text("search"));
    if !matches!(text("is_commission"), "" | "0" | "false") {
        found = found.with_commission();
    }
    let (page, size) = paging(&query);
    let total = found.count().await?;
    Ok(Json(json!({ "data": found.page(page, size).await?, "total": total })))
}

pub async fn order_detail(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let detail = order_list::detail(order_in(&body).await?).await?;
    Ok(Json(json!({ "data": detail })))
}

pub async fn order_assign(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let plan_id = body.get("plan_id").and_then(j_u64).unwrap_or(0);
    let period = body.get("period").and_then(Value::as_str).unwrap_or("month_price");
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|email| email.trim().to_ascii_lowercase())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل کاربر الزامی است."))?;
    let user = User::first_where(User::email.eq(&email))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد."))?;
    let amount = match body.get("total_amount").and_then(j_i64) {
        Some(amount) => amount,
        None => Plan::find_or_fail(plan_id).await?.price,
    };
    let (order, extra) = commerce::assign_order(user.id, plan_id, period, amount).await?;
    // Irboard leaves it to the customer to pay, or to an admin to open.
    if body.get("mark_paid").and_then(j_bool).unwrap_or(false) {
        commerce::open_order(order.id, Some("admin_assign"), false).await?;
    }
    Ok(Json(json!({ "data": extra.trade_no, "order_id": order.id })))
}

pub async fn order_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let mut extra = OrderExtra::first_where(OrderExtra::order_id.eq(order_in(&body).await?))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد"))?;
    // The rest of an order changes only by paying, opening or cancelling it.
    if let Some(status) = body.get("commission_status").filter(|status| !status.is_null()) {
        let status = j_i64(status)
            .filter(|status| matches!(status, 0 | 1 | 3))
            .ok_or_else(|| laravel::abort_with(422, "وضعیت پورسانت دارای فرمت نادرست است."))?;
        update!(extra {
            commission_status: status as i32
        })
        .await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn order_paid(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    commerce::open_order(order_in(&body).await?, Some("admin_manual"), false).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn order_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    commerce::cancel_order_by_id(0, order_in(&body).await?, true).await?;
    Ok(Json(json!({ "data": true })))
}
