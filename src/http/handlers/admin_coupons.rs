//! Discounts and gift cards for administrators: PHP Irboard's `Admin\CouponController` and
//! `Admin\GiftcardController`.

use super::admin_users::{csv_file, paging};
use crate::{
    http::input::{self, Query},
    models::{Coupon, Giftcard},
    services::{
        auth_api,
        codes::{self, CardDraft, CouponDraft, Order},
        commerce,
        protocols::{val_to_i64, val_to_u64},
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{model::update, prelude::*};
use serde_json::{Value, json};

fn done() -> Json<Value> {
    Json(json!({ "data": true }))
}

fn refused(message: &'static str) -> laravel::Error {
    laravel::abort_with(422, message)
}

/// The newest first, unless the page asks for another order.
fn order_of(query: &Query) -> Order<'_> {
    let (page, size) = paging(query);
    Order {
        by: input::asked(query, "sort"),
        ascending: input::asked(query, "sort_type") == "ASC",
        page,
        size,
    }
}

fn required(body: &Value, name: &str, why: &'static str) -> laravel::Result<i64> {
    input::number(body, name).ok_or_else(|| refused(why))
}

/// A limit as it was sent. One that was not sent stays as it is; nothing is no limit.
fn limit(body: &Value, name: &str, now: Option<i32>) -> laravel::Result<Option<i32>> {
    match body.get(name) {
        None => Ok(now),
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(value) => val_to_i64(value)
            .and_then(|limit| i32::try_from(limit).ok())
            .filter(|limit| *limit >= 0)
            .map(Some)
            .ok_or_else(|| refused("تعداد مجاز باید عدد باشد")),
    }
}

/// How many the page asks for at once; it asks for a file then, even if it is one.
fn many(body: &Value) -> laravel::Result<Option<u64>> {
    match body.get("generate_count") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(count) => val_to_u64(count)
            .map(|count| Some(count).filter(|count| *count > 0))
            .ok_or_else(|| refused("تعداد تولید باید عددی باشد")),
    }
}

// ── Discounts ──────────────────────────────────────────────────────────────

pub async fn coupon_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in_query(&query)).await?;
    let (rows, total) = codes::coupons(&order_of(&query)).await?;
    Ok(Json(json!({ "data": rows, "total": total })))
}

async fn coupon(body: &Value) -> laravel::Result<Coupon> {
    Coupon::find(input::id(body, "id"))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "کد تخفیف یافت نشد"))
}

/// Switch a discount on or off.
pub async fn coupon_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    let mut coupon = coupon(&body).await?;
    let show = !coupon.show;
    update!(coupon { show }).await?;
    Ok(done())
}

fn coupon_draft(body: &Value, now: Option<&Coupon>) -> laravel::Result<CouponDraft> {
    let list = |name: &str, kept: fn(&Coupon) -> &String| match body.get(name) {
        None => now
            .and_then(|coupon| serde_json::from_str::<Vec<Value>>(kept(coupon)).ok())
            .unwrap_or_default(),
        Some(chosen) => chosen.as_array().cloned().unwrap_or_default(),
    };
    Ok(CouponDraft {
        code: input::text_or_number(body, "code"),
        name: input::text_or_number(body, "name"),
        kind: required(body, "type", "نوع نمی‌تواند خالی باشد")? as i32,
        value: required(body, "value", "مبلغ یا درصد نمی‌تواند خالی باشد")?,
        limit_use: limit(
            body,
            "limit_use",
            now.and_then(|coupon| Some((coupon.limit_use? - coupon.used_count).max(0))),
        )?,
        limit_use_with_user: limit(
            body,
            "limit_use_with_user",
            now.and_then(|coupon| coupon.limit_use_with_user),
        )?,
        plans: list("limit_plan_ids", |coupon| &coupon.limit_plan_ids)
            .iter()
            .filter_map(val_to_u64)
            .collect(),
        periods: list("limit_period", |coupon| &coupon.limit_period)
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect(),
        started_at: required(body, "started_at", "زمان شروع نمی‌تواند خالی باشد")?,
        ended_at: required(body, "ended_at", "زمان پایان نمی‌تواند خالی باشد")?,
    })
}

/// Make a discount, change one, or make many: the page then gets a file with them.
pub async fn coupon_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Response> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    if let Some(count) = many(&body)? {
        let made = codes::add_coupons(&coupon_draft(&body, None)?, count).await?;
        return Ok(csv_file(made, "coupons.csv"));
    }
    if input::id(&body, "id") == 0 {
        codes::add_coupon(&coupon_draft(&body, None)?, false).await?;
    } else {
        let coupon = coupon(&body).await?;
        let draft = coupon_draft(&body, Some(&coupon))?;
        codes::change_coupon(coupon, &draft).await?;
    }
    Ok(done().into_response())
}

pub async fn coupon_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    commerce::drop_coupon(coupon(&body).await?.id).await?;
    Ok(done())
}

// ── Gift cards ─────────────────────────────────────────────────────────────

pub async fn giftcard_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in_query(&query)).await?;
    let (rows, total) = codes::gift_cards(&order_of(&query)).await?;
    Ok(Json(json!({ "data": rows, "total": total })))
}

async fn gift_card(body: &Value) -> laravel::Result<Giftcard> {
    Giftcard::find(input::id(body, "id"))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "گیفت‌کارت یافت نشد"))
}

fn card_draft(body: &Value, now: Option<&Giftcard>) -> laravel::Result<CardDraft> {
    let kind = required(body, "type", "نوع نمی‌تواند خالی باشد")? as i32;
    Ok(CardDraft {
        code: input::text_or_number(body, "code"),
        name: input::text_or_number(body, "name"),
        kind,
        value: if kind == 4 {
            input::number(body, "value").unwrap_or(0)
        } else {
            required(body, "value", "مقدار نمی‌تواند خالی باشد")?
        },
        plan_id: match body.get("plan_id") {
            None => now.and_then(|card| card.plan_id).map(|id| id as u64),
            Some(plan) => val_to_u64(plan),
        },
        limit_use: limit(body, "limit_use", now.and_then(codes::left_of))?,
        started_at: required(body, "started_at", "زمان شروع نمی‌تواند خالی باشد")?,
        ended_at: required(body, "ended_at", "زمان پایان نمی‌تواند خالی باشد")?,
    })
}

/// Make a gift card, change one, or make many: the page then gets a file with them.
pub async fn giftcard_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Response> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    if let Some(count) = many(&body)? {
        let made = codes::add_cards(&card_draft(&body, None)?, count).await?;
        return Ok(csv_file(made, "giftcards.csv"));
    }
    if input::id(&body, "id") == 0 {
        codes::add_card(&card_draft(&body, None)?).await?;
    } else {
        let card = gift_card(&body).await?;
        let draft = card_draft(&body, Some(&card))?;
        codes::change_card(card, &draft).await?;
    }
    Ok(done().into_response())
}

pub async fn giftcard_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    auth_api::require_admin(&headers, input::token_in(&body)).await?;
    commerce::drop_giftcard(gift_card(&body).await?.id).await?;
    Ok(done())
}
