use crate::{
    models::Node,
    services::{auth_api, nodes::devices, protocols, settings},
};
use axum::{
    body::Bytes,
    extract::Query as UrlQuery,
    http::{HeaderMap, Uri},
};
use laravel::{model::update, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct NodeQuery {
    #[serde(default)]
    node_id: u64,
    local_port: Option<u16>,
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

fn cached_bytes(body: Vec<u8>, mime: &str, digest: &[u8], headers: &HeaderMap) -> Response {
    use sha1::{Digest, Sha1};
    let hash = crate::services::node_crypto::hex_lower(&Sha1::digest(if digest.is_empty() { &body } else { digest }));
    let matched = headers
        .get("if-none-match")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| {
            s.split(',')
                .any(|item| item.trim().trim_start_matches("W/").trim_matches('"') == hash)
        });
    let response = if matched {
        Response::new("").with_status(304)
    } else {
        Response::new(body).with_header("Content-Type", mime)
    };
    response
        .with_header("ETag", format!("\"{hash}\""))
        .with_header("Cache-Control", "private, no-cache")
}

fn cached(data: Value, headers: &HeaderMap) -> Response {
    cached_bytes(data.to_string().into_bytes(), "application/json", &[], headers)
}

impl NodeQuery {
    fn merge(&mut self, body: &[u8]) -> laravel::Result<()> {
        if body.is_empty() {
            return Ok(());
        }
        let input: Value = serde_json::from_slice(body).map_err(|_| laravel::abort(400))?;
        if let Some(id) = input.get("node_id") {
            self.node_id = protocols::val_to_u64(id).unwrap_or(0);
        }
        if let Some(port) = input.get("local_port") {
            self.local_port = protocols::val_to_u64(port).and_then(|v| v.try_into().ok());
        }
        if let Some(token) = input.get("token") {
            self.token = token.as_str().map(str::to_owned);
        }
        if let Some(kind) = input.get("node_type") {
            self.node_type = kind.as_str().map(str::to_owned);
        }
        Ok(())
    }

    async fn token_error(&self) -> laravel::Result<Option<&'static str>> {
        let token = self.token.as_deref().unwrap_or_default();
        if token.is_empty() || token == "0" {
            return Ok(Some("token is null"));
        }
        let stored = settings::get("server_token").await?.unwrap_or_default();
        Ok((!auth_api::constant_time_eq(stored.as_bytes(), token.as_bytes())).then_some("token is error"))
    }

    async fn find_node(&self, protocol: &str) -> laravel::Result<Option<protocols::FullNode>> {
        let Some(node) = Node::find(self.node_id).await? else {
            return Ok(None);
        };
        if protocols::normalize_protocol(&node.protocol) != protocol {
            return Ok(None);
        }
        use crate::models::NodeExtra;
        let extra = NodeExtra::first_where(NodeExtra::node_id.eq(node.id)).await?;
        Ok(Some(protocols::FullNode { node, extra }))
    }
}

