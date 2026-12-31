use crate::models::{
    AccessKey, Node, NodeAliveUser, NodeExtra, PlanExtra, ServerGroup, ServerRoute, StatServer, StatUserDevice,
    Subscription, TrafficLog, TrafficReport, TunnelMap, UserGroup, UserGroupUsage, UserProfile,
};
use crate::services::{access, node_crypto, settings};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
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
use std::sync::OnceLock;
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

const MIHOMO_CATALOG_RAW: &str = include_str!("../../resources/rules/mihomo_protocols.json");
static MIHOMO_CATALOG_CACHE: OnceLock<Value> = OnceLock::new();

pub const BYTES_PER_GB: i64 = 1_073_741_824;

pub fn normalize_protocol(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "v2ray" => "vmess".into(),
        "ss" => "shadowsocks".into(),
        "hysteria2" => "hysteria".into(),
        other => other.to_owned(),
    }
}

pub fn is_supported_protocol(proto: &str) -> bool {
    let p = normalize_protocol(proto);
    CORE_PROTOCOLS.contains(&p.as_str()) || MIHOMO_PROTOCOLS.contains(&p.as_str())
}

pub fn protocol_catalog() -> Value {
    MIHOMO_CATALOG_CACHE
        .get_or_init(|| {
            serde_json::from_str::<Value>(MIHOMO_CATALOG_RAW)
                .unwrap_or_else(|_| json!({ "version": 1, "protocols": {} }))
        })
        .clone()
}

pub fn val_to_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f.round() as i64))
        .or_else(|| {
            v.as_str().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| {
                s.parse::<i64>().ok().or_else(|| {
                    s.parse::<f64>()
                        .ok()
                        .filter(|f| f.is_finite())
                        .map(|f| f.round() as i64)
                })
            })
        })
}

pub fn val_to_u64(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|&n| n >= 0).map(|n| n as u64))
        .or_else(|| {
            v.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f.round() as u64)
        })
        .or_else(|| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<u64>().ok())
        })
}

pub fn val_to_bool(v: &Value) -> Option<bool> {
    if let Some(b) = v.as_bool() {
        return Some(b);
    }
    if let Some(n) = v.as_i64() {
        return Some(n != 0);
    }
    if let Some(s) = v.as_str() {
        return match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        };
    }
    None
}

fn format_host_bracket(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') && !trimmed.ends_with(']') {
        format!("[{trimmed}]")
    } else {
        trimmed.to_owned()
    }
}

fn parse_string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| if item.is_number() { Some(item.to_string()) } else { None })
            })
            .collect(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Vec::new();
            }
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
                return parse_string_list(&Value::Array(arr));
            }
            trimmed
                .split([',', '\n', '\r'])
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        }
        _ => Vec::new(),
    }
}

fn normalize_xhttp_settings(val: &Value, for_node: bool) -> Value {
    let Some(obj) = val.as_object() else {
        return val.clone();
    };
    let mut out = Map::new();
    for (k, v) in obj {
        if let Value::String(s) = v {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                continue;
            }
            if for_node
                && matches!(
                    k.as_str(),
                    "scMaxEachPostBytes" | "scMinPostsIntervalMs" | "scMaxBufferedPosts" | "scStreamUpServerSecs"
                )
                && let Ok(n) = trimmed.parse::<i64>()
            {
                out.insert(k.clone(), json!(n));
                continue;
            }
            if for_node && matches!(k.as_str(), "noGRPCHeader" | "noSSEHeader" | "keepAlivePeriod") {
                if trimmed.eq_ignore_ascii_case("true") || trimmed == "1" {
                    out.insert(k.clone(), json!(true));
                    continue;
                } else if trimmed.eq_ignore_ascii_case("false") || trimmed == "0" {
                    out.insert(k.clone(), json!(false));
                    continue;
                }
            }
        }
        if v.is_object() {
            let nested = normalize_xhttp_settings(v, for_node);
            if nested.as_object().is_some_and(|m| !m.is_empty()) {
                out.insert(k.clone(), nested);
            }
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

fn encryption_defaults(settings: &mut Value) {
    if !settings.is_object() {
        *settings = json!({});
    }
    let obj = settings.as_object_mut().expect("object");
    let mode_empty = obj
        .get("mode")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty());
    if mode_empty {
        obj.insert("mode".into(), json!("native"));
    }
    let rtt_empty = obj
        .get("rtt")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty());
    if rtt_empty {
        obj.insert("rtt".into(), json!("1rtt"));
    }
    let rtt = obj.get("rtt").and_then(Value::as_str).unwrap_or("1rtt").to_owned();
    if rtt == "1rtt" {
        obj.insert("ticket".into(), json!("0s"));
    } else if obj
        .get("ticket")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty())
    {
        obj.insert("ticket".into(), json!("600s"));
    }
}

