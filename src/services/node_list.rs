//! The nodes a customer sees in the app and on the website, with what PHP Irboard's
//! `ServerService::getAvailableServers` says about each.

use crate::{
    models::{AccessKey, Subscription, UserProfile},
    services::{
        profiles::{
            outbound::{self, Customer},
            php::{self, Row, Set},
            servers,
        },
        protocols::{self, FullNode},
    },
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{collections::HashMap, fmt::Write};

/// A node that has not asked for anything this long is offline.
const SILENT: i64 = 300;

/// Nodes and the tag under which an app keeps them: it changes with any of them.
pub struct NodeList {
    pub nodes: Vec<Value>,
    pub tag: String,
}

fn hex_of_sha1(text: &str) -> String {
    Sha1::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// What the account reaches now. An account that is banned, past its end or without traffic has
/// nothing; one that has used its traffic up still sees the nodes.
pub async fn of(key: &AccessKey, profile: &UserProfile) -> laravel::Result<NodeList> {
    let now = laravel::now().timestamp().as_second();
    let subscription = Subscription::first_where(Subscription::user_id.eq(key.user_id))
        .await?
        .filter(|sub| !profile.banned && sub.quota_bytes != 0 && (sub.expires == 0 || sub.expires > now));
    let mut nodes = Vec::new();
    if let Some(subscription) = subscription {
        let customer = Customer {
            id: key.user_id,
            uuid: &key.uuid,
        };
        let rows = servers::of_customer(customer, &subscription).await?;
        let all: HashMap<u64, FullNode> = protocols::load_full_nodes()
            .await?
            .into_iter()
            .map(|node| (node.node.id, node))
            .collect();
        nodes = rows
            .into_iter()
            .filter_map(|row| {
                let node = all.get(&row.get("id")?.as_u64()?)?;
                let parent = node.extra.as_ref().and_then(|extra| extra.parent_id);
                // A relay has no program of its own: the node it leads to is the one that answers.
                let served = parent.and_then(|id| all.get(&(id as u64))).unwrap_or(node);
                Some(Value::Object(shown(row, node, served.node.seen, now)))
            })
            .collect();
    }
    let keys: Vec<&Value> = nodes.iter().map(|node| &node["cache_key"]).collect();
    Ok(NodeList {
        tag: hex_of_sha1(&json!(keys).to_string()),
        nodes,
    })
}

fn shown(mut row: Row, node: &FullNode, seen: i64, now: i64) -> Row {
    let kind = php::text_of(&row, &["type"]);
    let proxy = row.get("mihomo").map(|proxy| hex_of_sha1(&proxy.to_string()));
    let managed = proxy.is_none()
        || node
            .protocol_settings()
            .as_object()
            .is_some_and(|settings| outbound::is_managed(&kind, settings));
    let texts = |ids: Vec<u64>| json!(ids.iter().map(u64::to_string).collect::<Vec<_>>());
    row.set("group_id", texts(node.group_ids()));
    row.set("route_id", texts(node.route_ids()));
    row.set("rate", node.extra.as_ref().map_or("1", |extra| extra.rate.as_str()));
    row.set("show", 1);
    row.set("last_check_at", Some(seen).filter(|seen| managed && *seen > 0));
    // Nobody hears from a service outside.
    let online = managed.then(|| i32::from(seen > 0 && now - seen <= SILENT));
    row.set("is_online", online);
    let mut cache_key = format!(
        "{kind}-{}-{}-{}",
        node.node.id,
        node.node.updated_at.as_second(),
        online.map(|online| online.to_string()).unwrap_or_default()
    );
    if let Some(proxy) = proxy {
        row.set("managed", managed);
        if !managed {
            row.set("server_port", Value::Null);
        }
        let _ = write!(cache_key, "-{proxy}");
    }
    row.set("cache_key", cache_key);
    row
}