pub async fn v2_config(
    UrlQuery(mut q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> laravel::Result<Response> {
    q.merge(&body)?;
    let fail = |message: &str| Response::new(Json(json!({"status":"fail","message":message})));
    if let Some(error) = q.token_error().await? {
        return Ok(fail(error));
    }
    let Some(full) = q.find_node("v2node").await? else {
        return Ok(fail("server is not exist"));
    };
    Ok(cached(protocols::build_v2node_config(&full).await?, &headers))
}

pub async fn legacy(
    uri: Uri,
    UrlQuery(mut q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> laravel::Result<Response> {
    let mut parts = uri.path().rsplit('/');
    let action = parts.next().unwrap_or_default();
    let proto = match parts.next() {
        Some("Deepbwork" | "deepbwork") => "vmess",
        Some("TrojanTidalab" | "trojanTidalab") => "trojan",
        Some("ShadowsocksTidalab" | "shadowsocksTidalab") => "shadowsocks",
        _ => return Err(laravel::abort(404)),
    };
    if action != "submit" {
        q.merge(&body)?;
    }
    if let Some(error) = q.token_error().await? {
        return Err(laravel::abort_with(500, error));
    }
    let Some(full) = q.find_node(proto).await? else {
        if action == "submit" {
            return Ok(Response::new(Json(json!({"ret":0,"msg":"server is not found"}))));
        }
        return Err(laravel::abort_with(500, "fail"));
    };
    match action {
        "config" => {
            let port = q
                .local_port
                .filter(|p| *p != 0)
                .ok_or_else(|| laravel::abort_with(500, "پارامتر نادرست است"))?;
            Ok(Response::new(Json(protocols::legacy_config(&full, port).await?)))
        }
        "submit" => {
            let items: Value = serde_json::from_slice(&body).map_err(|_| laravel::abort(400))?;
            let mut data = BTreeMap::new();
            let rows: Vec<_> = match items {
                Value::Array(rows) => rows,
                Value::Object(map) => map.into_values().collect(),
                _ => return Err(laravel::abort(422)),
            };
            for row in rows {
                let integer = |key: &str| {
                    match &row[key] {
                        Value::String(s) => s.parse::<i64>().ok(),
                        v => v.as_i64(),
                    }
                    .ok_or_else(|| laravel::abort(422))
                };
                let uid = u64::try_from(integer("user_id")?).map_err(|_| laravel::abort(422))?;
                data.insert(uid, [integer("u")?, integer("d")?]);
            }
            protocols::record_node_push(&full, None, &data).await?;
            Ok(Response::new(Json(json!({"ret":1,"msg":"ok"}))))
        }
        "user" => {
            let mut list = protocols::eligible_users_for_node(&full).await?;
            for user in &mut list {
                let uuid = user["uuid"].take();
                user.as_object_mut().unwrap().remove("uuid");
                match proto {
                    "vmess" => {
                        user["v2ray_user"] = json!({"uuid":uuid,"email":format!("{}@v2board.user",uuid.as_str().unwrap_or_default()),"alter_id":0,"level":0})
                    }
                    "trojan" => user["trojan_user"] = json!({"password":uuid}),
                    _ => {
                        *user = json!({"id":user["id"],"port":full.effective_server_port(),"cipher":full.extra.as_ref().map(|e| &e.cipher),"secret":uuid})
                    }
                }
            }
            let now = laravel::now().timestamp().as_second();
            let mut node = full.node;
            if node.seen + 30 < now {
                update!(node { seen: now }).await?;
            }
            let mut payload = json!({"data":list});
            if proto != "shadowsocks" {
                payload["msg"] = json!("ok");
            }
            Ok(cached_bytes(
                payload.to_string().into_bytes(),
                "application/json",
                payload["data"].to_string().as_bytes(),
                &headers,
            ))
        }
        _ => Err(laravel::abort(404)),
    }
}

pub async fn config(
    UrlQuery(mut q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> laravel::Result<Response> {
    q.merge(&body)?;
    let full = authorize(q, &headers).await?;
    if protocols::MIHOMO_PROTOCOLS.contains(&protocols::normalize_protocol(&full.node.protocol).as_str()) {
        if full.extra.as_ref().and_then(|e| e.parent_id).is_some_and(|id| id > 0) {
            return Ok(Response::new(Json(
                json!({"code":"node_has_parent","message":"برای نود دارای والد، V2bX را به شناسهٔ نود اصلی متصل کنید."}),
            ))
            .with_status(409));
        }
        if !full
            .protocol_settings()
            .get("managed")
            .and_then(protocols::val_to_bool)
            .unwrap_or(false)
        {
            return Ok(Response::new(Json(json!({"code":"node_unmanaged","message":"این نود در حالت سرویس خارجی است یا هنوز ورودی سرور چندکاربره ندارد."}))).with_status(501));
        }
    }
    let payload = protocols::build_uniproxy_config(&full).await?;
    Ok(cached(payload, &headers))
}

pub async fn users(UrlQuery(mut q): UrlQuery<NodeQuery>, headers: HeaderMap, body: Bytes) -> laravel::Result<Response> {
    q.merge(&body)?;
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
    let payload = json!({ "users": list });
    if headers
        .get("x-response-format")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.contains("msgpack"))
    {
        let bytes = rmp_serde::to_vec_named(&payload).map_err(|_| laravel::abort(500))?;
        return Ok(cached_bytes(bytes, "application/x-msgpack", &[], &headers));
    }
    Ok(cached(payload, &headers))
}

pub async fn push(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap, body: Bytes) -> laravel::Result<Json<Value>> {
    let full = authorize(q, &headers).await?;
    let data: BTreeMap<u64, [i64; 2]> =
        match serde_json::from_slice::<Value>(&body).map_err(|_| laravel::abort_with(400, "Invalid traffic JSON"))? {
            Value::Array(rows) if rows.is_empty() => BTreeMap::new(),
            input => serde_json::from_value(input).map_err(|_| laravel::abort(422))?,
        };
    let rid = headers.get("x-report-id").and_then(|v| v.to_str().ok()).filter(|id| {
        (8..=64).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    });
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

/// The accounts of a report with the addresses of each. What is not one is left out.
fn device_report(body: &[u8]) -> laravel::Result<BTreeMap<u64, Vec<String>>> {
    let report = match serde_json::from_slice(body) {
        Ok(Value::Object(report)) => report,
        Ok(Value::Array(_) | Value::Null) => return Ok(BTreeMap::new()),
        Err(_) if body.is_empty() => return Ok(BTreeMap::new()),
        _ => return Err(laravel::abort_with(400, "Invalid online data format")),
    };
    let text = |address: Value| match address {
        Value::String(address) => address,
        other => other.to_string(),
    };
    Ok(report
        .into_iter()
        .filter_map(|(id, addresses)| {
            let id = id.parse::<u64>().ok().filter(|id| *id > 0)?;
            let Value::Array(addresses) = addresses else {
                return None;
            };
            Some((id, addresses.into_iter().map(text).collect()))
        })
        .collect())
}

pub async fn alive(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap, body: Bytes) -> laravel::Result<Json<Value>> {
    let full = authorize(q, &headers).await?;
    devices::record(full.node.id, &device_report(&body)?).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn alivelist(
    UrlQuery(mut q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> laravel::Result<Json<Value>> {
    q.merge(&body)?;
    let _full = authorize(q, &headers).await?;
    Ok(Json(json!({ "alive": devices::counts().await? })))
}

#[derive(Deserialize)]
pub struct FeedQuery {
    #[serde(default)]
    token: String,
    flag: Option<String>,
}

pub async fn subscribe(UrlQuery(query): UrlQuery<FeedQuery>, headers: HeaderMap) -> laravel::Result<Response> {
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok());
    let token = crate::services::subscription_links::resolve(&query.token).await?;
    protocols::render_subscription(&token, query.flag.as_deref(), ua).await
}

async fn app_key(query: &FeedQuery) -> laravel::Result<crate::models::AccessKey> {
    let token = crate::services::subscription_links::resolve(&query.token).await?;
    crate::models::AccessKey::first_where(crate::models::AccessKey::token.eq(token))
        .await?
        .ok_or_else(|| laravel::abort(403))
}

pub async fn app_config(UrlQuery(query): UrlQuery<FeedQuery>) -> laravel::Result<Response> {
    let key = app_key(&query).await?;
    protocols::render_app_config(&key).await
}

pub async fn app_version(UrlQuery(query): UrlQuery<FeedQuery>, headers: HeaderMap) -> laravel::Result<Json<Value>> {
    app_key(&query).await?;
    let ua = headers
        .get("user-agent")
        .and_then(|s| s.to_str().ok())
        .unwrap_or_default();
    if ua.contains("tidalab/4.0.0") || ua.contains("tunnelab/4.0.0") {
        let platform = if ua.contains("Win64") { "windows" } else { "macos" };
        return Ok(Json(json!({"data":{
            "version":settings::get(&format!("{platform}_version")).await?,
            "download_url":settings::get(&format!("{platform}_download_url")).await?,
        }})));
    }
    Ok(Json(json!({"data":{
        "windows_version":settings::get("windows_version").await?,
        "windows_download_url":settings::get("windows_download_url").await?,
        "macos_version":settings::get("macos_version").await?,
        "macos_download_url":settings::get("macos_download_url").await?,
        "android_version":settings::get("android_version").await?,
        "android_download_url":settings::get("android_download_url").await?,
    }})))
}