fn coerce_tls_settings_for_node(tls_s: &Value) -> Value {
    let mut out = tls_s.clone();
    if let Some(obj) = out.as_object_mut() {
        for k in ["xver", "server_port"] {
            if let Some(v) = obj.get(k)
                && !v.is_string()
                && !v.is_null()
            {
                obj.insert(k.into(), Value::String(v.to_string()));
            }
        }
    }
    out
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
            .map(|arr| arr.into_iter().filter_map(|v| val_to_u64(&v)).collect())
            .unwrap_or_default()
    }

    pub fn route_ids(&self) -> Vec<u64> {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str::<Vec<Value>>(&e.route_ids).ok())
            .map(|arr| arr.into_iter().filter_map(|v| val_to_u64(&v)).collect())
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
        self.extra.as_ref().map(|e| e.tls).unwrap_or(0)
    }

    pub fn tls_settings(&self) -> Value {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.tls_settings).ok())
            .unwrap_or_else(|| json!({}))
    }

    pub fn encryption_settings(&self) -> Value {
        self.extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.encryption_settings).ok())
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

    pub fn port_display(&self) -> Value {
        let ps = self.protocol_settings();
        if let Some(raw) = ps
            .get("port_raw")
            .and_then(Value::as_str)
            .filter(|s| s.contains('-') || s.contains(','))
        {
            return json!(raw);
        }
        json!(self.node.port)
    }

    pub fn effective_server_port(&self) -> i32 {
        self.extra
            .as_ref()
            .map(|e| {
                if e.server_port > 0 {
                    e.server_port
                } else {
                    self.node.port
                }
            })
            .unwrap_or(self.node.port)
    }

    pub fn is_allow_insecure(&self) -> bool {
        let ps = self.protocol_settings();
        let tls_s = self.tls_settings();
        ps.get("allow_insecure")
            .or_else(|| ps.get("insecure"))
            .or_else(|| tls_s.get("allow_insecure"))
            .or_else(|| tls_s.get("allowInsecure"))
            .and_then(val_to_bool)
            .unwrap_or(false)
    }

    pub fn effective_sni(&self) -> String {
        let ps = self.protocol_settings();
        let tls_s = self.tls_settings();
        tls_s
            .get("server_name")
            .or_else(|| tls_s.get("serverName"))
            .or_else(|| ps.get("server_name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.node.host)
            .to_owned()
    }

    pub fn to_admin_json(&self) -> Value {
        self.to_admin_json_with_parent(None)
    }

    pub fn to_admin_json_with_parent(&self, parent: Option<&FullNode>) -> Value {
        let now = laravel::now().timestamp().as_second();
        let extra = self.extra.as_ref();
        let telemetry = parent.unwrap_or(self);
        let t_extra = telemetry.extra.as_ref();
        let last_check_at = telemetry.node.seen;
        let last_push_at = t_extra.map(|e| e.last_push_at).unwrap_or(0);
        let online_count = t_extra.map(|e| e.online_count).unwrap_or(0);
        let online = last_check_at > 0 && now - last_check_at <= 300;
        let load_raw = t_extra.map(|e| e.load_status.as_str()).unwrap_or("");
        let parsed_load = serde_json::from_str::<Value>(load_raw).ok().filter(|v| {
            v.is_object()
                && !v.as_object().is_some_and(Map::is_empty)
                && v["updated_at"].as_i64().is_some_and(|ts| now.saturating_sub(ts) < 300)
        });
        let proto = normalize_protocol(&self.node.protocol);
        let ps = self.protocol_settings();
        let is_mihomo = MIHOMO_PROTOCOLS.contains(&proto.as_str());
        let managed = if is_mihomo {
            ps.get("managed").and_then(val_to_bool).unwrap_or(false)
        } else {
            true
        };
        let available_status = if is_mihomo && !managed {
            Value::Null
        } else {
            let serving = parsed_load
                .as_ref()
                .and_then(|l| l.pointer("/node/serving"))
                .and_then(val_to_bool);
            let node_err = parsed_load
                .as_ref()
                .and_then(|l| l.pointer("/node/error"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if last_check_at == 0 || now - last_check_at > 300 || serving == Some(false) {
                json!(0)
            } else if last_push_at == 0 || now - last_push_at > 300 || node_err {
                json!(1)
            } else {
                json!(2)
            }
        };

        let show_int = i32::from(extra.map(|e| e.show).unwrap_or(self.node.enabled));
        let net_s = self.network_settings();
        let tls_s = self.tls_settings();
        let enc_s = self.encryption_settings();
        let mut obj = Map::new();
        obj.insert("id".into(), json!(self.node.id));
        obj.insert("plan_id".into(), json!(self.node.plan_id));
        obj.insert("name".into(), json!(self.node.name));
        obj.insert("type".into(), json!(proto));
        obj.insert("protocol".into(), json!(proto));
        obj.insert("host".into(), json!(self.node.host));
        obj.insert("port".into(), self.port_display());
        obj.insert("server_port".into(), json!(self.effective_server_port()));
        obj.insert("show".into(), json!(show_int));
        obj.insert("enabled".into(), json!(self.node.enabled));
        obj.insert(
            "group_id".into(),
            json!(self.group_ids().into_iter().map(|g| g.to_string()).collect::<Vec<_>>()),
        );
        obj.insert(
            "route_id".into(),
            json!(self.route_ids().into_iter().map(|r| r.to_string()).collect::<Vec<_>>()),
        );
        obj.insert("parent_id".into(), json!(extra.and_then(|e| e.parent_id)));
        obj.insert(
            "rate".into(),
            json!(extra.map(|e| e.rate.clone()).unwrap_or_else(|| "1".into())),
        );
        obj.insert("tags".into(), json!(self.tags()));
        obj.insert("network".into(), json!(self.network()));
        obj.insert("network_settings".into(), net_s.clone());
        obj.insert("tls".into(), json!(self.tls()));
        obj.insert("tls_settings".into(), tls_s.clone());
        obj.insert(
            "encryption".into(),
            json!(extra.map(|e| e.encryption.clone()).unwrap_or_default()),
        );
        obj.insert("encryption_settings".into(), enc_s);
        obj.insert("flow".into(), json!(extra.map(|e| e.flow.clone()).unwrap_or_default()));
        obj.insert(
            "cipher".into(),
            json!(extra.map(|e| e.cipher.clone()).unwrap_or_default()),
        );
        obj.insert("protocol_settings".into(), ps.clone());
        obj.insert("sort".into(), json!(extra.map(|e| e.sort).unwrap_or(0)));
        obj.insert("online".into(), json!(online_count));
        obj.insert("is_online".into(), json!(i32::from(online)));
        obj.insert("available_status".into(), available_status);
        obj.insert("last_check_at".into(), json!(last_check_at));
        obj.insert("last_push_at".into(), json!(last_push_at));
        obj.insert("load_status".into(), parsed_load.unwrap_or(Value::Null));
        obj.insert("created_at".into(), json!(self.node.created_at.as_second()));
        obj.insert("updated_at".into(), json!(self.node.updated_at.as_second()));

        // VMess camelCase aliases required by Umi Admin's Edit modal
        if proto == "vmess" {
            obj.insert("networkSettings".into(), net_s);
            obj.insert("tlsSettings".into(), tls_s);
            obj.insert(
                "ruleSettings".into(),
                ps.get("ruleSettings").cloned().unwrap_or_else(|| json!({})),
            );
            obj.insert(
                "dnsSettings".into(),
                ps.get("dnsSettings").cloned().unwrap_or(Value::Null),
            );
        }

        // Unpack all protocol-specific fields to top level so every Umi Edit drawer works seamlessly
        if let Some(ps_map) = ps.as_object() {
            for (k, v) in ps_map {
                if matches!(k.as_str(), "port_raw" | "ruleSettings" | "dnsSettings") {
                    continue;
                }
                if k == "padding_scheme" && matches!(proto.as_str(), "anytls" | "v2node") {
                    let s = if v.is_string() {
                        v.clone()
                    } else {
                        Value::String(serde_json::to_string(v).unwrap_or_else(|_| "[]".into()))
                    };
                    obj.insert(k.clone(), s);
                    continue;
                }
                if k == "protocol" && proto == "v2node" {
                    obj.insert("protocol".into(), v.clone());
                    continue;
                }
                if !obj.contains_key(k) {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }

        if proto == "trojan" {
            obj.entry("server_name").or_insert_with(|| json!(self.effective_sni()));
            obj.entry("allow_insecure")
                .or_insert_with(|| json!(i32::from(self.is_allow_insecure())));
        }
        if proto == "hysteria" {
            obj.entry("version").or_insert_with(|| json!(2));
            obj.entry("up_mbps").or_insert_with(|| json!(0));
            obj.entry("down_mbps").or_insert_with(|| json!(0));
            obj.entry("insecure")
                .or_insert_with(|| json!(i32::from(self.is_allow_insecure())));
            obj.entry("server_name").or_insert_with(|| json!(self.effective_sni()));
        }
        if proto == "tuic" {
            obj.entry("congestion_control").or_insert_with(|| json!("cubic"));
            obj.entry("udp_relay_mode").or_insert_with(|| json!("native"));
            obj.entry("disable_sni").or_insert_with(|| json!(0));
            obj.entry("zero_rtt_handshake").or_insert_with(|| json!(0));
            obj.entry("insecure")
                .or_insert_with(|| json!(i32::from(self.is_allow_insecure())));
            obj.entry("server_name").or_insert_with(|| json!(self.effective_sni()));
        }
        if proto == "v2node" {
            let inner = ps
                .get("protocol")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("vless");
            obj.insert("protocol".into(), json!(inner));
            obj.insert(
                "install_command".into(),
                json!(format!(
                    "curl -sSL https://raw.githubusercontent.com/wyx2685/v2node/main/script/install.sh | bash -s -- --node-id {}",
                    self.node.id
                )),
            );
        }
        if is_mihomo {
            obj.entry("managed").or_insert_with(|| json!(managed));
        }
        Value::Object(obj)
    }

    /// Safe subscriber-facing server representation — strips private keys, ECH private keys,
    /// and internal Mihomo managed/gateway credentials.
    pub fn to_user_json(&self) -> Value {
        let mut val = self.to_admin_json();
        if let Some(obj) = val.as_object_mut() {
            obj.remove("load_status");
            obj.remove("install_command");
            obj.remove("protocol_settings");
            obj.remove("gateway_host");
            obj.remove("managed");
            obj.remove("acme_email");
            obj.remove("cert_chain_path");
            obj.remove("cert_key_path");
            for key in ["tls_settings", "tlsSettings"] {
                if let Some(Value::Object(ts)) = obj.get_mut(key) {
                    ts.remove("private_key");
                    ts.remove("ech_key");
                    ts.remove("key_file");
                    ts.remove("cert_file");
                    ts.remove("dns_env");
                }
            }
            if let Some(Value::Object(es)) = obj.get_mut("encryption_settings") {
                es.remove("private_key");
            }
            for secret_k in ["private_key", "private-key", "password", "auth_key", "secret"] {
                obj.remove(secret_k);
            }
        }
        val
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
    let profile_group = UserProfile::first_where(UserProfile::user_id.eq(user_id))
        .await?
        .and_then(|profile| profile.group_id);
    let group = match profile_group {
        Some(id) => Some(id),
        None => PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id))
            .await?
            .and_then(|plan| plan.group_id),
    };
    if let Some(id) = group.filter(|id| *id > 0) {
        base_groups.insert(id as u64);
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
    let mut seen_endpoints: BTreeSet<(String, String, i32)> = BTreeSet::new();
    for mut item in all {
        if item.extra.as_ref().is_some_and(|e| !e.show) || (item.extra.is_none() && !item.node.enabled) {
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
        // Inherit REALITY/encryption/created_at from parent for relay entries
        if let Some(pid) = item.extra.as_ref().and_then(|e| e.parent_id)
            && pid > 0
            && let Some(parent) = by_id.get(&(pid as u64))
            && let Some(ref pextra) = parent.extra
            && let Some(ref mut extra) = item.extra
        {
            item.node.created_at = parent.node.created_at;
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
        let dedup_key = (
            effective_protocol(&item),
            item.node.host.trim().to_ascii_lowercase(),
            item.node.port,
        );
        if !dedup_key.1.is_empty() && !seen_endpoints.insert(dedup_key) {
            continue;
        }
        result.push(item);
    }
    Ok(result)
}

pub async fn authorize_node(node_id: u64, node_type: &str, token: &str) -> laravel::Result<FullNode> {
    let proto = normalize_protocol(node_type);
    // Do NOT require `enabled == true` here: hidden nodes (show = 0) must still connect to
    // V2bX so admins can verify online status before publishing them to subscribers.
    let node = Node::find(node_id).await?.ok_or_else(|| laravel::abort(403))?;
    let node_proto = normalize_protocol(&node.protocol);
    let proto_ok = node_proto == proto || node_proto == "v2node" || proto == "v2node";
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

async fn load_routes_for_node(full: &FullNode) -> laravel::Result<Vec<Value>> {
    let route_ids = full.route_ids();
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
    Ok(routes)
}

pub async fn legacy_config(full: &FullNode, api_port: u16) -> laravel::Result<Value> {
    let port = full.effective_server_port();
    let ps = full.protocol_settings();
    let tls = full.tls_settings();
    if normalize_protocol(&full.node.protocol) == "trojan" {
        let sni = ps["server_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&full.node.host);
        return Ok(json!({
            "run_type":"server","local_addr":"0.0.0.0","local_port":port,
            "remote_addr":"www.taobao.com","remote_port":80,"password":[],
            "ssl":{"cert":"/root/.cert/server.crt","key":"/root/.cert/server.key","sni":sni},
            "api":{"enabled":true,"api_addr":"127.0.0.1","api_port":api_port}
        }));
    }
    let level = if settings::get_bool("server_log_enable", false).await? {
        "debug"
    } else {
        "none"
    };
    let network = full.network();
    let mut stream = json!({"network":network});
    let network_settings = full.network_settings();
    if network_settings != json!({})
        && matches!(
            network.as_str(),
            "tcp" | "kcp" | "ws" | "http" | "domainsocket" | "quic" | "grpc"
        )
    {
        let key = if network == "domainsocket" {
            "ds"
        } else {
            network.as_str()
        };
        stream[format!("{key}Settings")] = network_settings;
    }
    if full.tls() != 0 {
        stream["security"] = json!("tls");
        let mut options =
            json!({"certificates":[{"certificateFile":"/root/.cert/server.crt","keyFile":"/root/.cert/server.key"}]});
        if let Some(name) = tls.get("serverName").or_else(|| tls.get("server_name")) {
            options["serverName"] = name.clone();
        }
        if let Some(allow) = tls
            .get("allowInsecure")
            .or_else(|| tls.get("allow_insecure"))
            .and_then(val_to_bool)
        {
            options["allowInsecure"] = json!(allow);
        }
        stream["tlsSettings"] = options;
    }
    let mut rules = vec![json!({"type":"field","inboundTag":"api","outboundTag":"api"})];
    for kind in ["domain", "protocol"] {
        let raw = settings::get_or(&format!("server_v2ray_{kind}"), "").await?;
        let mut values: Vec<_> = raw.lines().filter(|l| !l.is_empty()).map(|l| json!(l)).collect();
        if let Some(local) = ps["ruleSettings"][kind].as_array() {
            values.extend(
                local
                    .iter()
                    .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    .cloned(),
            );
        }
        if !values.is_empty() {
            rules.push(json!({"type":"field",(kind):values,"outboundTag":"block"}));
        }
    }
    let mut dns = ps
        .get("dnsSettings")
        .filter(|d| d.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(servers) = dns.get_mut("servers").and_then(Value::as_array_mut) {
        servers.extend([json!("1.1.1.1"), json!("localhost")]);
    }
    let outbound = if dns == json!({}) {
        json!({})
    } else {
        json!({"domainStrategy":"UseIP"})
    };
    Ok(json!({
        "log":{"loglevel":level,"access":"access.log","error":"error.log"},
        "api":{"services":["HandlerService","StatsService"],"tag":"api"},"dns":dns,"stats":{},
        "inbounds":[
            {"port":port,"protocol":"vmess","settings":{"clients":[]},"sniffing":{"enabled":rules.len()>1,"destOverride":["http","tls"]},"streamSettings":stream,"tag":"proxy"},
            {"listen":"127.0.0.1","port":api_port,"protocol":"dokodemo-door","settings":{"address":"0.0.0.0"},"tag":"api"}
        ],
        "outbounds":[{"protocol":"freedom","settings":outbound},{"protocol":"blackhole","settings":{},"tag":"block"}],
        "routing":{"rules":rules},
        "policy":{"levels":{"0":{"handshake":4,"connIdle":300,"uplinkOnly":5,"downlinkOnly":30,"statsUserUplink":true,"statsUserDownlink":true}}}
    }))
}

async fn node_interval(key: &str, minimum: i64) -> laravel::Result<i64> {
    let seconds = settings::get_i64(key, 60).await?;
    Ok(if seconds <= 0 { 60 } else { seconds.max(minimum) })
}

pub async fn build_uniproxy_config(full: &FullNode) -> laravel::Result<Value> {
    let proto = normalize_protocol(&full.node.protocol);
    if proto == "v2node" {
        return build_v2node_config(full).await;
    }

    let pull = node_interval("server_pull_interval", 5).await?;
    let push = node_interval("server_push_interval", 10).await?;
    let min_report = settings::get_i64("server_node_report_min_traffic", 0).await?;
    let min_online = settings::get_i64("server_device_online_min_traffic", 0).await?;
    let server_port = full.effective_server_port();
    let net = full.network();
    let mut net_s = full.network_settings();
    if net == "xhttp" && matches!(proto.as_str(), "vmess" | "vless") {
        net_s = normalize_xhttp_settings(&net_s, true);
    }
    let ps = full.protocol_settings();
    let created_ts = full.node.created_at.as_second();

    let mut payload = json!({
        "server_port": server_port,
        "base_config": {
            "push_interval": push,
            "pull_interval": pull,
            "node_report_min_traffic": min_report,
            "device_online_min_traffic": min_online,
        }
    });

    if matches!(
        proto.as_str(),
        "vmess" | "vless" | "trojan" | "tuic" | "hysteria" | "anytls"
    ) {
        payload["host"] = json!(full.node.host);
    }
    if matches!(proto.as_str(), "vmess" | "vless" | "trojan") {
        payload["network"] = json!(net);
        payload["networkSettings"] = net_s;
    }
    if matches!(proto.as_str(), "trojan" | "tuic" | "hysteria" | "anytls") {
        let tls = full.tls_settings();
        payload["server_name"] = ps
            .get("server_name")
            .or_else(|| tls.get("server_name"))
            .cloned()
            .unwrap_or(Value::Null);
    }

    match proto.as_str() {
        "trojan" => {}
        "vless" => {
            payload["tls"] = json!(full.tls());
            payload["tls_settings"] = coerce_tls_settings_for_node(&full.tls_settings());
            let enc = full
                .extra
                .as_ref()
                .map(|e| e.encryption.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "none".into());
            payload["encryption"] = json!(enc);
            payload["encryption_settings"] = full.encryption_settings();
            payload["flow"] = json!(full.extra.as_ref().map(|e| e.flow.clone()).unwrap_or_default());
        }
        "shadowsocks" => {
            let cipher = full
                .extra
                .as_ref()
                .map(|e| e.cipher.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "aes-256-gcm".into());
            payload["cipher"] = json!(cipher);
            if matches!(cipher.as_str(), "2022-blake3-aes-128-gcm" | "2022-blake3-aes-256-gcm") {
                let key_len = if cipher == "2022-blake3-aes-128-gcm" { 16 } else { 32 };
                payload["server_key"] = json!(node_crypto::server_key(created_ts, key_len));
            }
            payload["obfs"] = ps.get("obfs").cloned().unwrap_or(Value::Null);
            payload["obfs_settings"] = ps.get("obfs_settings").cloned().unwrap_or_else(|| json!({}));
        }
        "hysteria" => {
            let version = ps.get("version").and_then(val_to_i64).unwrap_or(2);
            let up_mbps = ps.get("up_mbps").and_then(val_to_i64).unwrap_or(0);
            let down_mbps = ps.get("down_mbps").and_then(val_to_i64).unwrap_or(0);
            let obfs = ps.get("obfs").and_then(Value::as_str).unwrap_or("").to_owned();
            let obfs_pw = ps
                .get("obfs_password")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    if !obfs.is_empty() {
                        node_crypto::server_key(created_ts, 16)
                    } else {
                        String::new()
                    }
                });
            payload["version"] = json!(version);
            payload["up_mbps"] = json!(up_mbps);
            payload["down_mbps"] = json!(down_mbps);
            if version == 1 {
                payload["obfs"] = if obfs_pw.is_empty() {
                    Value::Null
                } else {
                    json!(obfs_pw)
                };
            } else {
                payload["obfs"] = if obfs.is_empty() { Value::Null } else { json!(obfs) };
                payload["ignore_client_bandwidth"] = json!(up_mbps == 0 && down_mbps == 0);
                payload["obfs-password"] = json!((!obfs_pw.is_empty()).then_some(obfs_pw));
            }
        }
        "tuic" => {
            payload["congestion_control"] = ps
                .get("congestion_control")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| json!(s))
                .unwrap_or_else(|| json!("cubic"));
            payload["zero_rtt_handshake"] = json!(ps.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false));
        }
        "anytls" => {
            payload["tls"] = json!(full.tls());
            payload["tls_settings"] = coerce_tls_settings_for_node(&full.tls_settings());
            let pad = ps
                .get("padding_scheme")
                .map(|v| {
                    if v.is_array() {
                        v.clone()
                    } else if let Some(s) = v.as_str() {
                        serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!([]))
                    } else {
                        json!([])
                    }
                })
                .unwrap_or_else(|| json!([]));
            payload["padding_scheme"] = pad;
        }
        "mdns" => {
            let domain = ps.get("domain").map(parse_string_list).unwrap_or_default();
            payload["domain"] = json!(domain);
            payload["encryption_method"] = json!(ps.get("encryption_method").and_then(val_to_i64).unwrap_or(0));
            payload["encryption_key"] = ps
                .get("encryption_key")
                .and_then(Value::as_str)
                .map(|s| json!(s))
                .unwrap_or_else(|| json!(""));
            payload["node_secret"] = json!(node_crypto::server_key(created_ts, 32));
        }
        "trusttunnel" => {
            payload["hostname"] = json!(
                ps.get("hostname")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&full.node.host)
            );
            payload["cert_type"] = json!(
                ps.get("cert_type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("self-signed")
            );
            for k in ["acme_email", "cert_chain_path", "cert_key_path", "upstream_protocol"] {
                payload[k] = ps[k].clone();
            }
            payload["has_ipv6"] = json!(ps.get("has_ipv6").and_then(val_to_bool).unwrap_or(false));
        }
        other if MIHOMO_PROTOCOLS.contains(&other) => {
            payload["protocol"] = json!(other);
            payload["tls"] = json!(full.tls());
            if let Some(obj) = ps.as_object() {
                for (k, v) in obj {
                    if matches!(k.as_str(), "port_raw" | "managed") {
                        continue;
                    }
                    payload[k] = v.clone();
                }
            }
            payload["options"] = ps;
        }
        _ => {
            payload["tls"] = json!(full.tls());
        }
    }

    let routes = load_routes_for_node(full).await?;
    if !routes.is_empty() {
        payload["routes"] = json!(routes);
    }
    Ok(payload)
}

/// Configuration requested by V2 nodes.
pub async fn build_v2node_config(full: &FullNode) -> laravel::Result<Value> {
    let pull = node_interval("server_pull_interval", 5).await?;
    let push = node_interval("server_push_interval", 10).await?;
    let min_report = settings::get_i64("server_node_report_min_traffic", 0).await?;
    let min_online = settings::get_i64("server_device_online_min_traffic", 0).await?;
    let ps = full.protocol_settings();
    let inner = ps
        .get("protocol")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("vless")
        .to_ascii_lowercase();
    let net = full.network();
    let net_s = full.network_settings();
    let created_ts = full.node.created_at.as_second();
    let cipher = full
        .extra
        .as_ref()
        .map(|e| e.cipher.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let up_mbps = ps.get("up_mbps").and_then(val_to_i64).unwrap_or(0);
    let down_mbps = ps.get("down_mbps").and_then(val_to_i64).unwrap_or(0);
    let enc = full
        .extra
        .as_ref()
        .map(|e| e.encryption.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let es = full.encryption_settings();
    let pad = ps
        .get("padding_scheme")
        .map(|v| {
            if v.is_array() {
                v.clone()
            } else if let Some(s) = v.as_str() {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!([]))
            } else {
                json!([])
            }
        })
        .unwrap_or_else(|| json!([]));

    let mut payload = json!({
        "protocol": inner,
        "listen_ip": ps.get("listen_ip").and_then(Value::as_str).unwrap_or("0.0.0.0"),
        "server_port": full.effective_server_port(),
        "network": net,
        "network_settings": net_s,
        "tls": full.tls(),
        "tls_settings": full.tls_settings(),
        "flow": full.extra.as_ref().map(|e| e.flow.clone()).unwrap_or_default(),
        "encryption": enc,
        "encryption_settings": es,
        "cipher": cipher,
        "up_mbps": up_mbps,
        "down_mbps": down_mbps,
        "ignore_client_bandwidth": up_mbps == 0 && down_mbps == 0,
        "obfs": ps.get("obfs").cloned().unwrap_or(Value::Null),
        "obfs_password": ps.get("obfs_password").cloned().unwrap_or(Value::Null),
        "zero_rtt_handshake": ps.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false),
        "congestion_control": ps.get("congestion_control").and_then(Value::as_str).unwrap_or("cubic"),
        "padding_scheme": pad,
        "base_config": {
            "push_interval": push,
            "pull_interval": pull,
            "node_report_min_traffic": min_report,
            "device_online_min_traffic": min_online,
        },
    });
    if !full.route_ids().is_empty() {
        payload["routes"] = json!(load_routes_for_node(full).await?);
    }
    if matches!(cipher.as_str(), "2022-blake3-aes-128-gcm" | "2022-blake3-aes-256-gcm") {
        let key_len = if cipher == "2022-blake3-aes-128-gcm" { 16 } else { 32 };
        payload["server_key"] = json!(node_crypto::server_key(created_ts, key_len));
    }
    Ok(payload)
}

pub async fn eligible_users_for_node(full: &FullNode) -> laravel::Result<Vec<Value>> {
    let now = laravel::now().timestamp().as_second();
    // Collect groups from this node AND any child relay nodes pointing to it.
    let mut node_groups: BTreeSet<u64> = full.group_ids().into_iter().collect();
    let child_extras = NodeExtra::query()
        .filter(NodeExtra::parent_id.eq(Some(full.node.id as i64)))
        .get()
        .await?;
    for ch in child_extras {
        if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&ch.group_ids) {
            node_groups.extend(arr.into_iter().filter_map(|v| val_to_u64(&v)));
        }
    }

    let subs = Subscription::query()
        .filter(Subscription::expires.gt(now) | Subscription::expires.eq(0_i64))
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

    // Hoist plan groups, sellable groups, and user group grants out of the per-user loop (no N+1).
    let plan_groups: BTreeMap<u64, Option<i64>> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.plan_id, p.group_id))
        .collect();
    let sellable: BTreeSet<u64> = ServerGroup::query()
        .filter(ServerGroup::addon_enabled.eq(true) & ServerGroup::price_per_gb.gt(0_i64))
        .get()
        .await?
        .into_iter()
        .map(|g| g.id)
        .collect();
    let mut grants_by_user: BTreeMap<u64, Vec<UserGroup>> = BTreeMap::new();
    for g in UserGroup::query().get().await? {
        if let Some(exp) = g.expired_at
            && exp <= now
        {
            continue;
        }
        grants_by_user.entry(g.user_id).or_default().push(g);
    }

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
            let group = profile
                .and_then(|p| p.group_id)
                .or_else(|| plan_groups.get(&sub.plan_id).copied().flatten());
            let mut match_found = group.is_some_and(|id| id > 0 && node_groups.contains(&(id as u64)));
            if !match_found && let Some(grants) = grants_by_user.get(&sub.user_id) {
                let mut cached_bal: Option<i64> = None;
                for g in grants {
                    if !node_groups.contains(&g.group_id) {
                        continue;
                    }
                    if !sellable.contains(&g.group_id) || !g.is_paid {
                        match_found = true;
                        break;
                    }
                    let bal = match cached_bal {
                        Some(b) => b,
                        None => {
                            let b = crate::services::billing::balance(sub.user_id).await.unwrap_or(0);
                            cached_bal = Some(b);
                            b
                        }
                    };
                    if bal > 0 {
                        match_found = true;
                        break;
                    }
                }
            }
            match_found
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
    let max_bytes = i64::MAX / (rate.ceil() as i64).max(1);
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
            laravel::abort_if(raw_bytes > max_bytes, 422)?;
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

fn node_load(payload: &Value, ua: Option<&str>, now: i64) -> Option<Value> {
    let cpu = payload.get("cpu").filter(|v| !v.is_null())?;
    let cpu = cpu.as_f64().or_else(|| cpu.as_str()?.parse::<f64>().ok()).unwrap_or(0.);
    let version = ua.map(str::trim).and_then(|s| s.strip_prefix("V2bX/")).filter(|v| {
        let digits = v.strip_prefix('v').unwrap_or(v);
        digits.len() <= 32
            && digits.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && digits.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    });
    let pair = |v: &Value| {
        if v.is_object() || v.is_array() {
            json!({"total":val_to_i64(&v["total"]).unwrap_or(0),"used":val_to_i64(&v["used"]).unwrap_or(0)})
        } else {
            Value::Null
        }
    };
    let health = payload
        .get("node")
        .filter(|v| v.is_object() || v.is_array())
        .map(|node| {
            let error = node["error"]
                .as_str()
                .unwrap_or_default()
                .split(|c: char| c.is_ascii_control())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let error: String = error.trim().chars().take(300).collect();
            json!({
                "serving":val_to_bool(&node["serving"]).unwrap_or(false),
                "users":val_to_i64(&node["users"]).unwrap_or(0).max(0),
                "error":(!error.is_empty()).then_some(error),
            })
        });
    Some(json!({
        "cpu": (cpu*10.).round()/10.,
        "mem": pair(&payload["mem"]), "swap": pair(&payload["swap"]), "disk": pair(&payload["disk"]),
        "version":version,"node":health,"updated_at":now,
    }))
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
    if let Some(mut extra) = NodeExtra::first_where(NodeExtra::node_id.eq(node_id)).await? {
        if let Some(load) = node_load(payload, ua, now) {
            update!(extra {
                load_status: &load.to_string(),
                reporter_ip: reporter_ip
            })
            .await?;
        } else {
            update!(extra {
                reporter_ip: reporter_ip
            })
            .await?;
        }
    }
    Ok(())
}

pub async fn record_node_alive(node_id: u64, data: &BTreeMap<u64, Vec<String>>) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let day = now - now % 86400;
    // Nodes can still report devices for accounts deleted since their last pull.
    use crate::models::User;
    let mut existing = BTreeSet::new();
    let ids: Vec<_> = data
        .keys()
        .copied()
        .filter(|&id| id > 0 && id <= i64::MAX as u64)
        .collect();
    for batch in ids.chunks(500) {
        let users = User::query().filter(User::id.is_in(batch.to_vec())).get().await?;
        existing.extend(users.into_iter().map(|user| user.id));
    }
    for (&uid, ips) in data {
        if !existing.contains(&uid) {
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
    let push_interval = node_interval("server_push_interval", 10).await?;
    let window = push_interval.saturating_add(40).max(100);
    let cutoff = laravel::now()
        .timestamp()
        .as_second()
        .saturating_sub(window)
        .saturating_sub(1);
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
            let entry = by_user_ips.entry(r.user_id).or_default();
            for raw_ip in ips {
                let ip = raw_ip.split('_').next().unwrap_or(&raw_ip).trim();
                if !ip.is_empty() {
                    entry.insert(ip.to_owned());
                }
            }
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

fn ss_effective_password(full: &FullNode, cipher: &str, uuid: &str) -> String {
    if cipher.contains("2022-blake3") {
        let len = if cipher == "2022-blake3-aes-128-gcm" { 16 } else { 32 };
        let sk = node_crypto::server_key(full.node.created_at.as_second(), len);
        let uk = node_crypto::uuid_to_base64(uuid, len);
        format!("{sk}:{uk}")
    } else {
        uuid.to_owned()
    }
}

fn vless_encryption_string(full: &FullNode) -> String {
    let enc = full
        .extra
        .as_ref()
        .map(|e| e.encryption.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("none");
    if enc != "mlkem768x25519plus" {
        return enc.to_owned();
    }
    let mut es = full.encryption_settings();
    encryption_defaults(&mut es);
    let mode = es.get("mode").and_then(Value::as_str).unwrap_or("native");
    let rtt = es.get("rtt").and_then(Value::as_str).unwrap_or("1rtt");
    let client_pad = es
        .get("client_padding")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let password = es.get("password").and_then(Value::as_str).unwrap_or("");
    let mut parts = vec!["mlkem768x25519plus", mode, rtt];
    if let Some(cp) = client_pad {
        parts.push(cp);
    }
    if !password.is_empty() {
        parts.push(password);
    }
    parts.join(".")
}

fn vmess_effective_cipher(tls: i32, net_s: &Value) -> &'static str {
    if let Some(sec) = net_s.get("security").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return match sec {
            "aes-128-gcm" => "aes-128-gcm",
            "chacha20-poly1305" => "chacha20-poly1305",
            "zero" => "zero",
            "none" => "none",
            _ if tls > 0 => "aes-128-gcm",
            _ => "auto",
        };
    }
    if tls > 0 { "aes-128-gcm" } else { "auto" }
}

pub fn build_uri_line(full: &FullNode, uuid: &str) -> Option<String> {
    let proto = effective_protocol(full);
    let label = utf8_percent_encode(&full.node.name, NON_ALPHANUMERIC).to_string();
    let host = &full.node.host;
    let host_addr = format_host_bracket(host);
    let port = full.node.port;
    let server_port = full.effective_server_port();
    let net = full.network();
    let tls = full.tls();
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let ps = full.protocol_settings();
    let allow_insecure = i32::from(full.is_allow_insecure());
    let sni = full.effective_sni();
    let ws_host = net_s
        .pointer("/headers/Host")
        .or_else(|| net_s.get("host"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let port_raw = ps
        .get("port_raw")
        .and_then(Value::as_str)
        .filter(|s| s.contains('-') || s.contains(','));

    let line = match proto.as_str() {
        "vmess" => {
            let path = net_s
                .get("path")
                .or_else(|| net_s.get("serviceName"))
                .or_else(|| net_s.get("seed"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let net_type = if net == "kcp" {
                net_s.pointer("/header/type").and_then(Value::as_str).unwrap_or("none")
            } else if net == "tcp" && net_s.pointer("/header/type").and_then(Value::as_str) == Some("http") {
                "http"
            } else {
                "none"
            };
            let tls_str = if tls > 0 { "tls" } else { "" };
            let mut payload = json!({
                "v": "2",
                "ps": full.node.name,
                "add": host,
                "port": port.to_string(),
                "id": uuid,
                "aid": "0",
                "scy": vmess_effective_cipher(tls, &net_s),
                "net": net,
                "type": net_type,
                "host": ws_host,
                "path": path,
                "tls": tls_str,
                "sni": sni,
            });
            if tls > 0 && allow_insecure == 1 {
                payload["allowInsecure"] = json!(1);
            }
            if net == "xhttp" {
                if let Some(mode) = net_s.get("mode").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    payload["mode"] = json!(mode);
                }
                if let Some(extra) = net_s.get("extra").filter(|v| !v.is_null()) {
                    payload["extra"] = extra.clone();
                }
            }
            format!("vmess://{}", BASE64_STANDARD.encode(payload.to_string()))
        }
        "vless" => {
            let security = match tls {
                2 => "reality",
                1 => "tls",
                _ => "none",
            };
            let enc = vless_encryption_string(full);
            let mut params = vec![
                format!("encryption={}", utf8_percent_encode(&enc, NON_ALPHANUMERIC)),
                format!("security={security}"),
                format!("type={net}"),
                format!("sni={}", utf8_percent_encode(&sni, NON_ALPHANUMERIC)),
            ];
            if let Some(flow) = full.extra.as_ref().map(|e| e.flow.as_str()).filter(|s| !s.is_empty()) {
                params.push(format!("flow={flow}"));
            }
            if tls == 1 && allow_insecure == 1 {
                params.push("allowInsecure=1".into());
            }
            if tls == 2 {
                if let Some(pbk) = tls_s
                    .get("public_key")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    params.push(format!("pbk={}", utf8_percent_encode(pbk, NON_ALPHANUMERIC)));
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
            if tls == 1
                && let Some(ech_mode) = tls_s.get("ech").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                if ech_mode == "cloudflare" {
                    params.push("ech=cloudflare-ech.com".into());
                } else if let Some(cfg) = tls_s
                    .get("ech_config")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    params.push(format!("ech={}", utf8_percent_encode(cfg, NON_ALPHANUMERIC)));
                }
            }
            if let Some(path) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("path={}", utf8_percent_encode(path, NON_ALPHANUMERIC)));
            }
            if !ws_host.is_empty() {
                params.push(format!("host={}", utf8_percent_encode(ws_host, NON_ALPHANUMERIC)));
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
            if net == "xhttp"
                && let Some(extra) = net_s.get("extra").filter(|v| v.is_object())
            {
                params.push(format!(
                    "extra={}",
                    utf8_percent_encode(&extra.to_string(), NON_ALPHANUMERIC)
                ));
            }
            format!("vless://{uuid}@{host_addr}:{port}?{}#{label}", params.join("&"))
        }
        "trojan" => {
            let mut params = vec![
                "security=tls".to_owned(),
                format!("type={net}"),
                format!("sni={}", utf8_percent_encode(&sni, NON_ALPHANUMERIC)),
            ];
            if allow_insecure == 1 {
                params.push("allowInsecure=1".into());
            }
            if let Some(path) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                params.push(format!("path={}", utf8_percent_encode(path, NON_ALPHANUMERIC)));
            }
            if !ws_host.is_empty() {
                params.push(format!("host={}", utf8_percent_encode(ws_host, NON_ALPHANUMERIC)));
            }
            if let Some(sn) = net_s
                .get("serviceName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                params.push(format!("serviceName={}", utf8_percent_encode(sn, NON_ALPHANUMERIC)));
            }
            if let Some(ech_mode) = tls_s.get("ech").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                if ech_mode == "cloudflare" {
                    params.push("ech=cloudflare-ech.com".into());
                } else if let Some(cfg) = tls_s
                    .get("ech_config")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    params.push(format!("ech={}", utf8_percent_encode(cfg, NON_ALPHANUMERIC)));
                }
            }
            format!("trojan://{uuid}@{host_addr}:{port}?{}#{label}", params.join("&"))
        }
        "shadowsocks" => {
            let cipher = full
                .extra
                .as_ref()
                .map(|e| e.cipher.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("aes-256-gcm");
            let password = ss_effective_password(full, cipher, uuid);
            let userinfo = BASE64_URL_SAFE_NO_PAD.encode(format!("{cipher}:{password}"));
            let mut uri = format!("ss://{userinfo}@{host_addr}:{port}");
            if ps.get("obfs").and_then(Value::as_str) == Some("http") {
                let obfs_s = ps.get("obfs_settings");
                let oh = obfs_s.and_then(|o| o.get("host")).and_then(Value::as_str).unwrap_or("");
                let op = obfs_s
                    .and_then(|o| o.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or("/");
                uri.push_str(&format!("?plugin=obfs-local;obfs=http;obfs-host={oh};path={op}"));
            }
            format!("{uri}#{label}")
        }
        "ssr" => {
            let cipher = ps.get("cipher").and_then(Value::as_str).unwrap_or("aes-256-cfb");
            let protocol = ps.get("protocol").and_then(Value::as_str).unwrap_or("origin");
            let obfs = ps.get("obfs").and_then(Value::as_str).unwrap_or("plain");
            let pw_b64 = BASE64_URL_SAFE_NO_PAD.encode(ps.get("password").and_then(Value::as_str).unwrap_or(uuid));
            let remark_b64 = BASE64_URL_SAFE_NO_PAD.encode(&full.node.name);
            let raw = format!("{host}:{port}:{protocol}:{cipher}:{obfs}:{pw_b64}/?remarks={remark_b64}");
            format!("ssr://{}", BASE64_URL_SAFE_NO_PAD.encode(raw))
        }
        "socks5" => {
            let user = ps.get("username").and_then(Value::as_str).unwrap_or(uuid);
            let pass = ps.get("password").and_then(Value::as_str).unwrap_or(uuid);
            let auth = BASE64_STANDARD.encode(format!("{user}:{pass}"));
            format!("socks://{auth}@{host_addr}:{port}#{label}")
        }
        "http" => {
            let user = ps.get("username").and_then(Value::as_str).unwrap_or(uuid);
            let pass = ps.get("password").and_then(Value::as_str).unwrap_or(uuid);
            let scheme = if tls > 0 { "https" } else { "http" };
            format!("{scheme}://{user}:{pass}@{host_addr}:{port}#{label}")
        }
        "hysteria" => {
            let version = ps.get("version").and_then(val_to_i64).unwrap_or(2);
            let obfs = ps.get("obfs").and_then(Value::as_str).unwrap_or("");
            let obfs_pw = ps.get("obfs_password").and_then(Value::as_str).unwrap_or("");
            let up = ps.get("up_mbps").and_then(val_to_i64).unwrap_or(0);
            let down = ps.get("down_mbps").and_then(val_to_i64).unwrap_or(0);
            if version == 1 {
                let mut params = vec![
                    format!("peer={}", utf8_percent_encode(&sni, NON_ALPHANUMERIC)),
                    format!("insecure={allow_insecure}"),
                    format!("auth={uuid}"),
                    format!("upmbps={up}"),
                    format!("downmbps={down}"),
                ];
                if !obfs_pw.is_empty() {
                    params.push(format!("obfsParam={}", utf8_percent_encode(obfs_pw, NON_ALPHANUMERIC)));
                }
                if let Some(mport) =
                    port_raw.or_else(|| ps.get("ports").and_then(Value::as_str).filter(|s| !s.is_empty()))
                {
                    params.push(format!("mport={mport}"));
                }
                format!("hysteria://{host_addr}:{port}?{}#{label}", params.join("&"))
            } else {
                let mut params = vec![
                    format!("sni={}", utf8_percent_encode(&sni, NON_ALPHANUMERIC)),
                    format!("insecure={allow_insecure}"),
                ];
                if !obfs.is_empty() {
                    params.push(format!("obfs={obfs}"));
                    if !obfs_pw.is_empty() {
                        params.push(format!(
                            "obfs-password={}",
                            utf8_percent_encode(obfs_pw, NON_ALPHANUMERIC)
                        ));
                    }
                }
                if let Some(mport) =
                    port_raw.or_else(|| ps.get("ports").and_then(Value::as_str).filter(|s| !s.is_empty()))
                {
                    params.push(format!("mport={mport}"));
                }
                format!("hysteria2://{uuid}@{host_addr}:{port}?{}#{label}", params.join("&"))
            }
        }
        "tuic" => {
            let cc = ps
                .get("congestion_control")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("cubic");
            let udp_mode = ps
                .get("udp_relay_mode")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("native");
            let disable_sni = i32::from(ps.get("disable_sni").and_then(val_to_bool).unwrap_or(false));
            let zero_rtt = i32::from(ps.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false));
            format!(
                "tuic://{uuid}:{uuid}@{host_addr}:{port}?congestion_control={cc}&udp_relay_mode={udp_mode}&disable_sni={disable_sni}&allow_insecure={allow_insecure}&zero_rtt_handshake={zero_rtt}&alpn=h3&sni={}#{label}",
                utf8_percent_encode(&sni, NON_ALPHANUMERIC)
            )
        }
        "anytls" => {
            let mut params = vec![
                format!("sni={}", utf8_percent_encode(&sni, NON_ALPHANUMERIC)),
                format!("insecure={allow_insecure}"),
                "fp=chrome".to_owned(),
            ];
            if tls == 2
                && let Some(pbk) = tls_s
                    .get("public_key")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            {
                params.push(format!(
                    "security=reality&pbk={}",
                    utf8_percent_encode(pbk, NON_ALPHANUMERIC)
                ));
                if let Some(sid) = tls_s.get("short_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    params.push(format!("sid={sid}"));
                }
            }
            format!("anytls://{uuid}@{host_addr}:{port}?{}#{label}", params.join("&"))
        }
        "wireguard" => {
            let priv_key = ps.get("private-key").and_then(Value::as_str).unwrap_or("");
            let pub_key = ps.get("public-key").and_then(Value::as_str).unwrap_or("");
            let ip = ps.get("ip").and_then(Value::as_str).unwrap_or("10.0.0.2/32");
            let mut params = vec![
                format!("publickey={}", utf8_percent_encode(pub_key, NON_ALPHANUMERIC)),
                format!("address={}", utf8_percent_encode(ip, NON_ALPHANUMERIC)),
            ];
            if let Some(mtu) = ps.get("mtu").and_then(val_to_i64) {
                params.push(format!("mtu={mtu}"));
            }
            format!(
                "wireguard://{}@{host_addr}:{port}?{}#{label}",
                utf8_percent_encode(priv_key, NON_ALPHANUMERIC),
                params.join("&")
            )
        }
        "mdns" => {
            let domains = ps
                .get("domain")
                .map(parse_string_list)
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| vec![host.clone()])
                .join(",");
            let enc = ps.get("encryption_method").and_then(val_to_i64).unwrap_or(0);
            let key = ps.get("encryption_key").and_then(Value::as_str).unwrap_or("");
            let secret = node_crypto::server_key(full.node.created_at.as_second(), 32);
            format!(
                "mdns://{uuid}@{host_addr}:{server_port}?domain={}&enc={enc}&key={}&secret={}#{label}",
                utf8_percent_encode(&domains, NON_ALPHANUMERIC),
                utf8_percent_encode(key, NON_ALPHANUMERIC),
                utf8_percent_encode(&secret, NON_ALPHANUMERIC),
            )
        }
        "trusttunnel" => {
            let hostname = ps.get("hostname").and_then(Value::as_str).unwrap_or(host);
            let cert_type = ps.get("cert_type").and_then(Value::as_str).unwrap_or("self-signed");
            let custom_sni = ps.get("custom_sni").and_then(Value::as_str).unwrap_or("");
            let anti_dpi = ps.get("anti_dpi").and_then(val_to_bool).unwrap_or(false);
            let prefix = ps.get("client_random_prefix").and_then(Value::as_str).unwrap_or("");
            let upstream = ps.get("upstream_protocol").and_then(Value::as_str).unwrap_or("");
            let has_ipv6 = ps.get("has_ipv6").and_then(val_to_bool).unwrap_or(false);
            let dns = ps.get("dns_upstreams").and_then(Value::as_str).unwrap_or("");
            node_crypto::build_trusttunnel_uri(&node_crypto::TrustTunnelUriParams {
                hostname,
                host,
                port: i64::from(server_port),
                uuid,
                name: &full.node.name,
                cert_type,
                custom_sni,
                anti_dpi,
                client_random_prefix: prefix,
                upstream_protocol: upstream,
                has_ipv6,
                dns_upstreams: dns,
            })
        }
        _ => return None,
    };
    Some(line)
}

fn xhttp_clash_opts(net_s: &Value) -> Value {
    let mut out = Map::new();
    if let Some(p) = net_s.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        out.insert("path".into(), json!(p));
    }
    if let Some(h) = net_s.get("host").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        out.insert("host".into(), json!(h));
    }
    if let Some(m) = net_s.get("mode").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        out.insert("mode".into(), json!(m));
    }
    if let Some(extra) = net_s.get("extra").and_then(Value::as_object) {
        for (k, v) in extra {
            let kebab = match k.as_str() {
                "noGRPCHeader" => "no-grpc-header",
                "noSSEHeader" => "no-sse-header",
                "scMaxEachPostBytes" => "sc-max-each-post-bytes",
                "scMinPostsIntervalMs" => "sc-min-posts-interval-ms",
                "scMaxBufferedPosts" => "sc-max-buffered-posts",
                "xPaddingBytes" => "x-padding-bytes",
                _ => k.as_str(),
            };
            out.insert(kebab.into(), v.clone());
        }
    }
    Value::Object(out)
}

