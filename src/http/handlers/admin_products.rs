//! The store of digital goods for administrators: PHP Irboard's `Admin\ProductController`.

use super::admin_users::paging;
use crate::{
    http::input::{self, Query},
    services::{
        auth_api,
        products::{self, Draft},
        protocols::val_to_bool,
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::prelude::*;
use serde_json::{Value, json};

/// A state in the address; without one the list has all.
fn status(query: &Query) -> Option<i32> {
    input::asked(query, "status").parse().ok()
}

/// The pages of the store have 20 rows unless more are asked for, and 100 at most.
fn page_of(query: &Query) -> (u64, u64) {
    let (page, size) = paging(query);
    let asked = query.contains_key("pageSize") || query.contains_key("page_size");
    (page, if asked { size.min(100) } else { 20 })
}

fn done() -> Json<Value> {
    Json(json!({ "data": true }))
}

pub async fn fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": products::all().await? })))
}

pub async fn save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    let id = Some(input::id(&body, "id")).filter(|id| *id > 0);
    let delivery = match input::text(&body, "delivery") {
        "" => products::STOCK,
        delivery => delivery,
    };
    let saved = products::save(
        id,
        Draft {
            name: &input::text_or_number(&body, "name"),
            category: &input::text_or_number(&body, "category"),
            description: &input::text_or_number(&body, "description"),
            image: input::text(&body, "image"),
            price: input::number(&body, "price"),
            delivery,
            fields: &body["fields"],
            content: &body["content"],
            per_user_limit: input::number(&body, "per_user_limit"),
            low_stock: input::number(&body, "low_stock").unwrap_or(3),
            show: body.get("show").and_then(val_to_bool).unwrap_or(false),
            sort: input::number(&body, "sort").unwrap_or(0),
        },
    )
    .await?;
    Ok(Json(json!({ "data": saved })))
}

pub async fn drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    if products::remove(input::id(&body, "id")).await? {
        return Ok(done());
    }
    Ok(Json(json!({
        "data": true,
        "message": "این محصول فروش داشته است؛ مخفی شد و حذف نشد",
    })))
}

pub async fn items(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in_query(&query)).await?;
    let product = input::asked_number(&query, "product_id").unwrap_or(0);
    let (page, size) = page_of(&query);
    let (units, total) = products::stocked(product, status(&query), page, size).await?;
    Ok(Json(json!({ "data": units, "total": total })))
}

pub async fn import(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    // Blanks are part of what is sold, so the text is taken as it is.
    let text = body.get("text").and_then(Value::as_str).unwrap_or("");
    let (added, rejected) = products::stock_up(input::id(&body, "product_id"), text).await?;
    Ok(Json(json!({ "data": { "added": added, "rejected": rejected } })))
}

pub async fn item_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    let withdrawn = body
        .get("withdrawn")
        .map(|withdrawn| val_to_bool(withdrawn).unwrap_or(false));
    products::change_unit(input::id(&body, "id"), body.get("data"), withdrawn).await?;
    Ok(done())
}

pub async fn item_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    products::remove_unit(input::id(&body, "id")).await?;
    Ok(done())
}

pub async fn deliveries(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in_query(&query)).await?;
    let product = input::asked_number(&query, "product_id").filter(|id| *id > 0);
    let (page, size) = page_of(&query);
    let (rows, total) = products::deliveries(status(&query), product, page, size).await?;
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn deliver(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    let data = match &body["data"] {
        Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
        data => data.clone(),
    };
    products::deliver(input::id(&body, "id"), &data, input::text(&body, "note")).await?;
    Ok(done())
}
