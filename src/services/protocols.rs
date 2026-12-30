use crate::models::{
    AccessKey, Node, NodeAliveUser, NodeExtra, PlanExtra, ServerGroup, ServerRoute, StatServer, StatUserDevice,
    Subscription, TrafficLog, TrafficReport, TunnelMap, UserGroup, UserGroupUsage, UserProfile,
};
use crate::services::{access, settings};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use icu_calendar::{Date, cal::Persian};
use laravel::{
    db,
    model::{create, update},
    prelude::*,
    time::Timestamp,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::ToSocketAddrs;
use std::time::Duration;

pub const CORE_PROTOCOLS: &[&str] = &[
    "vless",
    "vmess",
    "trojan",
    "shadowsocks",
    "hysteria",
    "hysteria2",
    "tuic",
    "anytls",
    "v2node",
    "mdns",
    "trusttunnel",
];

pub const MIHOMO_PROTOCOLS: &[&str] = &[
    "ssr",
    "socks5",
    "http",
    "snell",
    "wireguard",
    "shadowquic",
    "gostrelay",
    "ssh",
    "mieru",
    "sudoku",
    "masque",
    "openvpn",
    "tailscale",
    "zerotier",
    "easytier",
];

pub const BYTES_PER_GB: i64 = 1_073_741_824;

pub fn normalize_protocol(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "v2ray" => "vmess".into(),
        "ss" => "shadowsocks".into(),
        other => other.to_owned(),
    }
}

pub fn is_supported_protocol(proto: &str) -> bool {
    let p = normalize_protocol(proto);
    CORE_PROTOCOLS.contains(&p.as_str()) || MIHOMO_PROTOCOLS.contains(&p.as_str())
}

pub fn protocol_catalog() -> Value {
    let mut items = Vec::new();
    for &p in CORE_PROTOCOLS {
        items.push(json!({
            "type": p,
            "category": "core",
            "managed": true,
            "label": p.to_uppercase(),
        }));
    }
    for &p in MIHOMO_PROTOCOLS {
        let managed = matches!(p, "http" | "socks5" | "mieru" | "shadowquic" | "sudoku" | "snell");
        let gateway = matches!(
            p,
            "wireguard" | "gostrelay" | "ssh" | "openvpn" | "tailscale" | "zerotier" | "easytier"
        );
        items.push(json!({
            "type": p,
            "category": "mihomo",
            "managed": managed,
            "gateway": gateway,
            "label": p.to_uppercase(),
        }));
    }
    json!(items)
}

#[derive(Debug, Clone)]
pub struct FullNode {
    pub node: Node,
    pub extra: Option<NodeExtra>,
}

impl FullNode {
    pub fn group_ids(&self) -> Vec<u64> {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str::<Vec<Value>>(&e.group_ids).ok())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn route_ids(&self) -> Vec<u64> {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str::<Vec<Value>>(&e.route_ids).ok())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn rate(&self) -> f64 {
        self.extra
            .as_ref()
            .and_then(|e| e.rate.trim().parse::<f64>().ok())
            .filter(|r| *r > 0.0 && r.is_finite())
            .unwrap_or(1.0)
    }

    pub fn network(&self) -> String {
        self.extra
            .as_ref()
            .map(|e| e.network.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "tcp".into())
    }

    pub fn tls(&self) -> i32 {
        self.extra.as_ref().map(|e| e.tls).unwrap_or(1)
    }

    pub fn tls_settings(&self) -> Value {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.tls_settings).ok())
            .unwrap_or_else(|| json!({}))
    }

    pub fn network_settings(&self) -> Value {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.network_settings).ok())
            .unwrap_or_else(|| json!({}))
    }

    pub fn protocol_settings(&self) -> Value {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.protocol_settings).ok())
            .unwrap_or_else(|| json!({}))
    }

    pub fn tags(&self) -> Vec<String> {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.tags).ok())
            .unwrap_or_default()
    }

    pub fn to_admin_json(&self) -> Value {
        let now = laravel::now().timestamp().as_second();
        let online = self.node.seen > 0 && now - self.node.seen <= 300;
        let extra = self.extra.as_ref();
        json!({
            "id": self.node.id,
            "plan_id": self.node.plan_id,
            "name": self.node.name,
            "type": self.node.protocol,
            "protocol": self.node.protocol,
            "host": self.node.host,
            "port": self.node.port,
            "server_port": extra.map(|e| if e.server_port > 0 { e.server_port } else { self.node.port }).unwrap_or(self.node.port),
            "show": extra.map(|e| e.show).unwrap_or(self.node.enabled),
            "enabled": self.node.enabled,
            "group_id": self.group_ids().into_iter().map(|g| g.to_string()).collect::<Vec<_>>(),
            "route_id": self.route_ids().into_iter().map(|r| r.to_string()).collect::<Vec<_>>(),
            "parent_id": extra.and_then(|e| e.parent_id),
            "rate": extra.map(|e| e.rate.clone()).unwrap_or_else(|| "1".into()),
            "tags": self.tags(),
            "network": self.network(),
            "network_settings": self.network_settings(),
            "tls": self.tls(),
            "tls_settings": self.tls_settings(),
            "encryption": extra.map(|e| e.encryption.clone()).unwrap_or_default(),
            "encryption_settings": extra.and_then(|e| serde_json::from_str::<Value>(&e.encryption_settings).ok()).unwrap_or_else(|| json!({})),
            "flow": extra.map(|e| e.flow.clone()).unwrap_or_default(),
            "cipher": extra.map(|e| e.cipher.clone()).unwrap_or_default(),
            "protocol_settings": self.protocol_settings(),
            "sort": extra.map(|e| e.sort).unwrap_or(0),
            "online": extra.map(|e| e.online_count).unwrap_or(0),
            "is_online": i32::from(online),
            "available_status": if !self.node.enabled { 0 } else if online { 2 } else { 1 },
            "last_check_at": self.node.seen,
            "last_push_at": extra.map(|e| e.last_push_at).unwrap_or(0),
            "load_status": extra.and_then(|e| serde_json::from_str::<Value>(&e.load_status).ok()).unwrap_or_else(|| json!(null)),
        })
    }
}

pub async fn load_full_nodes() -> laravel::Result<Vec<FullNode>> {
    let nodes = Node::query().order_by(Node::id.asc()).get().await?;
    let extras = NodeExtra::query().get().await?;
    let mut map: BTreeMap<u64, NodeExtra> = extras.into_iter().map(|e| (e.node_id, e)).collect();
    let mut list: Vec<FullNode> = nodes
        .into_iter()
        .map(|node| {
            let extra = map.remove(&node.id);
            FullNode { node, extra }
        })
        .collect();
    list.sort_by_key(|n| (n.extra.as_ref().map(|e| e.sort).unwrap_or(0), n.node.id));
    Ok(list)
}

pub async fn user_reachable_groups(
    user_id: u64,
    sub: &Subscription,
) -> laravel::Result<(BTreeSet<u64>, BTreeSet<u64>)> {
    let mut base_groups = BTreeSet::new();
    let mut paid_groups = BTreeSet::new();
    if let Some(pe) = PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id)).await?
        && let Some(gid) = pe.group_id
        && gid > 0
    {
        base_groups.insert(gid as u64);
    }
    if let Some(profile) = UserProfile::first_where(UserProfile::user_id.eq(user_id)).await?
        && let Some(gid) = profile.group_id
        && gid > 0
    {
        base_groups.insert(gid as u64);
    }
    let now = laravel::now().timestamp().as_second();
    let balance = crate::services::billing::balance(user_id).await?;
    let sellable: BTreeMap<u64, ServerGroup> = ServerGroup::query()
        .filter(ServerGroup::addon_enabled.eq(true) & ServerGroup::price_per_gb.gt(0_i64))
        .get()
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();
    let grants = UserGroup::query().filter(UserGroup::user_id.eq(user_id)).get().await?;
    for g in grants {
        if let Some(exp) = g.expired_at
            && exp <= now
        {
            continue;
        }
        if !sellable.contains_key(&g.group_id) || !g.is_paid {
            base_groups.insert(g.group_id);
        } else if balance > 0 {
            paid_groups.insert(g.group_id);
        }
    }
    Ok((base_groups, paid_groups))
}

pub async fn available_nodes_for_user(user_id: u64, sub: &Subscription) -> laravel::Result<Vec<FullNode>> {
    let all = load_full_nodes().await?;
    let by_id: BTreeMap<u64, FullNode> = all.iter().map(|n| (n.node.id, n.clone())).collect();
    let (base_groups, paid_groups) = user_reachable_groups(user_id, sub).await?;
    let all_user_groups: BTreeSet<u64> = base_groups.union(&paid_groups).copied().collect();

    let mut result = Vec::new();
    for mut item in all {
        if !item.node.enabled || item.extra.as_ref().is_some_and(|e| !e.show) {
            continue;
        }
        let node_groups = item.group_ids();
        let allowed = if node_groups.is_empty() {
            item.node.plan_id == sub.plan_id
        } else {
            node_groups.iter().any(|g| all_user_groups.contains(g))
        };
        if !allowed {
            continue;
        }
        // Inherit REALITY/encryption parent keys for relay entries
        if let Some(pid) = item.extra.as_ref().and_then(|e| e.parent_id)
            && pid > 0
            && let Some(parent) = by_id.get(&(pid as u64))
            && let Some(ref pextra) = parent.extra
            && let Some(ref mut extra) = item.extra
        {
            if extra.tls == 2 && pextra.tls == 2 {
                let mut child_tls: Value = serde_json::from_str(&extra.tls_settings).unwrap_or_else(|_| json!({}));
                let parent_tls = parent.tls_settings();
                for k in ["public_key", "short_id"] {
                    if let Some(val) = parent_tls.get(k) {
                        child_tls[k] = val.clone();
                    }
                }
                extra.tls_settings = child_tls.to_string();
            }
            if !extra.encryption.is_empty() && extra.encryption == pextra.encryption {
                extra.encryption_settings = pextra.encryption_settings.clone();
            }
        }
        result.push(item);
    }
    Ok(result)
}