fn build_clash_proxy(full: &FullNode, uuid: &str, user_id: u64) -> Option<Value> {
    let proto = effective_protocol(full);
    let net = full.network();
    if matches!(proto.as_str(), "vless" | "vmess") && net == "kcp" {
        return None;
    }
    if proto == "vmess" && net == "xhttp" {
        return None;
    }
    let tls_s = full.tls_settings();
    let net_s = full.network_settings();
    let ps = replace_user_placeholders(&full.protocol_settings(), uuid, user_id);
    let sni = full.effective_sni();
    let skip_verify = full.is_allow_insecure();
    let port_raw = ps
        .get("port_raw")
        .and_then(Value::as_str)
        .filter(|s| s.contains('-') || s.contains(','));

    // Mihomo gateway nodes expose SOCKS5+TLS via gateway_host so upstream credentials are never leaked.
    if MIHOMO_PROTOCOLS.contains(&proto.as_str())
        && matches!(
            proto.as_str(),
            "wireguard" | "gostrelay" | "ssh" | "openvpn" | "tailscale" | "zerotier" | "easytier"
        )
        && let Some(gw_host) = ps
            .get("gateway_host")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return Some(json!({
            "name": full.node.name,
            "type": "socks5",
            "server": gw_host,
            "port": full.effective_server_port(),
            "username": uuid,
            "password": uuid,
            "tls": true,
            "skip-cert-verify": true,
            "udp": true,
        }));
    }

    let obj = match proto.as_str() {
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
                "packet-encoding": "xudp",
            });
            if full.tls() == 1 && skip_verify {
                obj["skip-cert-verify"] = json!(true);
            }
            let enc = vless_encryption_string(full);
            if enc != "none" {
                obj["encryption"] = json!(enc);
            }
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
            match net.as_str() {
                "httpupgrade" => {
                    obj["network"] = json!("ws");
                    let mut ws = json!({
                        "v2ray-http-upgrade": true,
                        "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
                    });
                    if let Some(h) = net_s
                        .get("host")
                        .or_else(|| net_s.pointer("/headers/Host"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        ws["headers"] = json!({ "Host": h });
                    }
                    obj["ws-opts"] = ws;
                }
                "ws" => {
                    obj["network"] = json!("ws");
                    obj["ws-opts"] = net_s;
                }
                "grpc" => {
                    obj["network"] = json!("grpc");
                    obj["grpc-opts"] = json!({
                        "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                    });
                }
                "xhttp" => {
                    obj["network"] = json!("xhttp");
                    obj["xhttp-opts"] = xhttp_clash_opts(&net_s);
                }
                "h2" | "http" => {
                    obj["network"] = json!("h2");
                    obj["h2-opts"] = net_s;
                }
                _ => {
                    obj["network"] = json!(net);
                }
            }
            if let Some(ech_mode) = tls_s.get("ech").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let mut ech = json!({ "enable": true });
                if ech_mode == "custom"
                    && let Some(cfg) = tls_s
                        .get("ech_config")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                {
                    ech["config"] = json!([cfg]);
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
                "cipher": vmess_effective_cipher(full.tls(), &net_s),
                "udp": true,
                "tls": full.tls() > 0,
                "servername": sni,
                "packet-encoding": "xudp",
            });
            if full.tls() > 0 && skip_verify {
                obj["skip-cert-verify"] = json!(true);
            }
            match net.as_str() {
                "httpupgrade" => {
                    obj["network"] = json!("ws");
                    let mut ws = json!({
                        "v2ray-http-upgrade": true,
                        "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
                    });
                    if let Some(h) = net_s
                        .get("host")
                        .or_else(|| net_s.pointer("/headers/Host"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        ws["headers"] = json!({ "Host": h });
                    }
                    obj["ws-opts"] = ws;
                }
                "ws" => {
                    obj["network"] = json!("ws");
                    obj["ws-opts"] = net_s;
                }
                "grpc" => {
                    obj["network"] = json!("grpc");
                    obj["grpc-opts"] = json!({
                        "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                    });
                }
                _ => {
                    obj["network"] = json!(net);
                }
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
                "skip-cert-verify": skip_verify,
                "udp": true,
                "network": net,
            });
            if net == "ws" {
                obj["ws-opts"] = net_s;
            } else if net == "grpc" {
                obj["grpc-opts"] = json!({
                    "grpc-service-name": net_s.get("serviceName").and_then(Value::as_str).unwrap_or("")
                });
            }
            if let Some(ech_mode) = tls_s.get("ech").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                let mut ech = json!({ "enable": true });
                if ech_mode == "custom"
                    && let Some(cfg) = tls_s
                        .get("ech_config")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                {
                    ech["config"] = json!([cfg]);
                }
                obj["ech-opts"] = ech;
            }
            obj
        }
        "shadowsocks" => {
            let cipher = full
                .extra
                .as_ref()
                .map(|e| e.cipher.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("aes-256-gcm");
            json!({
                "name": full.node.name,
                "type": "ss",
                "server": full.node.host,
                "port": full.node.port,
                "cipher": cipher,
                "password": ss_effective_password(full, cipher, uuid),
                "udp": true,
            })
        }
        "hysteria" => {
            let version = ps.get("version").and_then(val_to_i64).unwrap_or(2);
            let up = ps.get("up_mbps").and_then(val_to_i64).unwrap_or(0);
            let down = ps.get("down_mbps").and_then(val_to_i64).unwrap_or(0);
            let mut obj = if version == 1 {
                json!({
                    "name": full.node.name,
                    "type": "hysteria",
                    "server": full.node.host,
                    "port": full.node.port,
                    "auth-str": uuid,
                    "sni": sni,
                    "skip-cert-verify": skip_verify,
                    "up": up,
                    "down": down,
                })
            } else {
                json!({
                    "name": full.node.name,
                    "type": "hysteria2",
                    "server": full.node.host,
                    "port": full.node.port,
                    "password": uuid,
                    "sni": sni,
                    "skip-cert-verify": skip_verify,
                })
            };
            if let Some(obfs) = ps.get("obfs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                obj["obfs"] = json!(obfs);
                if let Some(pw) = ps
                    .get("obfs_password")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    obj["obfs-password"] = json!(pw);
                }
            }
            if let Some(ports) = port_raw.or_else(|| ps.get("ports").and_then(Value::as_str).filter(|s| !s.is_empty()))
            {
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
            "skip-cert-verify": skip_verify,
            "disable-sni": ps.get("disable_sni").and_then(val_to_bool).unwrap_or(false),
            "udp-relay-mode": ps.get("udp_relay_mode").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("native"),
            "reduce-rtt": ps.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false),
            "congestion-controller": ps.get("congestion_control").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("cubic"),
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
                "skip-cert-verify": skip_verify,
                "client-fingerprint": "chrome",
                "alpn": ["h2", "http/1.1"],
                "udp": true,
            });
            if full.tls() == 2 {
                obj["skip-cert-verify"] = json!(false);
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
                .unwrap_or(&sni);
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
                    if matches!(k.as_str(), "port_raw" | "managed" | "gateway_host") {
                        continue;
                    }
                    obj.insert(k.clone(), v.clone());
                }
            }
            if !obj.contains_key("peers") {
                obj.entry("server").or_insert_with(|| json!(full.node.host));
                obj.entry("port").or_insert_with(|| json!(full.node.port));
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
                    if matches!(k.as_str(), "port_raw" | "managed" | "gateway_host") {
                        continue;
                    }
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
    };
    Some(obj)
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
                "max_early_data": 2048,
                "early_data_header_name": "Sec-WebSocket-Protocol",
            });
            if let Some(h) = net_s.get("headers").and_then(Value::as_object) {
                let mut headers = Map::new();
                for (k, v) in h {
                    if k.eq_ignore_ascii_case("host") {
                        if let Some(s) = v.as_str() {
                            headers.insert(k.clone(), json!([s]));
                        } else {
                            headers.insert(k.clone(), v.clone());
                        }
                    } else {
                        headers.insert(k.clone(), v.clone());
                    }
                }
                if !headers.is_empty() {
                    tr["headers"] = Value::Object(headers);
                }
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
        "httpupgrade" => {
            let mut tr = json!({
                "type": "httpupgrade",
                "path": net_s.get("path").and_then(Value::as_str).unwrap_or("/"),
            });
            if let Some(h) = net_s
                .get("host")
                .or_else(|| net_s.pointer("/headers/Host"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                tr["host"] = json!(h);
            }
            Some(tr)
        }
        _ => None,
    }
}

