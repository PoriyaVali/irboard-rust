//! The numbers of the administrator's dashboard.

use crate::{
    http::handlers::admin_users::paging,
    models::DailyStat,
    services::{
        auth_api,
        calendar::{self, DAY},
        statistics,
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

type Query = UrlQuery<BTreeMap<String, String>>;

async fn admin(headers: &HeaderMap, query: &BTreeMap<String, String>) -> laravel::Result<()> {
    auth_api::require_admin(headers, query.get("auth_data").map(String::as_str)).await?;
    Ok(())
}

fn number(query: &BTreeMap<String, String>, name: &str) -> Option<i64> {
    query.get(name)?.trim().parse().ok()
}

/// The last `days` days, today included: PHP has only today and yesterday.
fn since(query: &BTreeMap<String, String>) -> i64 {
    calendar::today() - (number(query, "days").unwrap_or(1).clamp(1, 90) - 1) * DAY
}

pub async fn stat_override(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    Ok(Json(json!({ "data": statistics::overview().await? })))
}

pub async fn stat_order(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    Ok(Json(json!({ "data": statistics::chart().await? })))
}

pub async fn stat_server_today(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let today = calendar::today();
    Ok(Json(
        json!({ "data": statistics::nodes_by_traffic(today, today + DAY).await? }),
    ))
}

pub async fn server_traffic_top15(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let until = calendar::today() + DAY;
    Ok(Json(
        json!({ "data": statistics::nodes_by_traffic(since(&query), until).await? }),
    ))
}

pub async fn stat_server_last(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let today = calendar::today();
    Ok(Json(
        json!({ "data": statistics::nodes_by_traffic(today - DAY, today).await? }),
    ))
}

pub async fn stat_user_today(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let until = calendar::today() + DAY;
    Ok(Json(
        json!({ "data": statistics::users_by_traffic(since(&query), until).await? }),
    ))
}

pub async fn stat_user_last(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let today = calendar::today();
    Ok(Json(
        json!({ "data": statistics::users_by_traffic(today - DAY, today).await? }),
    ))
}

/// The days of one account, the last one first.
pub async fn stat_user_history(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let user = number(&query, "user_id")
        .and_then(|user| u64::try_from(user).ok())
        .ok_or_else(|| laravel::abort_with(422, "شناسهٔ کاربر الزامی است"))?;
    let (page, size) = paging(&query);
    let (days, total) = statistics::days_of_user(user, page, size).await?;
    Ok(Json(json!({ "data": days, "total": total })))
}

/// The busiest nodes, or with `type=user` accounts, since the day of `start_at`.
pub async fn stat_ranking(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let until = calendar::today() + DAY;
    let since = number(&query, "start_at").map_or_else(calendar::today, calendar::day_start);
    let users = query.get("type").is_some_and(|kind| kind.trim().starts_with("user"));
    let data = if users {
        statistics::users_by_traffic(since, until).await?
    } else {
        statistics::nodes_by_traffic(since, until).await?
    };
    Ok(Json(json!({ "data": data })))
}

/// The counted days between `start_at` and `end_at`, all numbers of each or the one named by `type`.
pub async fn stat_record(headers: HeaderMap, UrlQuery(query): Query) -> laravel::Result<Json<Value>> {
    admin(&headers, &query).await?;
    let from = number(&query, "start_at").unwrap_or_else(|| calendar::today() - 29 * DAY);
    let until = number(&query, "end_at").unwrap_or_else(|| laravel::now().timestamp().as_second());
    let kind = query.get("type").map_or("", |kind| kind.trim());
    let days = DailyStat::query()
        .filter(DailyStat::day.ge(from) & DailyStat::day.le(until))
        .order_by(DailyStat::day.asc())
        .get()
        .await?;
    let rows: Vec<Value> = days
        .iter()
        .map(|day| {
            let (name, value) = match kind {
                "paid_total" => ("مبلغ پرداختی", day.paid_total),
                "paid_count" => ("تعداد پرداخت", day.paid_count),
                "order_total" => ("مبلغ سفارش", day.order_total),
                "order_count" => ("تعداد سفارش", day.order_count),
                "commission_total" => ("مبلغ کمیسیون", day.commission_total),
                "commission_count" => ("تعداد کمیسیون", day.commission_count),
                "register_count" => ("ثبت‌نام", day.register_count),
                "invite_count" => ("دعوت", day.invite_count),
                "transfer_used_total" => ("ترافیک مصرفی", day.transfer_used_total),
                _ => return json!(day),
            };
            json!({ "type": name, "date": day.day, "value": value })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}