pub async fn authorize_node(node_id: u64, node_type: &str, token: &str) -> laravel::Result<FullNode> {
    let proto = normalize_protocol(node_type);
    let node = Node::query()
        .filter(Node::id.eq(node_id) & Node::enabled.eq(true))
        .first()
        .await?
        .ok_or_else(|| laravel::abort(403))?;
    let node_proto = normalize_protocol(&node.protocol);
    let proto_ok = node_proto == proto
        || (node_proto == "hysteria" && proto == "hysteria2")
        || (node_proto == "hysteria2" && proto == "hysteria")
        || node_proto == "v2node";
    if !proto_ok {
        return Err(laravel::abort(403));
    }
    let digest = access::hash(token);
    let per_node_match = crate::services::auth_api::constant_time_eq(node.secret_hash.as_bytes(), digest.as_bytes());
    let global_match = settings::get("server_token")
        .await?
        .filter(|s| !s.is_empty())
        .is_some_and(|s| crate::services::auth_api::constant_time_eq(s.as_bytes(), token.as_bytes()));
    if !per_node_match && !global_match {
        return Err(laravel::abort(403));
    }
    let extra = NodeExtra::first_where(NodeExtra::node_id.eq(node.id)).await?;
    Ok(FullNode { node, extra })
}

pub async fn build_uniproxy_config(full: &FullNode) -> laravel::Result<Value> {
    let pull = settings::get_i64("server_pull_interval", 60).await?;
    let push = settings::get_i64("server_push_interval", 60).await?;
    let min_report = settings::get_i64("server_node_report_min_traffic", 0).await?;
    let min_online = settings::get_i64("server_device_online_min_traffic", 0).await?;
    let server_port = full
        .extra
        .as_ref()
        .map(|e| {
            if e.server_port > 0 {
                e.server_port
            } else {
                full.node.port
            }
        })
        .unwrap_or(full.node.port);
    let mut payload = json!({
        "host": full.node.host,
        "network": full.network(),
        "networkSettings": full.network_settings(),
        "server_port": server_port,
        "base_config": {
            "push_interval": push,
            "pull_interval": pull,
            "node_report_min_traffic": min_report,
            "device_online_min_traffic": min_online,
        }
    });
    let proto = normalize_protocol(&full.node.protocol);
    match proto.as_str() {
        "trojan" => {
            payload["server_name"] = full
                .tls_settings()
                .get("server_name")
                .cloned()
                .unwrap_or_else(|| json!(full.node.host));
        }
        "vless" => {
            payload["tls"] = json!(full.tls());
            let mut tls_s = full.tls_settings();
            if tls_s.get("server_name").is_none() {
                tls_s["server_name"] = json!(full.node.host);
            }
            payload["tls_settings"] = tls_s;
            let enc = full
                .extra
                .as_ref()
                .map(|e| e.encryption.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "none".into());
            payload["encryption"] = json!(enc);
            payload["flow"] = json!(full.extra.as_ref().map(|e| e.flow.clone()).unwrap_or_default());
        }
        "shadowsocks" => {
            payload["cipher"] = json!(
                full.extra
                    .as_ref()
                    .map(|e| e.cipher.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "aes-256-gcm".into())
            );
            payload["obfs"] = full.protocol_settings().get("obfs").cloned().unwrap_or(Value::Null);
            payload["obfs_settings"] = full
                .protocol_settings()
                .get("obfs_settings")
                .cloned()
                .unwrap_or_else(|| json!({}));
        }
        "hysteria" | "hysteria2" => {
            let ps = full.protocol_settings();
            payload["version"] = ps.get("version").cloned().unwrap_or_else(|| json!(2));
            payload["up_mbps"] = ps.get("up_mbps").cloned().unwrap_or_else(|| json!(100));
            payload["down_mbps"] = ps.get("down_mbps").cloned().unwrap_or_else(|| json!(100));
            payload["obfs"] = ps.get("obfs").cloned().unwrap_or(Value::Null);
            payload["obfs_password"] = ps.get("obfs_password").cloned().unwrap_or(Value::Null);
            payload["server_name"] = full
                .tls_settings()
                .get("server_name")
                .cloned()
                .unwrap_or_else(|| json!(full.node.host));
        }
        "tuic" | "anytls" => {
            payload["tls"] = json!(full.tls());
            payload["tls_settings"] = full.tls_settings();
            payload["server_name"] = full
                .tls_settings()
                .get("server_name")
                .cloned()
                .unwrap_or_else(|| json!(full.node.host));
            if proto == "anytls" {
                payload["padding_scheme"] = full
                    .protocol_settings()
                    .get("padding_scheme")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
            }
        }
        "mdns" | "trusttunnel" | "v2node" => {
            payload["protocol"] = json!(proto);
            payload["protocol_settings"] = full.protocol_settings();
            payload["tls"] = json!(full.tls());
            payload["tls_settings"] = full.tls_settings();
        }
        _ => {
            payload["tls"] = json!(full.tls());
            if MIHOMO_PROTOCOLS.contains(&proto.as_str()) {
                payload["protocol"] = json!(proto);
                payload["options"] = full.protocol_settings();
            }
        }
    }
    let route_ids = full.route_ids();
    if !route_ids.is_empty() {
        let mut routes = Vec::new();
        for rid in route_ids {
            if let Some(r) = ServerRoute::find(rid).await? {
                let match_list: Value = serde_json::from_str(&r.match_rules).unwrap_or_else(|_| json!([]));
                routes.push(json!({
                    "id": r.id,
                    "match": match_list,
                    "action": r.action,
                    "action_value": r.action_value,
                }));
            }
        }
        if !routes.is_empty() {
            payload["routes"] = json!(routes);
        }
    }
    Ok(payload)
}

pub async fn eligible_users_for_node(full: &FullNode) -> laravel::Result<Vec<Value>> {
    let now = laravel::now().timestamp().as_second();
    let node_groups: BTreeSet<u64> = full.group_ids().into_iter().collect();
    let subs = Subscription::query()
        .filter(Subscription::expires.gt(now))
        .order_by(Subscription::user_id.asc())
        .get()
        .await?;
    let mut keys: BTreeMap<u64, String> = AccessKey::query()
        .get()
        .await?
        .into_iter()
        .map(|k| (k.user_id, k.uuid))
        .collect();
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();

    let mut out = Vec::new();
    for sub in subs {
        if sub.used_bytes >= sub.quota_bytes {
            continue;
        }
        let Some(uuid) = keys.remove(&sub.user_id) else {
            continue;
        };
        let profile = profiles.get(&sub.user_id);
        if profile.is_some_and(|p| p.banned) {
            continue;
        }
        let allowed = if node_groups.is_empty() {
            sub.plan_id == full.node.plan_id
        } else {
            let (base, paid) = user_reachable_groups(sub.user_id, &sub).await?;
            base.union(&paid).any(|g| node_groups.contains(g))
        };
        if !allowed {
            continue;
        }
        let mut entry = json!({ "id": sub.user_id, "uuid": uuid });
        if let Some(p) = profile {
            if p.speed_limit > 0 {
                entry["speed_limit"] = json!(p.speed_limit);
            }
            if p.device_limit > 0 {
                entry["device_limit"] = json!(p.device_limit);
            }
        }
        out.push(entry);
    }
    Ok(out)
}

