use crate::{
    models::{Node, Subscription, TrafficLog, TrafficReport},
    services::access,
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{
    db,
    model::{create, update},
    prelude::*,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub struct NodeQuery {
    node_id: u64,
    node_type: String,
    token: Option<String>,
}

async fn authorize(q: NodeQuery, headers: &HeaderMap) -> laravel::Result<Node> {
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .or(q.token.as_deref())
        .ok_or_else(|| laravel::abort(403))?;
    let digest = access::hash(token);
    let node = Node::query()
        .filter(
            Node::id.eq(q.node_id)
                & Node::protocol.eq(q.node_type.to_ascii_lowercase())
                & Node::enabled.eq(true)
                & Node::secret_hash.eq(digest),
        )
        .first()
        .await?;
    node.ok_or_else(|| laravel::abort(403))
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
    let n = authorize(q, &headers).await?;
    let mut payload = json!({"host":n.host,"network":"tcp","networkSettings":{},"server_port":n.port,"base_config":{"push_interval":60,"pull_interval":60,"node_report_min_traffic":0,"device_online_min_traffic":0}});
    if n.protocol == "trojan" {
        payload["server_name"] = json!(n.host);
    } else {
        payload["tls"] = json!(1);
    }
    if n.protocol == "vless" {
        payload["tls_settings"] = json!({"server_name":n.host});
        payload["encryption"] = json!("none");
        payload["flow"] = json!("");
    }
    Ok(cached(payload, &headers))
}

pub async fn users(UrlQuery(q): UrlQuery<NodeQuery>, headers: HeaderMap) -> laravel::Result<Response> {
    let mut node = authorize(q, &headers).await?;
    let now = laravel::now().timestamp().as_second();
    let plan = node.plan_id;
    let rows=db::query!("SELECT s.user_id AS id, k.uuid FROM subscriptions s JOIN access_keys k ON k.user_id=s.user_id WHERE s.plan_id={plan} AND s.expires>{now} AND s.used_bytes<s.quota_bytes ORDER BY s.user_id").select().await?;
    let mut list = Vec::new();
    for row in rows {
        let id: i64 = row.try_get("id")?;
        let uuid: String = row.try_get("uuid")?;
        list.push(json!({"id":id,"uuid":uuid}));
    }
    if node.seen + 30 < now {
        update!(node { seen: now }).await?;
    }
    Ok(cached(json!({"users":list}), &headers))
}

pub async fn push(
    UrlQuery(q): UrlQuery<NodeQuery>,
    headers: HeaderMap,
    axum::Json(data): axum::Json<BTreeMap<u64, [i64; 2]>>,
) -> laravel::Result<Json<Value>> {
    let node = authorize(q, &headers).await?;
    let rid = headers
        .get("x-report-id")
        .map(|v| v.to_str().map_err(|_| laravel::abort(422)))
        .transpose()?;
    let now = laravel::now().timestamp().as_second();
    let day = now - now % 86400;
    let node_id = node.id;
    db::transaction(async |_| {
        if let Some(key) = rid {
            laravel::abort_unless(
                (8..=64).contains(&key.len())
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                422,
            )?;
            let receipt = format!("{node_id}:{key}");
            let digest = access::hash(&json!(data).to_string());
            if let Some(old) = TrafficReport::first_where(TrafficReport::receipt.eq(&receipt)).await? {
                laravel::abort_unless(digest == old.digest, 409)?;
                return Ok(());
            }
            create!(TrafficReport {
                node_id,
                receipt: &receipt,
                digest: &digest
            })
            .await?;
        }
        for (&uid, &[up, down]) in &data {
            laravel::abort_if(uid == 0 || up < 0 || down < 0, 422)?;
            let bytes = up.checked_add(down).ok_or_else(|| laravel::abort(422))?;
            let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(uid)).await? else {
                continue;
            };
            if sub.plan_id != node.plan_id || !access::active(&sub) || bytes == 0 {
                continue;
            }
            let used = sub.used_bytes.checked_add(bytes).ok_or_else(|| laravel::abort(422))?;
            let uploaded = sub.uploaded + up;
            update!(sub {
                used_bytes: used,
                uploaded: uploaded
            })
            .await?;
            let log = TrafficLog::query()
                .filter(TrafficLog::node_id.eq(node_id) & TrafficLog::user_id.eq(uid) & TrafficLog::day.eq(day))
                .first()
                .await?;
            if let Some(mut row) = log {
                let u = row.uploaded.checked_add(up).ok_or_else(|| laravel::abort(422))?;
                let d = row.downloaded.checked_add(down).ok_or_else(|| laravel::abort(422))?;
                update!(row {
                    uploaded: u,
                    downloaded: d
                })
                .await?;
            } else {
                create!(TrafficLog {
                    user_id: uid,
                    node_id,
                    day,
                    uploaded: up,
                    downloaded: down
                })
                .await?;
            }
        }
        Ok(())
    })
    .await?;
    Ok(Json(json!({"data":true})))
}

#[derive(Deserialize)]
pub struct FeedQuery {
    token: String,
    flag: Option<String>,
}

pub async fn subscribe(UrlQuery(query): UrlQuery<FeedQuery>) -> laravel::Result<Response> {
    access::feed(query.token, query.flag.as_deref() == Some("raw")).await
}