fn build_singbox_outbound(full: &FullNode, uuid: &str, is_hiddify: bool) -> Option<Value> {
    let proto = effective_protocol(full);
    let net = full.network();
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
    let insecure = full.is_allow_insecure();
    let sni = if full.tls() == 2 {
        tls_s
            .get("server_name")
            .or_else(|| tls_s.get("serverName"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&full.node.host)
            .to_owned()
    } else {
        full.effective_sni()
    };
    let fp = tls_s
        .get("fingerprint")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("chrome");
    let mut tls_block = if full.tls() == 2 {
        json!({
            "enabled": true,
            "server_name": sni,
            "insecure": false,
            "utls": {
                "enabled": true,
                "fingerprint": fp,
            },
            "reality": {
                "enabled": true,
                "public_key": tls_s.get("public_key").and_then(Value::as_str).unwrap_or(""),
                "short_id": tls_s.get("short_id").and_then(Value::as_str).unwrap_or(""),
            }
        })
    } else if full.tls() == 1 {
        json!({
            "enabled": true,
            "server_name": sni,
            "insecure": insecure,
            "utls": {
                "enabled": true,
                "fingerprint": fp,
            },
        })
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

    let mut out = match proto.as_str() {
        "vless" => {
            let mut ob = json!({
                "type": "vless",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "uuid": uuid,
                "packet_encoding": "xudp",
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
                "security": vmess_effective_cipher(full.tls(), &net_s),
                "alter_id": 0,
                "packet_encoding": "xudp",
                "tls": tls_block,
            });
            if let Some(tr) = transport {
                ob["transport"] = tr;
            }
            ob
        }
        "trojan" => {
            let mut trojan_tls = tls_block;
            trojan_tls["enabled"] = json!(true);
            if trojan_tls.get("server_name").is_none() {
                trojan_tls["server_name"] = json!(sni);
            }
            if trojan_tls.get("insecure").is_none() {
                trojan_tls["insecure"] = json!(insecure);
            }
            let mut ob = json!({
                "type": "trojan",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "password": uuid,
                "tls": trojan_tls,
            });
            if let Some(tr) = transport {
                ob["transport"] = tr;
            }
            ob
        }
        "shadowsocks" => {
            let cipher = full
                .extra
                .as_ref()
                .map(|e| e.cipher.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("aes-256-gcm");
            json!({
                "type": "shadowsocks",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "method": cipher,
                "password": ss_effective_password(full, cipher, uuid),
            })
        }
        "hysteria" => {
            let version = ps.get("version").and_then(val_to_i64).unwrap_or(2);
            let mut ob = if version == 1 {
                json!({
                    "type": "hysteria",
                    "tag": full.node.name,
                    "server": full.node.host,
                    "server_port": full.node.port,
                    "auth_str": uuid,
                    "up_mbps": ps.get("up_mbps").and_then(val_to_i64).unwrap_or(0),
                    "down_mbps": ps.get("down_mbps").and_then(val_to_i64).unwrap_or(0),
                    "tls": { "enabled": true, "server_name": sni, "insecure": insecure },
                })
            } else {
                let mut h2 = json!({
                    "type": "hysteria2",
                    "tag": full.node.name,
                    "server": full.node.host,
                    "server_port": full.node.port,
                    "password": uuid,
                    "tls": { "enabled": true, "server_name": sni, "insecure": insecure },
                });
                if let Some(obfs) = ps.get("obfs").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    h2["obfs"] = json!({
                        "type": obfs,
                        "password": ps.get("obfs_password").and_then(Value::as_str).unwrap_or(""),
                    });
                }
                h2
            };
            if let Some(raw_ports) = ps
                .get("port_raw")
                .and_then(Value::as_str)
                .filter(|s| s.contains('-') || s.contains(','))
            {
                let ranges: Vec<String> = raw_ports
                    .split(',')
                    .map(|p| p.trim().replace('-', ":"))
                    .filter(|p| !p.is_empty())
                    .collect();
                if !ranges.is_empty() {
                    ob["server_ports"] = json!(ranges);
                }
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
            "congestion_control": ps.get("congestion_control").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("cubic"),
            "udp_relay_mode": ps.get("udp_relay_mode").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("native"),
            "zero_rtt_handshake": ps.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false),
            "tls": {
                "enabled": true,
                "server_name": sni,
                "insecure": insecure,
                "disable_sni": ps.get("disable_sni").and_then(val_to_bool).unwrap_or(false),
                "alpn": ["h3"],
            },
        }),
        "anytls" => {
            let mut any_tls = tls_block;
            any_tls["enabled"] = json!(true);
            json!({
                "type": "anytls",
                "tag": full.node.name,
                "server": full.node.host,
                "server_port": full.node.port,
                "password": uuid,
                "idle_session_timeout": "90s",
                "tls": any_tls,
            })
        }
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
    if !is_hiddify {
        out["domain_resolver"] = json!("local");
    }
    Some(out)
}

pub async fn render_app_config(key: &AccessKey) -> laravel::Result<Response> {
    if UserProfile::first_where(UserProfile::user_id.eq(key.user_id))
        .await?
        .is_some_and(|u| u.banned)
    {
        return Err(laravel::abort(403));
    }
    let mut proxies = Vec::new();
    if let Some(sub) = Subscription::first_where(Subscription::user_id.eq(key.user_id))
        .await?
        .filter(access::active)
    {
        for node in available_nodes_for_user(key.user_id, &sub).await? {
            if let Some(proxy) = build_clash_proxy(&node, &key.uuid, key.user_id) {
                match proxy["type"].as_str() {
                    Some("vmess" | "trojan") => proxies.push(proxy),
                    Some("ss")
                        if matches!(
                            proxy["cipher"].as_str(),
                            Some("aes-128-gcm" | "aes-192-gcm" | "aes-256-gcm" | "chacha20-ietf-poly1305")
                        ) =>
                    {
                        proxies.push(proxy)
                    }
                    _ => {}
                }
            }
        }
    }
    let custom = settings::rule_file_path("custom.app.clash.yaml");
    let path = if custom.exists() {
        custom
    } else {
        settings::rule_file_path("app.clash.yaml")
    };
    let template = tokio::fs::read_to_string(path).await.map_err(|_| laravel::abort(500))?;
    let invalid = || laravel::abort_with(500, "قالب پیکربندی برنامه معتبر نیست.");
    let mut config: Value = serde_yaml_ng::from_str(&template).map_err(|_| invalid())?;
    if !config.is_object() {
        return Err(invalid());
    }
    if config["proxies"].is_null() {
        config["proxies"] = json!([]);
    }
    let names: Vec<_> = proxies.iter().map(|p| p["name"].clone()).collect();
    config["proxies"].as_array_mut().ok_or_else(invalid)?.extend(proxies);
    for group in config["proxy-groups"].as_array_mut().ok_or_else(invalid)? {
        group["proxies"]
            .as_array_mut()
            .ok_or_else(invalid)?
            .extend(names.iter().cloned());
    }
    let yaml = serde_yaml_ng::to_string(&config).map_err(|_| invalid())?;
    Ok(Response::new(yaml).with_header("Content-Type", "text/yaml"))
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
        let is_hiddify = eff.contains("hiddify");
        let proxies: Vec<Value> = nodes
            .iter()
            .filter_map(|n| build_singbox_outbound(n, &key.uuid, is_hiddify))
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
            .filter_map(|n| build_clash_proxy(n, &key.uuid, key.user_id))
            .collect();
        let names: Vec<String> = proxies
            .iter()
            .filter_map(|p| p.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
            .collect();
        let mut yaml = String::from("mixed-port: 7890\nallow-lan: false\nmode: rule\nlog-level: info\nproxies:\n");
        for p in &proxies {
            yaml.push_str(&format!("  - {p}\n"));
        }
        let custom_clash = crate::services::settings::rule_file_path("custom.clash.yaml");
        let default_clash = crate::services::settings::rule_file_path("default.clash.yaml");
        let tpl_path = if custom_clash.exists() {
            Some(custom_clash)
        } else if default_clash.exists() {
            Some(default_clash)
        } else {
            None
        };
        if let Some(p) = tpl_path
            && let Ok(tpl) = tokio::fs::read_to_string(&p).await
            && let Some(rules_idx) = tpl.find("\nrules:")
        {
            yaml.push_str("proxy-groups:\n  - name: \"PROXY\"\n    type: select\n    proxies:\n      - \"AUTO\"\n      - \"DIRECT\"\n");
            for name in &names {
                yaml.push_str(&format!("      - {}\n", json!(name)));
            }
            yaml.push_str("  - name: \"AUTO\"\n    type: url-test\n    url: \"http://www.gstatic.com/generate_204\"\n    interval: 300\n    proxies:\n");
            for name in &names {
                yaml.push_str(&format!("      - {}\n", json!(name)));
            }
            yaml.push_str(&tpl[rules_idx + 1..]);
        } else {
            yaml.push_str("proxy-groups:\n  - name: \"PROXY\"\n    type: select\n    proxies:\n      - \"AUTO\"\n");
            for name in &names {
                yaml.push_str(&format!("      - {}\n", json!(name)));
            }
            yaml.push_str("  - name: \"AUTO\"\n    type: url-test\n    url: \"http://www.gstatic.com/generate_204\"\n    interval: 300\n    proxies:\n");
            for name in &names {
                yaml.push_str(&format!("      - {}\n", json!(name)));
            }
            yaml.push_str("rules:\n  - GEOIP,IR,DIRECT\n  - MATCH,PROXY\n");
        }
        (yaml, "text/yaml; charset=utf-8")
    } else if eff.contains("surge") || eff.contains("surfboard") || eff.contains("loon") {
        let mut out = String::from("[Proxy]\n");
        let mut emitted = Vec::new();
        for n in &nodes {
            let p = effective_protocol(n);
            let sni = n.effective_sni();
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
                "shadowsocks" => {
                    let cipher = n
                        .extra
                        .as_ref()
                        .map(|e| e.cipher.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("aes-256-gcm");
                    let pw = ss_effective_password(n, cipher, &key.uuid);
                    Some(format!(
                        "{} = ss, {}, {}, encrypt-method={cipher}, password={pw}",
                        n.node.name, n.node.host, n.node.port
                    ))
                }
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

fn normalize_id_list_json(val: Option<&Value>) -> String {
    let Some(v) = val else {
        return "[]".into();
    };
    let list: Vec<String> = match v {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|x| {
                x.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| if x.is_number() { Some(x.to_string()) } else { None })
            })
            .collect(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
                Vec::new()
            } else if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(trimmed) {
                return normalize_id_list_json(Some(&Value::Array(arr)));
            } else {
                trimmed
                    .split(',')
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            }
        }
        Value::Number(n) => vec![n.to_string()],
        _ => Vec::new(),
    };
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
}

fn parse_port_and_raw(val: Option<&Value>) -> (i32, Option<String>) {
    let Some(v) = val else {
        return (443, None);
    };
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return (443, None);
        }
        if trimmed.contains('-') || trimmed.contains(',') {
            let first = trimmed
                .split([',', '-'])
                .next()
                .and_then(|p| p.trim().parse::<i32>().ok())
                .filter(|p| (1..=65535).contains(p))
                .unwrap_or(443);
            return (first, Some(trimmed.to_owned()));
        }
        if let Ok(p) = trimmed.parse::<i32>() {
            return (p, None);
        }
    }
    if let Some(n) = val_to_i64(v) {
        return (n as i32, None);
    }
    (443, None)
}

fn parse_json_obj_or_str(val: Option<&Value>) -> Value {
    match val {
        Some(Value::Object(m)) => Value::Object(m.clone()),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s.trim())
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

pub async fn save_node(proto: &str, payload: &Value) -> laravel::Result<FullNode> {
    let raw_proto = proto.trim().to_ascii_lowercase();
    let protocol = normalize_protocol(&raw_proto);
    if !is_supported_protocol(&protocol) {
        return Err(laravel::abort_with(422, "پروتکل پشتیبانی نمی‌شود."));
    }
    let is_mihomo = MIHOMO_PROTOCOLS.contains(&protocol.as_str());
    let allow_empty_host = matches!(protocol.as_str(), "tailscale" | "zerotier" | "easytier" | "wireguard");

    let edit_id = payload.get("id").and_then(val_to_u64).filter(|&i| i > 0);
    let existing_node = if let Some(id) = edit_id {
        Some(Node::find_or_fail(id).await?)
    } else {
        None
    };
    let existing_extra = if let Some(id) = edit_id {
        NodeExtra::first_where(NodeExtra::node_id.eq(id)).await?
    } else {
        None
    };

    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 120)
        .ok_or_else(|| laravel::abort_with(422, "نام نود الزامی است."))?;
    let host_raw = payload.get("host").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if host_raw.len() > 253 || (host_raw.is_empty() && !allow_empty_host) {
        return Err(laravel::abort_with(422, "هاست نود الزامی است."));
    }
    let host = host_raw;

    let (port, port_raw) = parse_port_and_raw(payload.get("port"));
    let has_port_range = payload
        .get("port_range")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if !allow_empty_host && !has_port_range {
        laravel::abort_unless((1..=65535).contains(&port), 422)?;
    }
    let server_port = payload
        .get("server_port")
        .and_then(val_to_i64)
        .filter(|&p| (1..=65535).contains(&p))
        .unwrap_or(i64::from(port.clamp(1, 65535))) as i32;

    let plan_id = payload.get("plan_id").and_then(val_to_u64).unwrap_or(1);
    let enabled = payload
        .get("show")
        .or_else(|| payload.get("enabled"))
        .and_then(val_to_bool)
        .or_else(|| existing_extra.as_ref().map(|e| e.show))
        .unwrap_or(true);

    let group_ids_str = if payload.get("group_id").is_some() || payload.get("group_ids").is_some() {
        normalize_id_list_json(payload.get("group_id").or_else(|| payload.get("group_ids")))
    } else {
        existing_extra
            .as_ref()
            .map(|e| e.group_ids.clone())
            .unwrap_or_else(|| "[]".into())
    };
    let route_ids_str = if payload.get("route_id").is_some() || payload.get("route_ids").is_some() {
        normalize_id_list_json(payload.get("route_id").or_else(|| payload.get("route_ids")))
    } else {
        existing_extra
            .as_ref()
            .map(|e| e.route_ids.clone())
            .unwrap_or_else(|| "[]".into())
    };
    let tags_str = if payload.get("tags").is_some() {
        normalize_id_list_json(payload.get("tags"))
    } else {
        existing_extra
            .as_ref()
            .map(|e| e.tags.clone())
            .unwrap_or_else(|| "[]".into())
    };

    let rate = payload
        .get("rate")
        .map(|v| {
            v.as_str()
                .map(str::trim)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .filter(|s| !s.is_empty())
        .or_else(|| existing_extra.as_ref().map(|e| e.rate.clone()))
        .unwrap_or_else(|| "1".into());
    let network = payload
        .get("network")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            existing_extra
                .as_ref()
                .map(|e| e.network.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "tcp".into());

    let mut network_settings = if payload.get("network_settings").is_some() || payload.get("networkSettings").is_some()
    {
        parse_json_obj_or_str(
            payload
                .get("network_settings")
                .or_else(|| payload.get("networkSettings")),
        )
    } else {
        existing_extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.network_settings).ok())
            .unwrap_or_else(|| json!({}))
    };
    if network == "xhttp" {
        network_settings = normalize_xhttp_settings(&network_settings, false);
    }

    let default_tls = match protocol.as_str() {
        "trojan" | "hysteria" | "tuic" | "anytls" => 1,
        _ => 0,
    };
    let tls = payload
        .get("tls")
        .and_then(val_to_i64)
        .map(|v| v.clamp(0, 2) as i32)
        .or_else(|| existing_extra.as_ref().map(|e| e.tls))
        .unwrap_or(default_tls);

    let mut tls_settings = if payload.get("tls_settings").is_some() || payload.get("tlsSettings").is_some() {
        parse_json_obj_or_str(payload.get("tls_settings").or_else(|| payload.get("tlsSettings")))
    } else {
        existing_extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.tls_settings).ok())
            .unwrap_or_else(|| json!({}))
    };
    if !tls_settings.is_object() {
        tls_settings = json!({});
    }

    let encryption = payload
        .get("encryption")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(ToOwned::to_owned)
        .or_else(|| existing_extra.as_ref().map(|e| e.encryption.clone()))
        .unwrap_or_default();
    let mut encryption_settings = if payload.get("encryption_settings").is_some() {
        parse_json_obj_or_str(payload.get("encryption_settings"))
    } else {
        existing_extra
            .as_ref()
            .and_then(|e| serde_json::from_str(&e.encryption_settings).ok())
            .unwrap_or_else(|| json!({}))
    };

    let mut flow = payload
        .get("flow")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(ToOwned::to_owned)
        .or_else(|| existing_extra.as_ref().map(|e| e.flow.clone()))
        .unwrap_or_default();
    if network != "tcp" && matches!(protocol.as_str(), "vless" | "v2node") {
        flow.clear();
    }

    let cipher = payload
        .get("cipher")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(ToOwned::to_owned)
        .or_else(|| existing_extra.as_ref().map(|e| e.cipher.clone()))
        .unwrap_or_default();

    let mut ps_map: Map<String, Value> = existing_extra
        .as_ref()
        .and_then(|e| serde_json::from_str::<Value>(&e.protocol_settings).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(nested) = payload
        .get("protocol_settings")
        .or_else(|| payload.get("options"))
        .and_then(Value::as_object)
    {
        for (k, v) in nested {
            ps_map.insert(k.clone(), v.clone());
        }
    }

    if let Some(raw_p) = port_raw {
        ps_map.insert("port_raw".into(), json!(raw_p));
    } else if payload.get("port").is_some() {
        ps_map.remove("port_raw");
    }

    // Store common top-level protocol extras
    if let Some(th) = payload.get("tunnel_host") {
        let s = th.as_str().unwrap_or("").trim();
        if s.is_empty() {
            ps_map.remove("tunnel_host");
        } else {
            ps_map.insert("tunnel_host".into(), json!(s));
        }
    }

    // Merge protocol-specific top-level fields cleanly
    match protocol.as_str() {
        "vmess" => {
            if let Some(rs) = payload.get("ruleSettings").or_else(|| payload.get("rule_settings")) {
                ps_map.insert("ruleSettings".into(), parse_json_obj_or_str(Some(rs)));
            }
            if let Some(ds) = payload.get("dnsSettings").or_else(|| payload.get("dns_settings")) {
                ps_map.insert("dnsSettings".into(), ds.clone());
            }
        }
        "vless" => {
            if tls == 2 {
                let ts = tls_settings.as_object_mut().expect("object");
                let pub_empty = ts
                    .get("public_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                let priv_empty = ts
                    .get("private_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                if pub_empty || priv_empty {
                    let (sk, pk) = node_crypto::generate_x25519_keypair();
                    if priv_empty {
                        ts.insert("private_key".into(), json!(sk));
                    }
                    if pub_empty {
                        ts.insert("public_key".into(), json!(pk));
                    }
                }
                if ts
                    .get("short_id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    let priv_k = ts.get("private_key").and_then(Value::as_str).unwrap_or("");
                    ts.insert("short_id".into(), json!(node_crypto::generate_short_id(priv_k)));
                }
                if ts
                    .get("server_port")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    && ts.get("server_port").and_then(val_to_i64).is_none()
                {
                    ts.insert("server_port".into(), json!("443"));
                }
            }
            if encryption == "mlkem768x25519plus" {
                encryption_defaults(&mut encryption_settings);
                let es = encryption_settings.as_object_mut().expect("object");
                let priv_empty = es
                    .get("private_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                let pass_empty = es
                    .get("password")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                if priv_empty || pass_empty {
                    let (sk, pk) = node_crypto::generate_x25519_keypair();
                    if priv_empty {
                        es.insert("private_key".into(), json!(sk));
                    }
                    if pass_empty {
                        es.insert("password".into(), json!(pk));
                    }
                }
            }
        }
        "trojan" => {
            if let Some(sn) = payload.get("server_name").and_then(Value::as_str) {
                let s = sn.trim();
                ps_map.insert("server_name".into(), json!(s));
                if !s.is_empty() {
                    tls_settings["server_name"] = json!(s);
                }
            }
            if let Some(ai) = payload.get("allow_insecure").and_then(val_to_bool) {
                ps_map.insert("allow_insecure".into(), json!(i32::from(ai)));
                tls_settings["allow_insecure"] = json!(i32::from(ai));
            }
        }
        "shadowsocks" => {
            if let Some(o) = payload.get("obfs") {
                ps_map.insert("obfs".into(), o.clone());
            }
            if let Some(os) = payload.get("obfs_settings") {
                ps_map.insert("obfs_settings".into(), parse_json_obj_or_str(Some(os)));
            }
        }
        "hysteria" => {
            let ver = payload
                .get("version")
                .and_then(val_to_i64)
                .or_else(|| ps_map.get("version").and_then(val_to_i64))
                .unwrap_or(2);
            ps_map.insert("version".into(), json!(ver.clamp(1, 2)));
            if let Some(up) = payload.get("up_mbps").and_then(val_to_i64) {
                ps_map.insert("up_mbps".into(), json!(up.max(0)));
            } else {
                ps_map.entry("up_mbps").or_insert_with(|| json!(0));
            }
            if let Some(down) = payload.get("down_mbps").and_then(val_to_i64) {
                ps_map.insert("down_mbps".into(), json!(down.max(0)));
            } else {
                ps_map.entry("down_mbps").or_insert_with(|| json!(0));
            }
            if let Some(ins) = payload.get("insecure").and_then(val_to_bool) {
                ps_map.insert("insecure".into(), json!(i32::from(ins)));
                tls_settings["allow_insecure"] = json!(i32::from(ins));
            }
            if let Some(sn) = payload.get("server_name").and_then(Value::as_str) {
                let s = sn.trim();
                ps_map.insert("server_name".into(), json!(s));
                if !s.is_empty() {
                    tls_settings["server_name"] = json!(s);
                }
            }
            if let Some(o) = payload.get("obfs") {
                let s = o.as_str().unwrap_or("").trim();
                if s.is_empty() {
                    ps_map.remove("obfs");
                    ps_map.remove("obfs_password");
                } else {
                    ps_map.insert("obfs".into(), json!(s));
                }
            }
            if let Some(op) = payload.get("obfs_password") {
                let s = op.as_str().unwrap_or("").trim();
                if !s.is_empty() {
                    ps_map.insert("obfs_password".into(), json!(s));
                }
            }
            let has_obfs = ps_map
                .get("obfs")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let pw_empty = ps_map
                .get("obfs_password")
                .and_then(Value::as_str)
                .is_none_or(|s| s.is_empty());
            if has_obfs && pw_empty {
                let ts = existing_node
                    .as_ref()
                    .map(|n| n.created_at.as_second())
                    .unwrap_or_else(|| laravel::now().timestamp().as_second());
                ps_map.insert("obfs_password".into(), json!(node_crypto::server_key(ts, 16)));
            }
        }
        "tuic" => {
            if let Some(ins) = payload.get("insecure").and_then(val_to_bool) {
                ps_map.insert("insecure".into(), json!(i32::from(ins)));
                tls_settings["allow_insecure"] = json!(i32::from(ins));
            }
            if let Some(ds) = payload.get("disable_sni").and_then(val_to_bool) {
                ps_map.insert("disable_sni".into(), json!(i32::from(ds)));
            }
            if let Some(zr) = payload.get("zero_rtt_handshake").and_then(val_to_bool) {
                ps_map.insert("zero_rtt_handshake".into(), json!(i32::from(zr)));
            }
            if let Some(um) = payload.get("udp_relay_mode").and_then(Value::as_str) {
                ps_map.insert("udp_relay_mode".into(), json!(um.trim()));
            }
            if let Some(cc) = payload.get("congestion_control").and_then(Value::as_str) {
                ps_map.insert("congestion_control".into(), json!(cc.trim()));
            }
            if let Some(sn) = payload.get("server_name").and_then(Value::as_str) {
                let s = sn.trim();
                ps_map.insert("server_name".into(), json!(s));
                if !s.is_empty() {
                    tls_settings["server_name"] = json!(s);
                }
            }
        }
        "anytls" => {
            if let Some(ins) = payload.get("insecure").and_then(val_to_bool) {
                ps_map.insert("insecure".into(), json!(i32::from(ins)));
                tls_settings["allow_insecure"] = json!(i32::from(ins));
            }
            if let Some(sn) = payload.get("server_name").and_then(Value::as_str) {
                let s = sn.trim();
                ps_map.insert("server_name".into(), json!(s));
                if !s.is_empty() {
                    tls_settings["server_name"] = json!(s);
                }
            }
            if let Some(pad) = payload.get("padding_scheme") {
                let arr = if pad.is_array() {
                    pad.clone()
                } else if let Some(s) = pad.as_str() {
                    serde_json::from_str::<Value>(s.trim()).unwrap_or_else(|_| json!([]))
                } else {
                    json!([])
                };
                ps_map.insert("padding_scheme".into(), arr);
            }
            if tls == 2 {
                let ts = tls_settings.as_object_mut().expect("object");
                let pub_empty = ts
                    .get("public_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                let priv_empty = ts
                    .get("private_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                if pub_empty || priv_empty {
                    let (sk, pk) = node_crypto::generate_x25519_keypair();
                    if priv_empty {
                        ts.insert("private_key".into(), json!(sk));
                    }
                    if pub_empty {
                        ts.insert("public_key".into(), json!(pk));
                    }
                }
                if ts
                    .get("short_id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    let priv_k = ts.get("private_key").and_then(Value::as_str).unwrap_or("");
                    ts.insert("short_id".into(), json!(node_crypto::generate_short_id(priv_k)));
                }
                if ts
                    .get("server_name")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    ts.insert("server_name".into(), json!("cdnjs.cloudflare.com"));
                }
                if ts
                    .get("server_port")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    && ts.get("server_port").and_then(val_to_i64).is_none()
                {
                    ts.insert("server_port".into(), json!("443"));
                }
            }
        }
        "v2node" => {
            let inner = payload
                .get("protocol")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty() && s != "v2node")
                .or_else(|| ps_map.get("protocol").and_then(Value::as_str).map(ToOwned::to_owned))
                .unwrap_or_else(|| "vless".into());
            ps_map.insert("protocol".into(), json!(inner));
            for k in [
                "listen_ip",
                "udp_relay_mode",
                "congestion_control",
                "obfs",
                "obfs_password",
            ] {
                if let Some(v) = payload.get(k) {
                    ps_map.insert(k.into(), v.clone());
                }
            }
            for k in ["disable_sni", "zero_rtt_handshake"] {
                if let Some(b) = payload.get(k).and_then(val_to_bool) {
                    ps_map.insert(k.into(), json!(i32::from(b)));
                }
            }
            for k in ["up_mbps", "down_mbps"] {
                if let Some(n) = payload.get(k).and_then(val_to_i64) {
                    ps_map.insert(k.into(), json!(n.max(0)));
                }
            }
            if let Some(pad) = payload.get("padding_scheme") {
                let arr = if pad.is_array() {
                    pad.clone()
                } else if let Some(s) = pad.as_str() {
                    serde_json::from_str::<Value>(s.trim()).unwrap_or_else(|_| json!([]))
                } else {
                    json!([])
                };
                ps_map.insert("padding_scheme".into(), arr);
            }
            if tls == 2 && matches!(inner.as_str(), "vless" | "anytls") {
                let ts = tls_settings.as_object_mut().expect("object");
                let pub_empty = ts
                    .get("public_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                let priv_empty = ts
                    .get("private_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                if pub_empty || priv_empty {
                    let (sk, pk) = node_crypto::generate_x25519_keypair();
                    if priv_empty {
                        ts.insert("private_key".into(), json!(sk));
                    }
                    if pub_empty {
                        ts.insert("public_key".into(), json!(pk));
                    }
                }
                if ts
                    .get("short_id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                {
                    let priv_k = ts.get("private_key").and_then(Value::as_str).unwrap_or("");
                    ts.insert("short_id".into(), json!(node_crypto::generate_short_id(priv_k)));
                }
            }
            if inner == "vless" && encryption == "mlkem768x25519plus" {
                encryption_defaults(&mut encryption_settings);
                let es = encryption_settings.as_object_mut().expect("object");
                let priv_empty = es
                    .get("private_key")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                let pass_empty = es
                    .get("password")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty());
                if priv_empty || pass_empty {
                    let (sk, pk) = node_crypto::generate_x25519_keypair();
                    if priv_empty {
                        es.insert("private_key".into(), json!(sk));
                    }
                    if pass_empty {
                        es.insert("password".into(), json!(pk));
                    }
                }
            }
        }
        "mdns" => {
            if let Some(d) = payload.get("domain") {
                ps_map.insert("domain".into(), json!(parse_string_list(d)));
            }
            if let Some(em) = payload.get("encryption_method").and_then(val_to_i64) {
                ps_map.insert("encryption_method".into(), json!(em.clamp(0, 5)));
            } else {
                ps_map.entry("encryption_method").or_insert_with(|| json!(0));
            }
            if let Some(ek) = payload.get("encryption_key").and_then(Value::as_str) {
                let s = ek.trim();
                if !s.is_empty() {
                    ps_map.insert("encryption_key".into(), json!(s));
                }
            }
            if ps_map
                .get("encryption_key")
                .and_then(Value::as_str)
                .is_none_or(|s| s.is_empty())
            {
                ps_map.insert("encryption_key".into(), json!(node_crypto::generate_hex_key(16)));
            }
        }
        "trusttunnel" => {
            for k in [
                "hostname",
                "cert_type",
                "acme_email",
                "cert_chain_path",
                "cert_key_path",
                "custom_sni",
                "client_random_prefix",
                "upstream_protocol",
                "dns_upstreams",
            ] {
                if let Some(v) = payload.get(k) {
                    ps_map.insert(k.into(), json!(v.as_str().unwrap_or("").trim()));
                }
            }
            for k in ["anti_dpi", "has_ipv6"] {
                if let Some(b) = payload.get(k).and_then(val_to_bool) {
                    ps_map.insert(k.into(), json!(i32::from(b)));
                }
            }
            let ct = ps_map
                .get("cert_type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("self-signed");
            if ct == "letsencrypt"
                && ps_map
                    .get("acme_email")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            {
                return Err(laravel::abort_with(
                    422,
                    "برای گواهی Let's Encrypt وارد کردن ایمیل الزامی است.",
                ));
            }
            if ct == "provided"
                && (ps_map
                    .get("cert_chain_path")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    || ps_map
                        .get("cert_key_path")
                        .and_then(Value::as_str)
                        .is_none_or(|s| s.trim().is_empty()))
            {
                return Err(laravel::abort_with(
                    422,
                    "برای گواهی سفارشی، مسیر فایل‌های cert و key الزامی است.",
                ));
            }
        }
        _ if is_mihomo => {
            if let Some(obj) = payload.as_object() {
                for (k, v) in obj {
                    if matches!(
                        k.as_str(),
                        "id" | "auth_data"
                            | "name"
                            | "host"
                            | "port"
                            | "server_port"
                            | "plan_id"
                            | "show"
                            | "enabled"
                            | "group_id"
                            | "group_ids"
                            | "route_id"
                            | "route_ids"
                            | "tags"
                            | "rate"
                            | "parent_id"
                            | "sort"
                            | "protocol_settings"
                            | "options"
                            | "type"
                    ) {
                        continue;
                    }
                    ps_map.insert(k.clone(), v.clone());
                }
            }
            if let Some(m) = payload.get("managed").and_then(val_to_bool) {
                ps_map.insert("managed".into(), json!(m));
            }
        }
        _ => {}
    }

    let protocol_settings_str = serde_json::to_string(&Value::Object(ps_map)).unwrap_or_else(|_| "{}".into());
    let parent_id = if payload.get("parent_id").is_some() {
        payload.get("parent_id").and_then(val_to_i64).filter(|&p| p > 0)
    } else {
        existing_extra.as_ref().and_then(|e| e.parent_id)
    };
    let sort = payload
        .get("sort")
        .and_then(val_to_i64)
        .map(|s| s as i32)
        .or_else(|| existing_extra.as_ref().map(|e| e.sort))
        .unwrap_or(0);

    if let Some(mut node) = existing_node {
        let id = node.id;
        update!(node {
            name: name,
            protocol: &protocol,
            host: host,
            port: port,
            enabled: enabled,
        })
        .await?;
        let extra = if let Some(mut ex) = existing_extra {
            update!(ex {
                group_ids: &group_ids_str,
                route_ids: &route_ids_str,
                parent_id: parent_id,
                rate: &rate,
                tags: &tags_str,
                server_port: server_port,
                network: &network,
                network_settings: &network_settings.to_string(),
                tls: tls,
                tls_settings: &tls_settings.to_string(),
                encryption: &encryption,
                encryption_settings: &encryption_settings.to_string(),
                flow: &flow,
                cipher: &cipher,
                protocol_settings: &protocol_settings_str,
                sort: sort,
                show: enabled,
            })
            .await?;
            ex
        } else {
            create!(NodeExtra {
                node_id: id,
                group_ids: &group_ids_str,
                route_ids: &route_ids_str,
                parent_id: parent_id,
                rate: &rate,
                tags: &tags_str,
                server_port: server_port,
                network: &network,
                network_settings: &network_settings.to_string(),
                tls: tls,
                tls_settings: &tls_settings.to_string(),
                encryption: &encryption,
                encryption_settings: &encryption_settings.to_string(),
                flow: &flow,
                cipher: &cipher,
                protocol_settings: &protocol_settings_str,
                sort: sort,
                show: enabled,
                online_count: 0_i32,
                load_status: "",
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
        group_ids: &group_ids_str,
        route_ids: &route_ids_str,
        parent_id: parent_id,
        rate: &rate,
        tags: &tags_str,
        server_port: server_port,
        network: &network,
        network_settings: &network_settings.to_string(),
        tls: tls,
        tls_settings: &tls_settings.to_string(),
        encryption: &encryption,
        encryption_settings: &encryption_settings.to_string(),
        flow: &flow,
        cipher: &cipher,
        protocol_settings: &protocol_settings_str,
        sort: sort,
        show: enabled,
        online_count: 0_i32,
        load_status: "",
        last_push_at: 0_i64,
        reporter_ip: "",
    })
    .await?;
    Ok(FullNode {
        node,
        extra: Some(extra),
    })
}

/// Losslessly clone a node and its `NodeExtra` row with `show = false` (`enabled = false`).
pub async fn copy_node(id: u64) -> laravel::Result<FullNode> {
    let orig = Node::find_or_fail(id).await?;
    let orig_ex = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await?;
    let secret = access::secret();
    let digest = access::hash(&secret);
    let copy_name = format!("{} (کپی)", orig.name);
    let new_node = create!(Node {
        plan_id: orig.plan_id,
        protocol: &orig.protocol,
        name: &copy_name,
        host: &orig.host,
        port: orig.port,
        secret_hash: &digest,
        enabled: false,
        seen: 0_i64,
    })
    .await?;
    let new_extra = if let Some(ex) = orig_ex {
        Some(
            create!(NodeExtra {
                node_id: new_node.id,
                group_ids: &ex.group_ids,
                route_ids: &ex.route_ids,
                parent_id: ex.parent_id,
                rate: &ex.rate,
                tags: &ex.tags,
                server_port: ex.server_port,
                network: &ex.network,
                network_settings: &ex.network_settings,
                tls: ex.tls,
                tls_settings: &ex.tls_settings,
                encryption: &ex.encryption,
                encryption_settings: &ex.encryption_settings,
                flow: &ex.flow,
                cipher: &ex.cipher,
                protocol_settings: &ex.protocol_settings,
                sort: ex.sort,
                show: false,
                online_count: 0_i32,
                load_status: "",
                last_push_at: 0_i64,
                reporter_ip: "",
            })
            .await?,
        )
    } else {
        None
    };
    Ok(FullNode {
        node: new_node,
        extra: new_extra,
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
                let cache_key = format!("tunnel_live:{addr}");
                if let Some(cached) = laravel::cache::get::<bool>(&cache_key).await.ok().flatten() {
                    live = Some(cached);
                } else {
                    let ok = addr
                        .to_socket_addrs()
                        .ok()
                        .and_then(|mut it| it.next())
                        .is_some_and(|sock| {
                            std::net::TcpStream::connect_timeout(&sock, Duration::from_millis(800)).is_ok()
                        });
                    let _ = laravel::cache::put(&cache_key, &ok, Duration::from_secs(8)).await;
                    live = Some(ok);
                }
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

pub async fn toggle_tunnel(node_id: u64, enable: Option<bool>) -> laravel::Result<(bool, String)> {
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
    Ok((target_on, next_host))
}

/// Foreign-key safe deletion of a node and all dependent telemetry/tunnel rows.
/// Refuses deletion if child relay nodes still reference this node as `parent_id`.
pub async fn drop_node(id: u64) -> laravel::Result<()> {
    let has_child = NodeExtra::query()
        .filter(NodeExtra::parent_id.eq(Some(id as i64)))
        .first()
        .await?
        .is_some();
    if has_child {
        return Err(laravel::abort_with(
            422,
            "این نود دارای نود فرزند (رله) است؛ ابتدا نودهای فرزند را حذف یا جدا کنید.",
        ));
    }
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

/// Foreign-key safe deletion of a server group (refuses deletion when referenced by nodes, plans, or active users).
pub async fn drop_server_group(id: u64) -> laravel::Result<()> {
    let id_str = id.to_string();
    let nodes_using = NodeExtra::query().get().await?.into_iter().any(|e| {
        serde_json::from_str::<Vec<Value>>(&e.group_ids)
            .ok()
            .is_some_and(|arr| arr.iter().any(|v| val_to_u64(v) == Some(id)))
    });
    if nodes_using {
        return Err(laravel::abort_with(
            422,
            format!("گروه {id_str} توسط یک یا چند نود استفاده می‌شود و قابل حذف نیست."),
        ));
    }
    let plans_using = PlanExtra::query()
        .filter(PlanExtra::group_id.eq(Some(id as i64)))
        .first()
        .await?
        .is_some();
    if plans_using {
        return Err(laravel::abort_with(
            422,
            format!("گروه {id_str} توسط یک یا چند پلن استفاده می‌شود و قابل حذف نیست."),
        ));
    }
    let users_using = UserGroup::query()
        .filter(UserGroup::group_id.eq(id))
        .first()
        .await?
        .is_some();
    if users_using {
        return Err(laravel::abort_with(
            422,
            format!("گروه {id_str} دارای کاربر فعال است و قابل حذف نیست."),
        ));
    }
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