pub async fn record_node_push(
    full: &FullNode,
    rid: Option<&str>,
    data: &BTreeMap<u64, [i64; 2]>,
) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let day = now - now % 86400;
    let node_id = full.node.id;
    let rate = full.rate();
    let node_groups = full.group_ids();
    let sellable: BTreeMap<u64, ServerGroup> = ServerGroup::query()
        .filter(ServerGroup::addon_enabled.eq(true) & ServerGroup::price_per_gb.gt(0_i64))
        .get()
        .await?
        .into_iter()
        .map(|g| (g.id, g))
        .collect();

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
                digest: &digest,
            })
            .await?;
        }

        let mut total_up: i64 = 0;
        let mut total_down: i64 = 0;
        for (&uid, &[up, down]) in data {
            laravel::abort_if(uid == 0 || up < 0 || down < 0, 422)?;
            let raw_bytes = up.checked_add(down).ok_or_else(|| laravel::abort(422))?;
            if raw_bytes == 0 {
                continue;
            }
            let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(uid)).await? else {
                continue;
            };
            if !access::active(&sub) {
                continue;
            }
            let (base_groups, paid_groups) = user_reachable_groups(uid, &sub).await?;
            let allowed_plan = node_groups.is_empty() && sub.plan_id == full.node.plan_id;
            let allowed_base = node_groups.iter().any(|g| base_groups.contains(g));
            let chargeable_group = if allowed_plan || allowed_base {
                None
            } else {
                node_groups
                    .iter()
                    .copied()
                    .find(|g| paid_groups.contains(g) && sellable.contains_key(g))
            };
            if !allowed_plan && !allowed_base && chargeable_group.is_none() {
                continue;
            }

            let billed_up = ((up as f64) * rate).round() as i64;
            let billed_down = ((down as f64) * rate).round() as i64;
            let billed_bytes = billed_up.checked_add(billed_down).ok_or_else(|| laravel::abort(422))?;

            if let Some(gid) = chargeable_group {
                let price_per_gb = sellable.get(&gid).map(|g| g.price_per_gb).unwrap_or(0);
                if let Some(mut grant) = UserGroup::query()
                    .filter(UserGroup::user_id.eq(uid) & UserGroup::group_id.eq(gid))
                    .first()
                    .await?
                {
                    let pool = grant.unbilled_bytes.saturating_add(billed_bytes);
                    let cost = ((pool as i128) * (price_per_gb as i128) / (BYTES_PER_GB as i128)) as i64;
                    let consumed = if price_per_gb > 0 && cost > 0 {
                        ((cost as i128) * (BYTES_PER_GB as i128) / (price_per_gb as i128)) as i64
                    } else {
                        0
                    };
                    let remainder = (pool - consumed).max(0);
                    let current_bal = crate::services::billing::balance(uid).await?;
                    let actual_charge = cost.min(current_bal.max(0));
                    if actual_charge > 0 {
                        let ref_id = format!("addon:{gid}:{node_id}:{}", uuid::Uuid::new_v4().simple());
                        create!(crate::models::Posting {
                            user_id: uid,
                            amount: -actual_charge,
                            reference: &ref_id,
                        })
                        .await?;
                    }
                    update!(grant {
                        unbilled_bytes: remainder,
                    })
                    .await?;
                    if let Some(mut usage) = UserGroupUsage::query()
                        .filter(
                            UserGroupUsage::user_id.eq(uid)
                                & UserGroupUsage::group_id.eq(gid)
                                & UserGroupUsage::day.eq(day),
                        )
                        .first()
                        .await?
                    {
                        let nb = usage.bytes.saturating_add(billed_bytes);
                        let nc = usage.charged.saturating_add(actual_charge);
                        update!(usage { bytes: nb, charged: nc }).await?;
                    } else {
                        create!(UserGroupUsage {
                            user_id: uid,
                            group_id: gid,
                            day,
                            bytes: billed_bytes,
                            charged: actual_charge,
                        })
                        .await?;
                    }
                }
            } else {
                let used = sub
                    .used_bytes
                    .checked_add(billed_bytes)
                    .ok_or_else(|| laravel::abort(422))?;
                let uploaded = sub.uploaded.saturating_add(billed_up);
                update!(sub {
                    used_bytes: used,
                    uploaded: uploaded,
                })
                .await?;
            }

            total_up = total_up.saturating_add(billed_up);
            total_down = total_down.saturating_add(billed_down);

            if let Some(mut row) = TrafficLog::query()
                .filter(TrafficLog::node_id.eq(node_id) & TrafficLog::user_id.eq(uid) & TrafficLog::day.eq(day))
                .first()
                .await?
            {
                let u = row.uploaded.checked_add(billed_up).ok_or_else(|| laravel::abort(422))?;
                let d = row
                    .downloaded
                    .checked_add(billed_down)
                    .ok_or_else(|| laravel::abort(422))?;
                update!(row {
                    uploaded: u,
                    downloaded: d,
                })
                .await?;
            } else {
                create!(TrafficLog {
                    user_id: uid,
                    node_id,
                    day,
                    uploaded: billed_up,
                    downloaded: billed_down,
                })
                .await?;
            }
        }

        if total_up > 0 || total_down > 0 {
            if let Some(mut srv) = StatServer::query()
                .filter(StatServer::node_id.eq(node_id) & StatServer::day.eq(day))
                .first()
                .await?
            {
                let u = srv.uploaded.saturating_add(total_up);
                let d = srv.downloaded.saturating_add(total_down);
                update!(srv {
                    uploaded: u,
                    downloaded: d,
                })
                .await?;
            } else {
                create!(StatServer {
                    node_id,
                    protocol: &full.node.protocol,
                    day,
                    uploaded: total_up,
                    downloaded: total_down,
                })
                .await?;
            }
        }

        if let Some(mut extra) = NodeExtra::first_where(NodeExtra::node_id.eq(node_id)).await? {
            update!(extra {
                online_count: data.len() as i32,
                last_push_at: now,
            })
            .await?;
        }
        Ok(())
    })
    .await
}

pub async fn record_node_status(
    node_id: u64,
    payload: &Value,
    ua: Option<&str>,
    reporter_ip: &str,
) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    if let Some(mut node) = Node::find(node_id).await? {
        update!(node { seen: now }).await?;
    }
    let version = ua
        .map(str::trim)
        .and_then(|s| s.strip_prefix("V2bX/"))
        .filter(|v| !v.is_empty() && v.len() <= 32)
        .map(ToOwned::to_owned);
    let load = json!({
        "cpu": payload.get("cpu").and_then(Value::as_f64).unwrap_or(0.0),
        "mem": payload.get("mem").cloned().unwrap_or(Value::Null),
        "swap": payload.get("swap").cloned().unwrap_or(Value::Null),
        "disk": payload.get("disk").cloned().unwrap_or(Value::Null),
        "version": version,
        "node": payload.get("node").cloned().unwrap_or(Value::Null),
        "updated_at": now,
    });
    if let Some(mut extra) = NodeExtra::first_where(NodeExtra::node_id.eq(node_id)).await? {
        update!(extra {
            load_status: &load.to_string(),
            reporter_ip: reporter_ip,
        })
        .await?;
    }
    Ok(())
}

pub async fn record_node_alive(node_id: u64, data: &BTreeMap<u64, Vec<String>>) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let day = now - now % 86400;
    for (&uid, ips) in data {
        if uid == 0 {
            continue;
        }
        let clean: Vec<String> = ips
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .take(64)
            .collect();
        let count = clean.len() as i32;
        let ips_json = serde_json::to_string(&clean).unwrap_or_else(|_| "[]".into());
        if let Some(mut row) = NodeAliveUser::query()
            .filter(NodeAliveUser::node_id.eq(node_id) & NodeAliveUser::user_id.eq(uid))
            .first()
            .await?
        {
            update!(row {
                ips_json: &ips_json,
                alive_count: count,
                updated_at_ts: now,
            })
            .await?;
        } else {
            create!(NodeAliveUser {
                node_id,
                user_id: uid,
                ips_json: &ips_json,
                alive_count: count,
                updated_at_ts: now,
            })
            .await?;
        }

        if let Some(mut stat) = StatUserDevice::query()
            .filter(StatUserDevice::user_id.eq(uid) & StatUserDevice::day.eq(day))
            .first()
            .await?
        {
            let peak = stat.peak.max(count);
            let samples = stat.samples + 1;
            let total = stat.total_count + i64::from(count);
            update!(stat {
                peak: peak,
                samples: samples,
                total_count: total,
            })
            .await?;
        } else {
            create!(StatUserDevice {
                user_id: uid,
                day,
                peak: count,
                samples: 1_i32,
                total_count: i64::from(count),
            })
            .await?;
        }
    }
    Ok(())
}

pub async fn alive_list() -> laravel::Result<BTreeMap<String, i32>> {
    let cutoff = laravel::now().timestamp().as_second() - 300;
    let rows = NodeAliveUser::query()
        .filter(NodeAliveUser::updated_at_ts.gt(cutoff))
        .get()
        .await?;
    let unique_mode = settings::get_i64("device_limit_mode", 0).await? == 1;
    let mut by_user_ips: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
    let mut by_user_sum: BTreeMap<u64, i32> = BTreeMap::new();
    for r in rows {
        let ips: Vec<String> = serde_json::from_str(&r.ips_json).unwrap_or_default();
        if unique_mode {
            by_user_ips.entry(r.user_id).or_default().extend(ips);
        } else {
            *by_user_sum.entry(r.user_id).or_insert(0) += r.alive_count;
        }
    }
    let mut out = BTreeMap::new();
    if unique_mode {
        for (uid, set) in by_user_ips {
            out.insert(uid.to_string(), set.len() as i32);
        }
    } else {
        for (uid, sum) in by_user_sum {
            out.insert(uid.to_string(), sum);
        }
    }
    Ok(out)
}

pub async fn user_alive_ips(user_id: u64) -> laravel::Result<(i32, Vec<String>)> {
    let cutoff = laravel::now().timestamp().as_second() - 300;
    let rows = NodeAliveUser::query()
        .filter(NodeAliveUser::user_id.eq(user_id) & NodeAliveUser::updated_at_ts.gt(cutoff))
        .get()
        .await?;
    let mut set = BTreeSet::new();
    for r in rows {
        let ips: Vec<String> = serde_json::from_str(&r.ips_json).unwrap_or_default();
        set.extend(ips);
    }
    let list: Vec<String> = set.into_iter().collect();
    Ok((list.len() as i32, list))
}

fn jalali_date(ts: i64) -> String {
    if let Ok(z) = Timestamp::from_second(ts).and_then(|t| t.in_tz("Asia/Tehran"))
        && let Ok(iso) = Date::try_new_iso(z.year().into(), z.month() as u8, z.day() as u8)
    {
        let p = iso.to_calendar(Persian);
        return format!(
            "{:04}-{:02}-{:02}",
            p.year().extended_year(),
            p.month().ordinal,
            p.day_of_month().0
        );
    }
    "نامعلوم".into()
}

