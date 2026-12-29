use crate::models::{AccessKey, Node, Subscription};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    model::{create, update},
    prelude::*,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
pub fn hash(value: &str) -> String {
    base64::prelude::BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}

pub async fn issue(uid: u64, rotate: bool) -> laravel::Result<()> {
    let token = secret();
    let uuid = Uuid::new_v4().to_string();
    if let Some(mut key) = AccessKey::first_where(AccessKey::user_id.eq(uid)).await? {
        if rotate {
            update!(key {
                token: &token,
                uuid: &uuid
            })
            .await?;
        }
    } else {
        create!(AccessKey {
            user_id: uid,
            token: &token,
            uuid: &uuid
        })
        .await?;
    }
    Ok(())
}

pub fn active(sub: &Subscription) -> bool {
    sub.expires > laravel::now().timestamp().as_second() && sub.used_bytes < sub.quota_bytes
}

fn line(node: &Node, uuid: &str) -> String {
    let label = utf8_percent_encode(&node.name, NON_ALPHANUMERIC);
    let host = &node.host;
    let port = node.port;
    match node.protocol.as_str(){
        "vmess"=>format!("vmess://{}",BASE64_STANDARD.encode(json!({"v":"2","ps":node.name,"add":host,"port":port.to_string(),"id":uuid,"aid":"0","scy":"auto","net":"tcp","type":"none","host":"","path":"","tls":"tls","sni":host}).to_string())),
        "vless"=>format!("vless://{uuid}@{host}:{port}?encryption=none&security=tls&type=tcp&sni={host}#{label}"),
        _=>format!("trojan://{uuid}@{host}:{port}?security=tls&type=tcp&sni={host}#{label}"),
    }
}

pub async fn feed(token: String, raw: bool) -> laravel::Result<Response> {
    let key = AccessKey::query()
        .filter(AccessKey::token.eq(token))
        .first_or_fail()
        .await?;
    let sub = Subscription::query()
        .filter(Subscription::user_id.eq(key.user_id))
        .first_or_fail()
        .await?;
    laravel::abort_unless(active(&sub), 403)?;
    let nodes = Node::query()
        .filter(Node::plan_id.eq(sub.plan_id) & Node::enabled.eq(true))
        .order_by(Node::id.asc())
        .get()
        .await?;
    laravel::abort_if(nodes.is_empty(), 404)?;
    let data = nodes
        .iter()
        .map(|node| line(node, &key.uuid))
        .collect::<Vec<_>>()
        .join("\n");
    let body = if raw { data } else { BASE64_STANDARD.encode(data) };
    Ok(Response::new(body)
        .with_header("Cache-Control", "private, no-store")
        .with_header(
            "Subscription-Userinfo",
            format!(
                "upload={}; download={}; total={}; expire={}",
                sub.uploaded,
                sub.used_bytes - sub.uploaded,
                sub.quota_bytes,
                sub.expires
            ),
        ))
}
