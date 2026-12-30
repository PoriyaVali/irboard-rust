use crate::{
    models::Node,
    services::{access, auth_api, protocols, settings},
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{model::update, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct NodeQuery {
    node_id: u64,
    node_type: Option<String>,
    token: Option<String>,
}

async fn authorize(q: NodeQuery, headers: &HeaderMap) -> laravel::Result<protocols::FullNode> {
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer ").or(Some(h)))
        .or(q.token.as_deref())
        .ok_or_else(|| laravel::abort(403))?;
    let node_type = q.node_type.as_deref().unwrap_or("v2node");
    protocols::authorize_node(q.node_id, node_type, token).await
}

fn cached(data: Value, headers: &HeaderMap) -> Response {
    let tag = format!("\"{}\"", access::hash(&data.to_string()));
    let res = if headers.get("if-none-match").is_some_and(|v| v == tag.as_str()) {
        Response::new("").with_status(304)
    } else {
        Response::new(Json(data))
    };
    res.with_header("ETag", tag)
        .with_header("Cache-Control", "private, no-cache")
}

pub async fn config(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap) -> laravel::Result<Response> {
    let full = authorize(q, &headers).await?;
    let payload = protocols::build_uniproxy_config(&full).await?;
    Ok(cached(payload, &headers))
}

pub async fn users(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap) -> laravel::Result<Response> {
    let full = authorize(q, &headers).await?;
    let now = laravel::now().timestamp().as_second();
    let list = protocols::eligible_users_for_node(&full).await?;
    if full.node.seen + 30 < now
        && let Some(mut node) = Node::find(full.node.id).await?
    {
        update!(node { seen: now }).await?;
    }
    let ip = auth_api::client_ip(&headers);
    if !ip.is_empty()
        && full.extra.as_ref().is_none_or(|e| e.reporter_ip != ip)
        && let Some(mut ex) =
            crate::models::NodeExtra::first_where(crate::models::NodeExtra::node_id.eq(full.node.id)).await?
    {
        update!(ex { reporter_ip: &ip }).await?;
    }
    Ok(cached(json!({ "users": list }), &headers))
}

pub async fn push(
    UrlQuery(q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    axum::Json(data): axum::Json<BTreeMap<u64, [i64; 2]>>,
) -> laravel::Result<Json<Value>> {
    let full = authorize(q, &headers).await?;
    let rid = headers
        .get("x-report-id")
        .map(|v| v.to_str().map_err(|_| laravel::abort(422)))
        .transpose()?;
    protocols::record_node_push(&full, rid, &data).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn status(
    UrlQuery(q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    axum::Json(payload): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let full = authorize(q, &headers).await?;
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok());
    let ip = auth_api::client_ip(&headers);
    protocols::record_node_status(full.node.id, &payload, ua, &ip).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn alive(
    UrlQuery(q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    axum::Json(data): axum::Json<BTreeMap<u64, Vec<String>>>,
) -> laravel::Result<Json<Value>> {
    let full = authorize(q, &headers).await?;
    protocols::record_node_alive(full.node.id, &data).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn alivelist(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let _full = authorize(q, &headers).await?;
    let map = protocols::alive_list().await?;
    Ok(Json(json!({ "alive": map })))
}

#[derive(Deserialize)]
pub struct FeedQuery {
    token: String,
    flag: Option<String>,
}

pub async fn subscribe(UrlQuery(query): UrlQuery<FeedQuery>, headers: HeaderMap) -> laravel::Result<Response> {
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok());
    protocols::render_subscription(&query.token, query.flag.as_deref(), ua).await
}

pub async fn app_version() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({
        "data": {
            "windows_version": settings::get_or("windows_version", "1.0.0").await?,
            "windows_download_url": settings::get("windows_download_url").await?,
            "macos_version": settings::get_or("macos_version", "1.0.0").await?,
            "macos_download_url": settings::get("macos_download_url").await?,
            "android_version": settings::get_or("android_version", "1.0.0").await?,
            "android_download_url": settings::get("android_download_url").await?,
        }
    })))
}