fn effective_protocol(full: &FullNode) -> String {
    let proto = normalize_protocol(&full.node.protocol);
    if proto == "v2node" {
        if let Some(inner) = full
            .protocol_settings()
            .get("protocol")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return normalize_protocol(inner);
        }
        return "vless".into();
    }
    proto
}

fn replace_user_placeholders(val: &Value, uuid: &str, user_id: u64) -> Value {
    match val {
        Value::String(s) => Value::String(s.replace("{{uuid}}", uuid).replace("{{user_id}}", &user_id.to_string())),
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|v| replace_user_placeholders(v, uuid, user_id))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), replace_user_placeholders(v, uuid, user_id)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn build_shadowrocket_vmess(full: &FullNode, uuid: &str) -> String {
    let host = &full.node.host;
    let port = full.node.port;
    let net = full.network();
    let tls = full.tls();
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let userinfo = BASE64_STANDARD.encode(format!("auto:{uuid}@{host}:{port}"));
    let mut params = vec![
        "tfo=1".to_owned(),
        format!("remark={}", utf8_percent_encode(&full.node.name, NON_ALPHANUMERIC)),
        "alterId=0".to_owned(),
    ];
    if tls > 0 {
        params.push("tls=1".into());
        let allow_insecure = tls_s
            .get("allow_insecure")
            .or_else(|| tls_s.get("allowInsecure"))
            .and_then(|v| v.as_bool().map(i64::from).or_else(|| v.as_i64()))
            .unwrap_or(0);
        params.push(format!("allowInsecure={allow_insecure}"));
        let peer = tls_s
            .get("server_name")
            .or_else(|| tls_s.get("serverName"))
            .and_then(Value::as_str)
            .unwrap_or(host);
        params.push(format!("peer={}", utf8_percent_encode(peer, NON_ALPHANUMERIC)));
    }
    match net.as_str() {
        "ws" => {
            params.push("obfs=websocket".into());
            if let Some(p) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("path={}", utf8_percent_encode(p, NON_ALPHANUMERIC)));
            }
            if let Some(h) = net_s
                .pointer("/headers/Host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("obfsParam={}", utf8_percent_encode(h, NON_ALPHANUMERIC)));
            }
        }
        "grpc" => {
            params.push("obfs=grpc".into());
            if let Some(sn) = net_s
                .get("serviceName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("path={}", utf8_percent_encode(sn, NON_ALPHANUMERIC)));
            }
        }
        _ => {}
    }
    format!("vmess://{userinfo}?{}", params.join("&"))
}

pub fn build_uri_line(full: &FullNode, uuid: &str) -> Option<String> {
    let proto = effective_protocol(full);
    let label = utf8_percent_encode(&full.node.name, NON_ALPHANUMERIC).to_string();
    let host = &full.node.host;
    let port = full.node.port;
    let net = full.network();
    let tls = full.tls();
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let ps = full.protocol_settings();
    let sni = tls_s
        .get("server_name")
        .or_else(|| tls_s.get("serverName"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(host);

    let line = match proto.as_str() {
        "vmess" => {
            let path = net_s.get("path").and_then(Value::as_str).unwrap_or("");
            let ws_host = net_s.pointer("/headers/Host").and_then(Value::as_str).unwrap_or("");
            let tls_str = if tls > 0 { "tls" } else { "" };
            let payload = json!({
                "v": "2",
                "ps": full.node.name,
                "add": host,
                "port": port.to_string(),
                "id": uuid,
                "aid": "0",
                "scy": "auto",
                "net": net,
                "type": "none",
                "host": ws_host,
                "path": path,
                "tls": tls_str,
                "sni": sni,
            });
            format!("vmess://{}", BASE64_STANDARD.encode(payload.to_string()))
        }
        "vless" => {
            let security = match tls {
                2 => "reality",
                1 => "tls",
                _ => "none",
            };
            let enc = full
                .extra
                .as_ref()
                .map(|e| e.encryption.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("none");
            let mut params = vec![
                format!("encryption={enc}"),
                format!("security={security}"),
                format!("type={net}"),
                format!("sni={sni}"),
            ];
            if let Some(flow) = full.extra.as_ref().map(|e| e.flow.as_str()).filter(|s| !s.is_empty()) {
                params.push(format!("flow={flow}"));
            }
            if tls == 2 {
                if let Some(pbk) = tls_s
                    .get("public_key")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    params.push(format!("pbk={pbk}"));
                }
                if let Some(sid) = tls_s.get("short_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    params.push(format!("sid={sid}"));
                }
                let fp = tls_s
                    .get("fingerprint")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("chrome");
                params.push(format!("fp={fp}"));
            }
            if let Some(path) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("path={}", utf8_percent_encode(path, NON_ALPHANUMERIC)));
            }
            if let Some(h) = net_s
                .pointer("/headers/Host")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("host={}", utf8_percent_encode(h, NON_ALPHANUMERIC)));
            }
            if let Some(sn) = net_s
                .get("serviceName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("serviceName={}", utf8_percent_encode(sn, NON_ALPHANUMERIC)));
            }
            if let Some(mode) = net_s.get("mode").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("mode={mode}"));
            }
            format!("vless://{uuid}@{host}:{port}?{}#{label}", params.join("&"))
        }
        "trojan" => {
            let mut params = vec!["security=tls".to_owned(), format!("type={net}"), format!("sni={sni}")];
            if let Some(path) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("path={}", utf8_percent_encode(path, NON_ALPHANUMERIC)));
            }
            if let Some(sn) = net_s
                .get("serviceName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("serviceName={}", utf8_percent_encode(sn, NON_ALPHANUMERIC)));
            }
            format!("trojan://{uuid}@{host}:{port}?{}#{label}", params.join("&"))
        }
        "shadowsocks" => {
            let cipher = full
                .extra
                .as_ref()
                .map(|e| e.cipher.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("aes-256-gcm");
            let userinfo = BASE64_STANDARD.encode(format!("{cipher}:{uuid}"));
            format!("ss://{userinfo}@{host}:{port}#{label}")
        }
        "ssr" => {
            let cipher = ps.get("cipher").and_then(Value::as_str).unwrap_or("aes-256-cfb");
            let protocol = ps.get("protocol").and_then(Value::as_str).unwrap_or("origin");
            let obfs = ps.get("obfs").and_then(Value::as_str).unwrap_or("plain");
            let pw_b64 = BASE64_STANDARD.encode(ps.get("password").and_then(Value::as_str).unwrap_or(uuid));
            let remark_b64 = BASE64_STANDARD.encode(&full.node.name);
            let raw = format!("{host}:{port}:{protocol}:{cipher}:{obfs}:{pw_b64}/?remarks={remark_b64}");
            format!("ssr://{}", BASE64_STANDARD.encode(raw))
        }
        "socks5" => {
            let user = ps.get("username").and_then(Value::as_str).unwrap_or(uuid);
            let pass = ps.get("password").and_then(Value::as_str).unwrap_or(uuid);
            let auth = BASE64_STANDARD.encode(format!("{user}:{pass}"));
            format!("socks://{auth}@{host}:{port}#{label}")
        }
        "http" => {
            let user = ps.get("username").and_then(Value::as_str).unwrap_or(uuid);
            let pass = ps.get("password").and_then(Value::as_str).unwrap_or(uuid);
            let scheme = if tls > 0 { "https" } else { "http" };
            format!("{scheme}://{user}:{pass}@{host}:{port}#{label}")
        }
        "hysteria" | "hysteria2" => {
            let mut params = vec![format!("sni={sni}")];
            if let Some(obfs) = ps.get("obfs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("obfs={obfs}"));
                if let Some(pw) = ps.get("obfs_password").and_then(Value::as_str) {
                    params.push(format!("obfs-password={pw}"));
                }
            }
            if let Some(ports) = ps.get("ports").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("mport={ports}"));
            }
            format!("hysteria2://{uuid}@{host}:{port}?{}#{label}", params.join("&"))
        }
        "tuic" => {
            let cc = ps
                .get("congestion_control")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("bbr");
            format!("tuic://{uuid}:{uuid}@{host}:{port}?congestion_control={cc}&alpn=h3&sni={sni}#{label}")
        }
        "anytls" => {
            let mut params = vec![format!("sni={sni}")];
            if tls == 2
                && let Some(pbk) = tls_s.get("public_key").and_then(Value::as_str)
            {
                params.push(format!("security=reality&pbk={pbk}"));
                if let Some(sid) = tls_s.get("short_id").and_then(Value::as_str) {
                    params.push(format!("sid={sid}"));
                }
            }
            format!("anytls://{uuid}@{host}:{port}?{}#{label}", params.join("&"))
        }
        "wireguard" => {
            let priv_key = ps.get("private-key").and_then(Value::as_str).unwrap_or("");
            let pub_key = ps.get("public-key").and_then(Value::as_str).unwrap_or("");
            let ip = ps.get("ip").and_then(Value::as_str).unwrap_or("10.0.0.2/32");
            let mut params = vec![
                format!("publickey={}", utf8_percent_encode(pub_key, NON_ALPHANUMERIC)),
                format!("address={}", utf8_percent_encode(ip, NON_ALPHANUMERIC)),
            ];
            if let Some(mtu) = ps.get("mtu").and_then(Value::as_i64) {
                params.push(format!("mtu={mtu}"));
            }
            format!(
                "wireguard://{}@{host}:{port}?{}#{label}",
                utf8_percent_encode(priv_key, NON_ALPHANUMERIC),
                params.join("&")
            )
        }
        "mdns" => {
            let domain = ps.get("domain").and_then(Value::as_str).unwrap_or(host);
            let enc = ps.get("encryption_method").and_then(Value::as_i64).unwrap_or(1);
            let key = ps.get("encryption_key").and_then(Value::as_str).unwrap_or(uuid);
            format!("mdns://{key}@{host}:{port}?domain={domain}&enc={enc}#{label}")
        }
        "trusttunnel" => {
            let proto_mode = ps
                .get("upstream_protocol")
                .or_else(|| ps.get("protocol"))
                .and_then(Value::as_str)
                .unwrap_or("http2");
            let custom_sni = ps
                .get("custom_sni")
                .or_else(|| ps.get("hostname"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(sni);
            format!("tt://{uuid}@{host}:{port}?sni={custom_sni}&protocol={proto_mode}#{label}")
        }
        _ => return None,
    };
    Some(line)
}

