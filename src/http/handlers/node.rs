use crate::{
    http::middleware::audit_log::Agreed,
    services::{
        auth_api,
        nodes::{
            config, devices,
            identity::{self, Unknown},
            traffic, users,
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
use laravel::{db, http::IntoResponse, prelude::*};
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

impl From<traffic::Invalid> for NodeError {
    fn from((field, words): traffic::Invalid) -> Self {
        Self::Told(
            422,
            json!({"message": "The given data was invalid.", "errors": {(field): [words]}}),
        )
    }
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

/// Note when a node last asked for its users, and from where.
async fn heard(full: &FullNode, headers: &HeaderMap) -> laravel::Result<()> {
    let (node, now) = (full.node.id, laravel::now().timestamp().as_second());
    if full.node.seen + 30 < now {
        db::query!("UPDATE nodes SET seen = {now} WHERE id = {node}")
            .update()
            .await?;
    }
    let ip = auth_api::client_ip(headers);
    if !ip.is_empty() && full.extra.as_ref().is_some_and(|extra| extra.reporter_ip != ip) {
        db::query!("UPDATE node_extras SET reporter_ip = {ip} WHERE node_id = {node}")
            .update()
            .await?;
    }
    Ok(())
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
        Ok(full) => Ok(cached(config::v2node(&full).await?, &headers)),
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
            let rows: Vec<_> = match items {
                Value::Array(rows) => rows,
                Value::Object(map) => map.into_values().collect(),
                _ => return Err(laravel::abort(422).into()),
            };
            let integer = |value: &Value| match value {
                Value::String(text) => text.parse().ok().map(|number: i64| json!(number)),
                other => Some(other.clone()),
            };
            let report: serde_json::Map<_, _> = rows
                .iter()
                .map(|row| {
                    let id = integer(&row["user_id"]).unwrap_or_default().to_string();
                    (id, json!([integer(&row["u"]), integer(&row["d"])]))
                })
                .collect();
            traffic::record(&full, None, &traffic::read(&report.into(), full.rate())?).await?;
            Ok(Response::new(Json(json!({"ret":1,"msg":"ok"}))))
        }
        "user" => {
            heard(&full, &headers).await?;
            let list: Vec<Value> = users::of(&full)
                .await?
                .accounts
                .iter()
                .map(|account| {
                    let (id, uuid) = (account.id, &account.uuid);
                    match proto {
                        "vmess" => json!({"id": id, "v2ray_user": {
                            "uuid": uuid, "email": format!("{uuid}@v2board.user"), "alter_id": 0, "level": 0,
                        }}),
                        "trojan" => json!({"id": id, "trojan_user": {"password": uuid}}),
                        _ => json!({
                            "id": id, "port": full.effective_server_port(), "secret": uuid,
                            "cipher": full.extra.as_ref().map(|extra| &extra.cipher),
                        }),
                    }
                })
                .collect();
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
    match config::of(&full).await? {
        Ok(config) => Ok(cached(config, &headers)),
        Err(declined) => Err(NodeError::Told(declined.status, declined.words)),
    }
}

/// The accounts that may use the node, all of them or only what changed since the list it has.
pub async fn users(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.with(&body).node(&headers).await?;
    heard(&full, &headers).await?;
    let list = users::of(&full).await?;
    let header = |name: &str| {
        let value = headers.get(name).and_then(|value| value.to_str().ok());
        value.unwrap_or_default()
    };
    let known = header("if-none-match");
    let response = if known.contains(&list.hash) {
        Response::new("").with_status(304)
    } else if !header("x-response-format").contains("msgpack") {
        Response::new(list.json()).with_header("Content-Type", "application/json")
    } else {
        let base = known.trim_start_matches("W/").trim_matches('"');
        let changes = match header("x-user-delta") {
            "1" => list.changes_since(base),
            _ => None,
        };
        match changes {
            Some(changes) => Response::new(changes).with_header("X-User-Delta", "1"),
            None => Response::new(list.msgpack()),
        }
        .with_header("Content-Type", "application/x-msgpack")
    };
    Ok(response
        .with_header("ETag", format!("\"{}\"", list.hash))
        .with_header("Cache-Control", "private, no-cache"))
}

pub async fn push(UrlQuery(asked): UrlQuery<Asked>, headers: HeaderMap, body: Bytes) -> Answer {
    let full = asked.node(&headers).await?;
    let sent = serde_json::from_slice(&body).map_err(|_| told(400, "Invalid traffic JSON"))?;
    let report = traffic::read(&sent, full.rate())?;
    // What a report is called, if the node gives it a name that will do.
    let name = headers.get("x-report-id").and_then(|v| v.to_str().ok()).filter(|id| {
        (8..=64).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    });
    traffic::record(&full, name, &report).await?;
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
