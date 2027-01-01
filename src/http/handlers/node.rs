use crate::{
    http::middleware::audit_log::Agreed,
    models::Node,
    services::{
        auth_api,
        nodes::{
            devices,
            identity::{self, Unknown},
        },
        protocols::{self, FullNode},
        settings,
    },
};
use axum::{
    body::Bytes,
    extract::Query as UrlQuery,
    http::{HeaderMap, Uri},
};
use laravel::{http::IntoResponse, model::update, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What keeps a node from its answer.
pub enum NodeError {
    /// Words and a status the programs on the nodes know from PHP Irboard.
    Told(u16, Value),
    Failed(laravel::Error),
}

type Answer = Result<Response, NodeError>;

fn told(status: u16, message: &str) -> NodeError {
    NodeError::Told(status, json!({"message": message}))
}

impl From<laravel::Error> for NodeError {
    fn from(error: laravel::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<Unknown> for NodeError {
    fn from(unknown: Unknown) -> Self {
        told(500, unknown.text())
    }
}

impl IntoResponse for NodeError {
    fn into_response(self) -> Response {
        match self {
            Self::Failed(error) => error.into_response(),
            Self::Told(status, words) => {
                let mut response = Response::new(Json(words)).with_status(status);
                response.extensions_mut().insert(Agreed);
                response
            }
        }
    }
}

/// What a request says about the node that sends it: its number, its kind and the token.
#[derive(Deserialize)]
#[serde(transparent)]
pub struct Asked(BTreeMap<String, String>);

impl Asked {
    /// A body of fields may say so too, and goes before the query.
    fn with(mut self, body: &[u8]) -> Self {
        if let Ok(Value::Object(fields)) = serde_json::from_slice(body) {
            self.0
                .extend(fields.into_iter().filter_map(|(name, value)| match value {
                    Value::String(text) => Some((name, text)),
                    Value::Number(number) => Some((name, number.to_string())),
                    _ => None,
                }));
        }
        self
    }

    fn text(&self, name: &str) -> &str {
        self.0.get(name).map(String::as_str).unwrap_or_default()
    }

    /// 0 for everything that is no number.
    fn number(&self, name: &str) -> u64 {
        self.text(name).trim().parse().unwrap_or(0)
    }

    async fn node(&self, headers: &HeaderMap) -> Result<FullNode, NodeError> {
        let token = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(|value| value.strip_prefix("Bearer ").unwrap_or(value))
            .unwrap_or_else(|| self.text("token"));
        Ok(identity::asking(self.text("node_type"), self.number("node_id"), token).await??)
    }
}

fn done() -> Response {
    Response::new(Json(json!({"data": true})))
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

pub async fn v2_config(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let asked = asked.with(&body);
    match identity::asking("v2node", asked.number("node_id"), asked.text("token")).await? {
        Ok(full) => Ok(cached(protocols::build_v2node_config(&full).await?, &headers)),
        Err(unknown) => Ok(Response::new(Json(
            json!({"status": "fail", "message": unknown.text()}),
        ))),
    }
}

pub async fn legacy(uri: Uri, UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let mut parts = uri.path().rsplit('/');
    let action = parts.next().unwrap_or_default();
    let proto = match parts.next() {
        Some("Deepbwork" | "deepbwork") => "vmess",
        Some("TrojanTidalab" | "trojanTidalab") => "trojan",
        Some("ShadowsocksTidalab" | "shadowsocksTidalab") => "shadowsocks",
        _ => return Err(laravel::abort(404).into()),
    };
    let asked = asked.with(&body);
    let number = asked.number("node_id");
    let local_port = u16::try_from(asked.number("local_port")).unwrap_or(0);
    let full = match identity::asking(proto, number, asked.text("token")).await? {
        Ok(_) | Err(Unknown::NoNode) if action == "config" && (number == 0 || local_port == 0) => {
            return Err(told(500, "پارامتر نادرست است"));
        }
        Ok(full) => full,
        Err(Unknown::NoNode) => {
            return match action {
                "submit" => Ok(Response::new(Json(json!({"ret": 0, "msg": "server is not found"})))),
                "config" => Err(told(500, "节点 یافت نشد")),
                _ => Err(told(500, "fail")),
            };
        }
        Err(unknown) => return Err(unknown.into()),
    };
    match action {
        "config" => Ok(Response::new(Json(protocols::legacy_config(&full, local_port).await?))),
        "submit" => {
            let items: Value = serde_json::from_slice(&body).map_err(|_| laravel::abort(400))?;
            let mut data = BTreeMap::new();
            let rows: Vec<_> = match items {
                Value::Array(rows) => rows,
                Value::Object(map) => map.into_values().collect(),
                _ => return Err(laravel::abort(422).into()),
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
        _ => Err(laravel::abort(404).into()),
    }
}

pub async fn config(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.with(&body).node(&headers).await?;
    if protocols::MIHOMO_PROTOCOLS.contains(&protocols::normalize_protocol(&full.node.protocol).as_str()) {
        if full.extra.as_ref().and_then(|e| e.parent_id).is_some_and(|id| id > 0) {
            return Err(NodeError::Told(
                409,
                json!({"code":"node_has_parent","message":"برای نود دارای والد، V2bX را به شناسهٔ نود اصلی متصل کنید."}),
            ));
        }
        if !full
            .protocol_settings()
            .get("managed")
            .and_then(protocols::val_to_bool)
            .unwrap_or(false)
        {
            return Err(NodeError::Told(
                501,
                json!({"code":"node_unmanaged","message":"این نود در حالت سرویس خارجی است یا هنوز ورودی سرور چندکاربره ندارد."}),
            ));
        }
    }
    let payload = protocols::build_uniproxy_config(&full).await?;
    Ok(cached(payload, &headers))
}

pub async fn users(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.with(&body).node(&headers).await?;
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

pub async fn push(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.node(&headers).await?;
    let data: BTreeMap<u64, [i64; 2]> =
        match serde_json::from_slice::<Value>(&body).map_err(|_| told(400, "Invalid traffic JSON"))? {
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
    Ok(done())
}

pub async fn status(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.node(&headers).await?;
    let load = serde_json::from_slice(&body).unwrap_or_default();
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok());
    let ip = auth_api::client_ip(&headers);
    protocols::record_node_status(full.node.id, &load, ua, &ip).await?;
    Ok(done())
}

/// The accounts of a report with the addresses of each. What is not one is left out.
fn device_report(body: &[u8]) -> BTreeMap<u64, Vec<String>> {
    let Ok(Value::Object(report)) = serde_json::from_slice(body) else {
        return BTreeMap::new();
    };
    let text = |address: Value| match address {
        Value::String(address) => address,
        other => other.to_string(),
    };
    report
        .into_iter()
        .filter_map(|(id, addresses)| {
            let id = id.parse::<u64>().ok().filter(|id| *id > 0)?;
            let Value::Array(addresses) = addresses else {
                return None;
            };
            Some((id, addresses.into_iter().map(text).collect()))
        })
        .collect()
}

pub async fn alive(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.node(&headers).await?;
    devices::record(full.node.id, &device_report(&body)).await?;
    Ok(done())
}

pub async fn alivelist(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    asked.with(&body).node(&headers).await?;
    Ok(Response::new(Json(json!({"alive": devices::counts().await?}))))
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