fn build_clash_proxy(full: &FullNode, uuid: &str, user_id: u64) -> Value {
    let proto = effective_protocol(full);
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let ps = replace_user_placeholders(&full.protocol_settings(), uuid, user_id);
    let sni = tls_s
        .get("server_name")
        .or_else(|| tls_s.get("serverName"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&full.node.host);
    match proto.as_str() {
        "vless" => {
            let mut obj = json!({
                "name": full.node.name,
                "type": "vless",
                "server": full.node.host,
                "port": full.node.port,
                "uuid": uuid,
                "udp": true,
                "tls": full.tls() > 0,
                "servername": sni,
                "network": full.network(),
            });
            if full.tls() == 2 {
                obj["reality-opts"] = json!({
                    "public-key": tls_s.get("public_key").and_then(Value::as_str).unwrap_or(""),
                    "short-id": tls_s.get("short_id").and_then(Value::as_str).unwrap_or(""),
                });
                obj["client-fingerprint"] = json!(
                    tls_s
                        .get("fingerprint")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("chrome")
                );
            }
            if let Some(flow) = full.extra.as_ref().map(|e| e.flow.as_str()).filter(|s| !s.is_empty()) {
                obj["flow"] = json!(flow);
            }
            match full.network().as_str() {
                "ws" => obj["ws-opts"] = net_s,
                "grpc" => {
                    obj["grpc-opts"] = json!({
                        "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                    })
                }
                "xhttp" => obj["xhttp-opts"] = net_s,
                "h2" => obj["h2-opts"] = net_s,
                _ => {}
            }
            if let Some(ech_mode) = tls_s.get("ech").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let mut ech = json!({ "enable": true });
                if ech_mode == "custom"
                    && let Some(cfg) = tls_s
                        .get("ech_config")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                {
                    ech["config"] = json!(cfg);
                }
                obj["ech-opts"] = ech;
            }
            obj
        }
        "vmess" => {
            let mut obj = json!({
                "name": full.node.name,
                "type": "vmess",
                "server": full.node.host,
                "port": full.node.port,
                "uuid": uuid,
                "alterId": 0,
                "cipher": "auto",
                "udp": true,
                "tls": full.tls() > 0,
                "servername": sni,
                "network": full.network(),
            });
            match full.network().as_str() {
                "ws" => obj["ws-opts"] = net_s,
                "grpc" => {
                    obj["grpc-opts"] = json!({
                        "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                    })
                }
                _ => {}
            }
            obj
        }
        "trojan" => {
            let mut obj = json!({
                "name": full.node.name,
                "type": "trojan",
                "server": full.node.host,
                "port": full.node.port,
                "password": uuid,
                "sni": sni,
                "udp": true,
                "network": full.network(),
            });
            if full.network() == "ws" {
                obj["ws-opts"] = net_s;
            } else if full.network() == "grpc" {
                obj["grpc-opts"] = json!({
                    "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                });
            }
            obj
        }
        "shadowsocks" => json!({
            "name": full.node.name,
            "type": "ss",
            "server": full.node.host,
            "port": full.node.port,
            "cipher": full.extra.as_ref().map(|e| e.cipher.as_str()).filter(|s| !s.is_empty()).unwrap_or("aes-256-gcm"),
            "password": uuid,
            "udp": true,
        }),
        "hysteria" | "hysteria2" => {
            let mut obj = json!({
                "name": full.node.name,
                "type": "hysteria2",
                "server": full.node.host,
                "port": full.node.port,
                "password": uuid,
                "sni": sni,
            });
            if let Some(obfs) = ps.get("obfs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                obj["obfs"] = json!(obfs);
                if let Some(pw) = ps.get("obfs_password").and_then(Value::as_str) {
                    obj["obfs-password"] = json!(pw);
                }
            }
            if let Some(ports) = ps.get("ports").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                obj["ports"] = json!(ports);
            }
            obj
        }
        "tuic" => json!({
            "name": full.node.name,
            "type": "tuic",
            "server": full.node.host,
            "port": full.node.port,
            "uuid": uuid,
            "password": uuid,
            "sni": sni,
            "congestion-controller": ps.get("congestion_control").and_then(Value::as_str).unwrap_or("bbr"),
            "alpn": ["h3"],
        }),
        "anytls" => {
            let mut obj = json!({
                "name": full.node.name,
                "type": "anytls",
                "server": full.node.host,
                "port": full.node.port,
                "password": uuid,
                "sni": sni,
                "udp": true,
            });
            if full.tls() == 2 {
                obj["reality-opts"] = json!({
                    "public-key": tls_s.get("public_key").and_then(Value::as_str).unwrap_or(""),
                    "short-id": tls_s.get("short_id").and_then(Value::as_str).unwrap_or(""),
                });
            }
            obj
        }
        "trusttunnel" => {
            let custom_sni = ps
                .get("custom_sni")
                .or_else(|| ps.get("hostname"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(sni);
            json!({
                "name": full.node.name,
                "type": "trusttunnel",
                "server": full.node.host,
                "port": full.node.port,
                "username": uuid,
                "password": uuid,
                "udp": true,
                "health-check": true,
                "sni": custom_sni,
                "quic": ps.get("upstream_protocol").and_then(Value::as_str) == Some("http3"),
                "skip-cert-verify": ps.get("cert_type").and_then(Value::as_str).unwrap_or("self-signed") == "self-signed",
            })
        }
        "wireguard" => {
            let mut obj = Map::new();
            obj.insert("name".into(), json!(full.node.name));
            obj.insert("type".into(), json!("wireguard"));
            obj.insert("udp".into(), json!(true));
            if let Some(opts) = ps.as_object() {
                for (k, v) in opts {
                    obj.insert(k.clone(), v.clone());
                }
            }
            if !obj.contains_key("peers") {
                obj.entry("server").or_insert_with(|| json!(full.node.host));
                obj.entry("port").or_insert_with(|| json!(full.node.port));
                // Normalize single-peer allowed-ips into Mihomo `peers` form (parity with Mihomo\Outbound::adapterOptions).
                if obj.contains_key("allowed-ips") {
                    let mut peer = Map::new();
                    for key in [
                        "server",
                        "port",
                        "public-key",
                        "pre-shared-key",
                        "reserved",
                        "allowed-ips",
                    ] {
                        if let Some(v) = obj.remove(key) {
                            peer.insert(key.into(), v);
                        }
                    }
                    obj.insert("peers".into(), Value::Array(vec![Value::Object(peer)]));
                }
            }
            Value::Object(obj)
        }
        other => {
            let mut obj = Map::new();
            obj.insert("name".into(), json!(full.node.name));
            let mihomo_type = match other {
                "gostrelay" => "gost-relay",
                _ => other,
            };
            obj.insert("type".into(), json!(mihomo_type));
            if !matches!(other, "tailscale" | "zerotier" | "easytier") {
                obj.insert("server".into(), json!(full.node.host));
                obj.insert("port".into(), json!(full.node.port));
            }
            if let Some(opts) = ps.as_object() {
                for (k, v) in opts {
                    obj.insert(k.clone(), v.clone());
                }
            }
            if !obj.contains_key("password")
                && !obj.contains_key("uuid")
                && !obj.contains_key("psk")
                && !obj.contains_key("key")
                && !obj.contains_key("private-key")
                && !matches!(other, "tailscale" | "zerotier" | "easytier")
            {
                obj.insert("password".into(), json!(uuid));
            }
            Value::Object(obj)
        }
    }
}

fn build_singbox_ech(tls_s: &Value, node_holds_key: bool) -> Option<Value> {
    let mode = tls_s.get("ech").and_then(Value::as_str).unwrap_or("");
    if mode.is_empty() {
        return None;
    }
    if mode == "cloudflare" {
        return Some(json!({
            "enabled": true,
            "query_server_name": "cloudflare-ech.com",
        }));
    }
    if mode != "custom" || !node_holds_key {
        return None;
    }
    let raw = tls_s.get("ech_config").and_then(Value::as_str)?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.contains("-----BEGIN") {
        let lines: Vec<&str> = raw.lines().collect();
        return Some(json!({ "enabled": true, "config": lines }));
    }
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let mut lines = vec!["-----BEGIN ECH CONFIGS-----".to_owned()];
    for chunk in compact.as_bytes().chunks(64) {
        if let Ok(s) = std::str::from_utf8(chunk) {
            lines.push(s.to_owned());
        }
    }
    lines.push("-----END ECH CONFIGS-----".to_owned());
    Some(json!({ "enabled": true, "config": lines }))
}

fn build_singbox_transport(net: &str, net_s: &Value) -> Option<Value> {
    match net {
        "ws" => {
            let mut tr = json!({
                "type": "ws",
                "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
            });
            if let Some(h) = net_s.get("headers") {
                tr["headers"] = h.clone();
            }
            Some(tr)
        }
        "grpc" => Some(json!({
            "type": "grpc",
            "service_name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or(""),
        })),
        "http" | "h2" => Some(json!({
            "type": "http",
            "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
        })),
        "httpupgrade" => Some(json!({
            "type": "httpupgrade",
            "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
        })),
        _ => None,
    }
}

fn build_singbox_outbound(full: &FullNode, uuid: &str) -> Option<Value> {
    let proto = effective_protocol(full);
    let net = full.network();
    // Sing-box does not carry xhttp/kcp transports or VLESS custom encryption.
    if matches!(proto.as_str(), "vless" | "vmess") && matches!(net.as_str(), "xhttp" | "kcp") {
        return None;
    }
    if proto == "vless"
        && let Some(enc) = full.extra.as_ref().map(|e| e.encryption.as_str())
        && !enc.is_empty()
        && enc != "none"
    {
        return None;
    }
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let ps = full.protocol_settings();
    let sni = tls_s
        .get("server_name")
        .or_else(|| tls_s.get("serverName"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&full.node.host);
    let mut tls_block = if full.tls() == 2 {
        json!({
            "enabled": true,
            "server_name": sni,
            "utls": {
                "enabled": true,
                "fingerprint": tls_s.get("fingerprint").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("chrome")
            },
            "reality": {
                "enabled": true,
                "public_key": tls_s.get("public_key").and_then(Value::as_str).unwrap_or(""),
                "short_id": tls_s.get("short_id").and_then(Value::as_str).unwrap_or(""),
            }
        })
    } else if full.tls() == 1 {
        json!({ "enabled": true, "server_name": sni })
    } else {
        json!({ "enabled": false })
    };
    let node_holds_key = matches!(proto.as_str(), "vless" | "anytls");
    if full.tls() == 1
        && let Some(ech) = build_singbox_ech(&tls_s, node_holds_key)
    {
        tls_block["ech"] = ech;
    }
    let transport = build_singbox_transport(&net, &net_s);

    let out = match proto.as_str() {
        "vless" => {
            let mut ob = json!({
                "type": "vless",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "uuid": uuid,
                "tls": tls_block,
            });
            if let Some(flow) = full.extra.as_ref().map(|e| e.flow.as_str()).filter(|s| !s.is_empty()) {
                ob["flow"] = json!(flow);
            }
            if let Some(tr) = transport {
                ob["transport"] = tr;
            }
            ob
        }
        "vmess" => {
            let mut ob = json!({
                "type": "vmess",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "uuid": uuid,
                "security": "auto",
                "alter_id": 0,
                "tls": tls_block,
            });
            if let Some(tr) = transport {
                ob["transport"] = tr;
            }
            ob
        }
        "trojan" => {
            let mut ob = json!({
                "type": "trojan",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "password": uuid,
                "tls": tls_block,
            });
            if let Some(tr) = transport {
                ob["transport"] = tr;
            }
            ob
        }
        "shadowsocks" => json!({
            "type": "shadowsocks",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "method": full.extra.as_ref().map(|e| e.cipher.as_str()).filter(|s| !s.is_empty()).unwrap_or("aes-256-gcm"),
            "password": uuid,
        }),
        "hysteria" | "hysteria2" => {
            let mut ob = json!({
                "type": "hysteria2",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "password": uuid,
                "tls": { "enabled": true, "server_name": sni },
            });
            if let Some(obfs) = ps.get("obfs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                ob["obfs"] = json!({
                    "type": obfs,
                    "password": ps.get("obfs_password").and_then(Value::as_str).unwrap_or(""),
                });
            }
            ob
        }
        "tuic" => json!({
            "type": "tuic",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "uuid": uuid,
            "password": uuid,
            "congestion_control": ps.get("congestion_control").and_then(Value::as_str).unwrap_or("bbr"),
            "tls": { "enabled": true, "server_name": sni, "alpn": ["h3"] },
        }),
        "anytls" => json!({
            "type": "anytls",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "password": uuid,
            "tls": tls_block,
        }),
        "socks5" => json!({
            "type": "socks",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "username": ps.get("username").and_then(Value::as_str).unwrap_or(uuid),
            "password": ps.get("password").and_then(Value::as_str).unwrap_or(uuid),
        }),
        "http" => json!({
            "type": "http",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "username": ps.get("username").and_then(Value::as_str).unwrap_or(uuid),
            "password": ps.get("password").and_then(Value::as_str).unwrap_or(uuid),
            "tls": tls_block,
        }),
        "wireguard" => json!({
            "type": "wireguard",
            "tag": full.node.name,
            "server": full.node.host,
            "server_port": full.node.port,
            "local_address": [ps.get("ip").and_then(Value::as_str).unwrap_or("10.0.0.2/32")],
            "private_key": ps.get("private-key").and_then(Value::as_str).unwrap_or(""),
            "peer_public_key": ps.get("public-key").and_then(Value::as_str).unwrap_or(""),
        }),
        _ => return None,
    };
    Some(out)
}

pub async fn render_subscription(token: &str, flag: Option<&str>, ua: Option<&str>) -> laravel::Result<Response> {
    let key = AccessKey::query()
        .filter(AccessKey::token.eq(token))
        .first_or_fail()
        .await?;
    let sub = Subscription::query()
        .filter(Subscription::user_id.eq(key.user_id))
        .first_or_fail()
        .await?;
    if let Some(p) = UserProfile::first_where(UserProfile::user_id.eq(key.user_id)).await?
        && p.banned
    {
        return Err(laravel::abort(403));
    }
    laravel::abort_unless(access::active(&sub), 403)?;

    let mut nodes = available_nodes_for_user(key.user_id, &sub).await?;
    laravel::abort_if(nodes.is_empty(), 404)?;

    let eff = flag
        .filter(|s| !s.trim().is_empty())
        .or(ua)
        .unwrap_or("")
        .to_ascii_lowercase();

    let show_info = settings::get_bool("show_info_to_server_enable", false).await?;
    let skip_info_nodes =
        eff == "raw" || eff.contains("shadowsocks") || eff.contains("sip008") || eff.contains("shadowrocket");
    if show_info
        && !skip_info_nodes
        && let Some(first) = nodes.first().cloned()
    {
        let rem_gb = ((sub.quota_bytes - sub.used_bytes).max(0) as f64) / (BYTES_PER_GB as f64);
        let mut info_exp = first.clone();
        info_exp.node.name = format!("تاریخ：{}", jalali_date(sub.expires));
        let mut info_tr = first;
        info_tr.node.name = format!("ترافیک：{rem_gb:.2} GB");
        nodes.insert(0, info_exp);
        nodes.insert(0, info_tr);
    }

    let app_name = settings::get_or("app_name", "Irboard").await?;
    let download = (sub.used_bytes - sub.uploaded).max(0);
    let userinfo = format!(
        "upload={}; download={}; total={}; expire={}",
        sub.uploaded, download, sub.quota_bytes, sub.expires
    );

    let (body, content_type) = if eff == "raw" {
        let lines = nodes
            .iter()
            .filter_map(|n| build_uri_line(n, &key.uuid))
            .collect::<Vec<_>>()
            .join("\n");
        (lines, "text/plain; charset=utf-8")
    } else if eff.contains("shadowsocks") || eff.contains("sip008") {
        // SIP008 Shadowsocks JSON subscription format (parity with App\Protocols\Shadowsocks).
        let servers: Vec<Value> = nodes
            .iter()
            .filter(|n| effective_protocol(n) == "shadowsocks")
            .map(|n| {
                let cipher = n
                    .extra
                    .as_ref()
                    .map(|e| e.cipher.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("aes-256-gcm");
                json!({
                    "id": n.node.id.to_string(),
                    "remarks": n.node.name,
                    "server": n.node.host,
                    "server_port": n.node.port,
                    "password": key.uuid,
                    "method": cipher,
                })
            })
            .collect();
        let payload = json!({
            "version": 1,
            "bytes_used": sub.used_bytes,
            "bytes_remaining": (sub.quota_bytes - sub.used_bytes).max(0),
            "servers": servers,
        });
        (
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
            "application/json",
        )
    } else if eff.contains("shadowrocket") {
        // Shadowrocket STATUS header + compact VMess + standard URIs (base64).
        let up_gb = (sub.uploaded as f64) / (BYTES_PER_GB as f64);
        let down_gb = (download as f64) / (BYTES_PER_GB as f64);
        let total_gb = (sub.quota_bytes as f64) / (BYTES_PER_GB as f64);
        let exp_str = if sub.expires > 0 {
            jalali_date(sub.expires)
        } else {
            "Never".into()
        };
        let mut raw = format!("STATUS=🚀↑:{up_gb:.2}GB,↓:{down_gb:.2}GB,TOT:{total_gb:.2}GB💡Expires:{exp_str}\r\n");
        for n in &nodes {
            if effective_protocol(n) == "vmess" {
                raw.push_str(&build_shadowrocket_vmess(n, &key.uuid));
                raw.push_str("\r\n");
            } else if let Some(uri) = build_uri_line(n, &key.uuid) {
                raw.push_str(&uri);
                raw.push_str("\r\n");
            }
        }
        (BASE64_STANDARD.encode(raw), "text/plain; charset=utf-8")
    } else if eff.contains("hiddify") || eff.contains("sing") {
        let custom_path = crate::services::settings::rule_file_path(if eff.contains("hiddify") {
            "custom.hiddify.json"
        } else {
            "custom.sing-box.json"
        });
        let default_path = crate::services::settings::rule_file_path(if eff.contains("hiddify") {
            "default.hiddify.json"
        } else {
            "default.sing-box.json"
        });
        let template_path = if custom_path.exists() {
            custom_path
        } else {
            default_path
        };
        let mut cfg: Value = if template_path.exists() {
            tokio::fs::read_to_string(&template_path)
                .await
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({ "outbounds": [] }))
        } else {
            json!({ "outbounds": [] })
        };
        let proxies: Vec<Value> = nodes
            .iter()
            .filter_map(|n| build_singbox_outbound(n, &key.uuid))
            .collect();
        let tags: Vec<Value> = proxies.iter().filter_map(|p| p.get("tag").cloned()).collect();
        if let Some(outbounds) = cfg.get_mut("outbounds").and_then(Value::as_array_mut) {
            for ob in outbounds.iter_mut() {
                if matches!(ob.get("type").and_then(Value::as_str), Some("selector" | "urltest"))
                    && let Some(list) = ob.get_mut("outbounds").and_then(Value::as_array_mut)
                {
                    list.extend(tags.clone());
                }
            }
            outbounds.extend(proxies);
        } else {
            cfg["outbounds"] = Value::Array(proxies);
        }
        (serde_json::to_string(&cfg).unwrap_or_default(), "application/json")
    } else if eff.contains("meta")
        || eff.contains("mihomo")
        || eff.contains("clash")
        || eff.contains("verge")
        || eff.contains("nyanpasu")
        || eff.contains("stash")
    {
        let proxies: Vec<Value> = nodes
            .iter()
            .map(|n| build_clash_proxy(n, &key.uuid, key.user_id))
            .collect();
        let names: Vec<String> = nodes.iter().map(|n| n.node.name.clone()).collect();
        let mut yaml = String::from("mixed-port: 7890\nallow-lan: false\nmode: rule\nlog-level: info\nproxies:\n");
        for p in &proxies {
            yaml.push_str(&format!("  - {}\n", p));
        }
        yaml.push_str("proxy-groups:\n  - name: \"PROXY\"\n    type: select\n    proxies:\n      - \"AUTO\"\n");
        for name in &names {
            yaml.push_str(&format!("      - {}\n", json!(name)));
        }
        yaml.push_str("  - name: \"AUTO\"\n    type: url-test\n    url: \"http://www.gstatic.com/generate_204\"\n    interval: 300\n    proxies:\n");
        for name in &names {
            yaml.push_str(&format!("      - {}\n", json!(name)));
        }
        yaml.push_str("rules:\n  - GEOIP,IR,DIRECT\n  - MATCH,PROXY\n");
        (yaml, "text/yaml; charset=utf-8")
    } else if eff.contains("surge") || eff.contains("surfboard") || eff.contains("loon") {
        let mut out = String::from("[Proxy]\n");
        let mut emitted = Vec::new();
        for n in &nodes {
            let p = effective_protocol(n);
            let tls_s = n.tls_settings();
            let sni = tls_s
                .get("server_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&n.node.host);
            let line = match p.as_str() {
                "trojan" => Some(format!(
                    "{} = trojan, {}, {}, password={}, sni={}",
                    n.node.name, n.node.host, n.node.port, key.uuid, sni
                )),
                "vmess" => Some(format!(
                    "{} = vmess, {}, {}, username={}, tls={}, sni={}",
                    n.node.name,
                    n.node.host,
                    n.node.port,
                    key.uuid,
                    n.tls() > 0,
                    sni
                )),
                "vless" if eff.contains("loon") => Some(format!(
                    "{} = VLESS, {}, {}, \"{}\", over-tls={}, sni={}",
                    n.node.name,
                    n.node.host,
                    n.node.port,
                    key.uuid,
                    n.tls() > 0,
                    sni
                )),
                "hysteria" | "hysteria2" => Some(format!(
                    "{} = hysteria2, {}, {}, password={}, sni={}",
                    n.node.name, n.node.host, n.node.port, key.uuid, sni
                )),
                "shadowsocks" => Some(format!(
                    "{} = ss, {}, {}, encrypt-method={}, password={}",
                    n.node.name,
                    n.node.host,
                    n.node.port,
                    n.extra
                        .as_ref()
                        .map(|e| e.cipher.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("aes-256-gcm"),
                    key.uuid
                )),
                _ => None,
            };
            if let Some(l) = line {
                out.push_str(&l);
                out.push('\n');
                emitted.push(n.node.name.clone());
            }
        }
        out.push_str("\n[Proxy Group]\nPROXY = select");
        for name in &emitted {
            out.push_str(&format!(", {name}"));
        }
        out.push_str("\n\n[Rule]\nFINAL,PROXY\n");
        (out, "text/plain; charset=utf-8")
    } else if eff.contains("quantumult") {
        let mut out = String::new();
        for n in &nodes {
            let p = effective_protocol(n);
            let tls_s = n.tls_settings();
            let sni = tls_s
                .get("server_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&n.node.host);
            match p.as_str() {
                "trojan" => out.push_str(&format!(
                    "trojan={}:{}, password={}, over-tls=true, tls-host={}, tag={}\n",
                    n.node.host, n.node.port, key.uuid, sni, n.node.name
                )),
                "vmess" => out.push_str(&format!(
                    "vmess={}:{}, method=chacha20-poly1305, password={}, obfs=over-tls, obfs-host={}, tag={}\n",
                    n.node.host, n.node.port, key.uuid, sni, n.node.name
                )),
                "shadowsocks" => out.push_str(&format!(
                    "shadowsocks={}:{}, method={}, password={}, tag={}\n",
                    n.node.host,
                    n.node.port,
                    n.extra
                        .as_ref()
                        .map(|e| e.cipher.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("aes-256-gcm"),
                    key.uuid,
                    n.node.name
                )),
                _ => {}
            }
        }
        (out, "text/plain; charset=utf-8")
    } else {
        // Covers v2RayTun, V2rayNG, V2rayN, SagerNet, Passwall, SSRPlus, General.
        let lines = nodes
            .iter()
            .filter_map(|n| build_uri_line(n, &key.uuid))
            .collect::<Vec<_>>()
            .join("\n");
        (BASE64_STANDARD.encode(lines), "text/plain; charset=utf-8")
    };

    let app_url = settings::get_or("app_url", &laravel::config().app.url).await?;
    let mut resp = Response::new(body)
        .with_header("Content-Type", content_type)
        .with_header("Cache-Control", "private, no-store")
        .with_header("Subscription-Userinfo", userinfo)
        .with_header("profile-update-interval", "24")
        .with_header("Profile-Title", format!("base64:{}", BASE64_STANDARD.encode(&app_name)))
        .with_header("Content-Disposition", format!("attachment; filename=\"{app_name}\""));
    if eff.contains("v2raytun") {
        let announce = settings::get_or("v2raytun_announce", "").await?;
        if !announce.trim().is_empty() {
            resp = resp.with_header(
                "announce",
                format!("base64:{}", BASE64_STANDARD.encode(announce.trim())),
            );
        }
    }
    if !app_url.is_empty() {
        resp = resp.with_header(
            "dm-config-url",
            format!("{}/api/v1/guest/comm/appConfig", app_url.trim_end_matches('/')),
        );
    }
    Ok(resp)
}

pub async fn save_node(proto: &str, payload: &Value) -> laravel::Result<FullNode> {
    let protocol = normalize_protocol(proto);
    if !is_supported_protocol(&protocol) {
        return Err(laravel::abort_with(422, "پروتکل پشتیبانی نمی‌شود."));
    }
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 120)
        .ok_or_else(|| laravel::abort_with(422, "نام نود الزامی است."))?;
    let host = payload
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 253)
        .ok_or_else(|| laravel::abort_with(422, "هاست نود الزامی است."))?;
    let port = payload
        .get("port")
        .and_then(Value::as_i64)
        .or_else(|| payload.get("port").and_then(Value::as_str).and_then(|s| s.parse().ok()))
        .unwrap_or(443) as i32;
    laravel::abort_unless((1..=65535).contains(&port), 422)?;
    let server_port = payload
        .get("server_port")
        .and_then(Value::as_i64)
        .unwrap_or(i64::from(port)) as i32;
    let plan_id = payload.get("plan_id").and_then(Value::as_u64).unwrap_or(1);
    let enabled = payload
        .get("show")
        .or_else(|| payload.get("enabled"))
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(1) != 0))
        .unwrap_or(true);
    let group_ids = payload
        .get("group_id")
        .or_else(|| payload.get("group_ids"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let route_ids = payload
        .get("route_id")
        .or_else(|| payload.get("route_ids"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let tags = payload.get("tags").cloned().unwrap_or_else(|| json!([]));
    let rate = payload
        .get("rate")
        .map(|v| v.as_str().map(ToOwned::to_owned).unwrap_or_else(|| v.to_string()))
        .unwrap_or_else(|| "1".into());
    let network = payload
        .get("network")
        .and_then(Value::as_str)
        .unwrap_or("tcp")
        .to_owned();
    let network_settings = payload
        .get("network_settings")
        .or_else(|| payload.get("networkSettings"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let tls = payload.get("tls").and_then(Value::as_i64).unwrap_or(1) as i32;
    let tls_settings = payload.get("tls_settings").cloned().unwrap_or_else(|| json!({}));
    let encryption = payload
        .get("encryption")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let encryption_settings = payload.get("encryption_settings").cloned().unwrap_or_else(|| json!({}));
    let flow = payload.get("flow").and_then(Value::as_str).unwrap_or("").to_owned();
    let cipher = payload.get("cipher").and_then(Value::as_str).unwrap_or("").to_owned();
    let protocol_settings = payload
        .get("protocol_settings")
        .or_else(|| payload.get("options"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let parent_id = payload.get("parent_id").and_then(Value::as_i64);
    let sort = payload.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;

    if let Some(id) = payload.get("id").and_then(Value::as_u64) {
        let mut node = Node::find_or_fail(id).await?;
        update!(node {
            name: name,
            protocol: &protocol,
            host: host,
            port: port,
            enabled: enabled,
        })
        .await?;
        let extra = if let Some(mut ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await? {
            update!(ex {
                group_ids: &group_ids.to_string(),
                route_ids: &route_ids.to_string(),
                parent_id: parent_id,
                rate: &rate,
                tags: &tags.to_string(),
                server_port: server_port,
                network: &network,
                network_settings: &network_settings.to_string(),
                tls: tls,
                tls_settings: &tls_settings.to_string(),
                encryption: &encryption,
                encryption_settings: &encryption_settings.to_string(),
                flow: &flow,
                cipher: &cipher,
                protocol_settings: &protocol_settings.to_string(),
                sort: sort,
                show: enabled,
            })
            .await?;
            ex
        } else {
            create!(NodeExtra {
                node_id: id,
                group_ids: &group_ids.to_string(),
                route_ids: &route_ids.to_string(),
                parent_id: parent_id,
                rate: &rate,
                tags: &tags.to_string(),
                server_port: server_port,
                network: &network,
                network_settings: &network_settings.to_string(),
                tls: tls,
                tls_settings: &tls_settings.to_string(),
                encryption: &encryption,
                encryption_settings: &encryption_settings.to_string(),
                flow: &flow,
                cipher: &cipher,
                protocol_settings: &protocol_settings.to_string(),
                sort: sort,
                show: enabled,
                online_count: 0_i32,
                load_status: "{}",
                last_push_at: 0_i64,
                reporter_ip: "",
            })
            .await?
        };
        return Ok(FullNode {
            node,
            extra: Some(extra),
        });
    }

    // Ensure plan_id exists for foreign key; if caller did not specify a valid plan, pick first plan or create default.
    let target_plan_id = if crate::models::Plan::find(plan_id).await?.is_some() {
        plan_id
    } else if let Some(first_plan) = crate::models::Plan::query().first().await? {
        first_plan.id
    } else {
        create!(crate::models::Plan {
            name: "پیش‌فرض",
            quota_gib: 100_i64,
            months: 1_i32,
            price: 100_000_i64,
            enabled: false,
        })
        .await?
        .id
    };

    let secret = access::secret();
    let digest = access::hash(&secret);
    let node = create!(Node {
        plan_id: target_plan_id,
        protocol: &protocol,
        name: name,
        host: host,
        port: port,
        secret_hash: &digest,
        enabled: enabled,
        seen: 0_i64,
    })
    .await?;
    let extra = create!(NodeExtra {
        node_id: node.id,
        group_ids: &group_ids.to_string(),
        route_ids: &route_ids.to_string(),
        parent_id: parent_id,
        rate: &rate,
        tags: &tags.to_string(),
        server_port: server_port,
        network: &network,
        network_settings: &network_settings.to_string(),
        tls: tls,
        tls_settings: &tls_settings.to_string(),
        encryption: &encryption,
        encryption_settings: &encryption_settings.to_string(),
        flow: &flow,
        cipher: &cipher,
        protocol_settings: &protocol_settings.to_string(),
        sort: sort,
        show: enabled,
        online_count: 0_i32,
        load_status: "{}",
        last_push_at: 0_i64,
        reporter_ip: "",
    })
    .await?;
    Ok(FullNode {
        node,
        extra: Some(extra),
    })
}

pub async fn tunnel_status(probe_live: bool) -> laravel::Result<Vec<Value>> {
    let nodes = Node::query().order_by(Node::id.asc()).get().await?;
    let maps: BTreeMap<u64, TunnelMap> = TunnelMap::query()
        .get()
        .await?
        .into_iter()
        .map(|m| (m.node_id, m))
        .collect();

    let mut claims: BTreeMap<String, BTreeMap<String, Vec<u64>>> = BTreeMap::new();
    for n in &nodes {
        if let Some(m) = maps.get(&n.id) {
            let key = format!("{}:{}", m.tunnel_ip, n.port);
            let backend = m.direct_host.trim().trim_end_matches('.').to_ascii_lowercase();
            claims.entry(key).or_default().entry(backend).or_default().push(n.id);
        }
    }

    let mut out = Vec::new();
    for n in nodes {
        let map = maps.get(&n.id);
        let mut conflict = Vec::new();
        let mut live: Option<bool> = None;
        if let Some(m) = map {
            let key = format!("{}:{}", m.tunnel_ip, n.port);
            let own = m.direct_host.trim().trim_end_matches('.').to_ascii_lowercase();
            if let Some(by_backend) = claims.get(&key) {
                for (backend, ids) in by_backend {
                    if backend != &own {
                        conflict.extend(ids.iter().copied());
                    }
                }
            }
            if probe_live {
                let addr = format!("{}:{}", m.tunnel_ip, n.port);
                live = Some(
                    addr.to_socket_addrs()
                        .ok()
                        .and_then(|mut it| it.next())
                        .is_some_and(|sock| {
                            std::net::TcpStream::connect_timeout(&sock, Duration::from_millis(800)).is_ok()
                        }),
                );
            }
        }
        out.push(json!({
            "id": n.id,
            "name": n.name,
            "host": n.host,
            "port": n.port,
            "protocol": n.protocol,
            "detected": map.is_some(),
            "is_on": map.is_some_and(|m| n.host == m.tunnel_ip),
            "live": live,
            "direct": map.map(|m| m.direct_host.clone()),
            "tunnel": map.map(|m| m.tunnel_ip.clone()),
            "conflict": conflict,
        }));
    }
    Ok(out)
}

pub async fn register_tunnel(node_id: u64, direct_host: &str, tunnel_ip: &str) -> laravel::Result<()> {
    let direct = direct_host.trim();
    let tunnel = tunnel_ip.trim();
    if direct.is_empty() || tunnel.is_empty() || direct.eq_ignore_ascii_case(tunnel) {
        return Err(laravel::abort_with(422, "آدرس مستقیم و آی‌پی رله معتبر نیستند."));
    }
    let node = Node::find_or_fail(node_id).await?;
    let maps = TunnelMap::query().get().await?;
    let own_backend = direct.trim_end_matches('.').to_ascii_lowercase();
    for m in maps {
        if m.node_id == node_id || m.tunnel_ip != tunnel {
            continue;
        }
        let other_backend = m.direct_host.trim().trim_end_matches('.').to_ascii_lowercase();
        if other_backend == own_backend {
            continue;
        }
        if let Some(other) = Node::find(m.node_id).await?
            && other.port == node.port
        {
            return Err(laravel::abort_with(
                422,
                format!("نود {} همین رله را روی پورت {} گرفته است.", other.id, node.port),
            ));
        }
    }
    if let Some(mut existing) = TunnelMap::first_where(TunnelMap::node_id.eq(node_id)).await? {
        update!(existing {
            direct_host: direct,
            tunnel_ip: tunnel,
        })
        .await?;
    } else {
        create!(TunnelMap {
            node_id,
            direct_host: direct,
            tunnel_ip: tunnel,
        })
        .await?;
    }
    Ok(())
}

pub async fn toggle_tunnel(node_id: u64, enable: Option<bool>) -> laravel::Result<bool> {
    let map = TunnelMap::first_where(TunnelMap::node_id.eq(node_id))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "برای این نود تانل ثبت نشده است."))?;
    let mut node = Node::find_or_fail(node_id).await?;
    let target_on = enable.unwrap_or(node.host != map.tunnel_ip);
    let next_host = if target_on {
        map.tunnel_ip.clone()
    } else {
        map.direct_host.clone()
    };
    update!(node { host: &next_host }).await?;
    Ok(target_on)
}

/// Foreign-key safe deletion of a node and all dependent telemetry/tunnel rows.
pub async fn drop_node(id: u64) -> laravel::Result<()> {
    laravel::db::transaction(async |_| {
        let _ = laravel::db::query!("DELETE FROM traffic_reports WHERE node_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM traffic_logs WHERE node_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM node_alive_users WHERE node_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM stat_servers WHERE node_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM node_extras WHERE node_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM tunnel_maps WHERE node_id = {id}")
            .statement()
            .await;
        Node::query().filter(Node::id.eq(id)).delete().await?;
        Ok(())
    })
    .await
}

/// Foreign-key safe deletion of a server group and dependent user grants/usage rows.
pub async fn drop_server_group(id: u64) -> laravel::Result<()> {
    laravel::db::transaction(async |_| {
        let _ = laravel::db::query!("DELETE FROM user_groups WHERE group_id = {id}")
            .statement()
            .await;
        let _ = laravel::db::query!("DELETE FROM user_group_usages WHERE group_id = {id}")
            .statement()
            .await;
        ServerGroup::query().filter(ServerGroup::id.eq(id)).delete().await?;
        Ok(())
    })
    .await
}
