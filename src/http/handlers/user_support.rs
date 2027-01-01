//! The app's help section: tickets, articles and announcements.

use crate::{
    http::input::{Query, asked, asked_number, id, number, text, text_or_number, token_in, token_in_query},
    services::{
        articles, auth_api,
        tickets::{self, Reader, Search},
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::prelude::*;
use serde_json::{Value, json};

/// What succeeded, as PHP answers it.
fn done() -> Json<Value> {
    Json(json!({ "data": true }))
}

pub async fn ticket_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in_query(&query)).await?;
    let mine = Search::of(auth.user.id);
    if let Some(id) = asked_number(&query, "id") {
        let ticket = mine.find(id).await?;
        return Ok(Json(
            json!({ "data": tickets::conversation(&ticket, Reader::Customer).await? }),
        ));
    }
    let mut list = mine.newest().await?;
    for ticket in &mut list {
        ticket.email = None;
    }
    Ok(Json(json!({ "data": list })))
}

pub async fn ticket_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in(&body)).await?;
    let level = number(&body, "level")
        .filter(|level| (0..=2).contains(level))
        .ok_or_else(|| laravel::abort_with(422, "اولویت تیکت معتبر نیست."))?;
    tickets::open(
        auth.user.id,
        text(&body, "subject"),
        level as i32,
        text(&body, "message"),
        Some(&auth_api::client_ip(&headers)),
    )
    .await?;
    Ok(done())
}

pub async fn ticket_reply(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in(&body)).await?;
    tickets::reply(
        auth.user.id,
        id(&body, "id"),
        text(&body, "message"),
        true,
        Some(&auth_api::client_ip(&headers)),
    )
    .await?;
    Ok(done())
}

pub async fn ticket_close(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in(&body)).await?;
    let ticket = Search::of(auth.user.id).find(id(&body, "id")).await?;
    tickets::close(ticket.id).await?;
    Ok(done())
}

pub async fn ticket_withdraw(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in(&body)).await?;
    tickets::withdraw(
        auth.user.id,
        text(&body, "withdraw_method"),
        &text_or_number(&body, "withdraw_account"),
        Some(&auth_api::client_ip(&headers)),
    )
    .await?;
    Ok(done())
}

pub async fn notice_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in_query(&query)).await?;
    if query.contains_key("id") {
        let notice = articles::notice(&auth.user, asked_number(&query, "id").unwrap_or(0))
            .await?
            .ok_or_else(|| laravel::abort_with(404, "اعلان پیدا نشد."))?;
        return Ok(Json(json!({ "data": articles::notice_row(&notice) })));
    }
    let (notices, total) = articles::notices(
        &auth.user,
        asked_number(&query, "current").unwrap_or(1),
        asked_number(&query, "pageSize").unwrap_or(5),
    )
    .await?;
    let rows: Vec<Value> = notices.iter().map(articles::notice_row).collect();
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn knowledge_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in_query(&query)).await?;
    let data = match asked_number(&query, "id") {
        Some(id) => articles::read(id, auth.user.id).await?,
        None => articles::grouped(asked(&query, "language"), asked(&query, "keyword")).await?,
    };
    Ok(Json(json!({ "data": data })))
}

pub async fn knowledge_categories(
    headers: HeaderMap,
    UrlQuery(query): UrlQuery<Query>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, token_in_query(&query)).await?;
    Ok(Json(
        json!({ "data": articles::categories(asked(&query, "language")).await? }),
    ))
}

/// The same articles as older apps ask for them. PHP Irboard no longer has this address.
pub async fn tutorial_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, token_in_query(&query)).await?;
    let as_tutorial = |mut article: Value| {
        article["category_id"] = json!(0);
        article["steps"] = article["body"].clone();
        article
    };
    if let Some(id) = asked_number(&query, "id") {
        let article = articles::read(id, auth.user.id).await?;
        return Ok(Json(json!({ "data": as_tutorial(article) })));
    }
    let reader = articles::Reader::of(auth.user.id).await?;
    let tutorials: Vec<Value> = articles::shown(asked(&query, "language"), "")
        .await?
        .iter()
        .map(|article| as_tutorial(reader.article(article)))
        .collect();
    Ok(Json(json!({ "data": { "tutorials": tutorials, "safe_area_var": "" } })))
}
