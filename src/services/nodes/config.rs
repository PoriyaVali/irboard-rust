//! The configuration a node gets: `UniProxyController::config()` of PHP Irboard for V2bX, and `V2\ServerController` for
//! the program v2node.

use super::{gateway, managed, pull_interval, push_interval, xhttp};
use crate::{
    models::{Node, NodeExtra, ServerRoute},
    services::{
        node_crypto,
        profiles::{outbound, registry},
        protocols::{FullNode, normalize_protocol, parse_string_list, val_to_bool, val_to_i64},
        settings,
    },
};
use serde_json::{Value, json};

/// Why V2bX gets no configuration: a status, and what PHP says with it.
#[derive(Debug)]
pub struct Declined {
    pub status: u16,
    pub words: Value,
}

impl Declined {
    fn new(status: u16, code: &str, message: &str) -> Self {
        let words = json!({"code": code, "message": message});
        Self { status, words }
    }
}

impl From<managed::Problem> for Declined {
    fn from((field, text): managed::Problem) -> Self {
        let words = json!({"message": "The given data was invalid.", "errors": {(field): [text]}});
        Self { status: 422, words }
    }
}

/// What V2bX gets for a node.
pub async fn of(full: &FullNode) -> laravel::Result<Result<Value, Declined>> {
    let kind = normalize_protocol(&full.node.protocol);
    let mut config = match kind.as_str() {
        "v2node" => return Ok(Ok(v2node(full).await?)),
        "trusttunnel" => trusttunnel(full).await?,
        kind if registry::get(kind).is_some() => match mihomo(full, kind).await? {
            Ok(config) => config,
            Err(declined) => return Ok(Err(declined)),
        },
        kind => own_kind(full, kind),
    };
    config["server_port"] = full.effective_server_port().into();
    add_shared(&mut config, full).await?;
    Ok(Ok(config))
}

/// The kinds the panel had before mihomo's.
fn own_kind(full: &FullNode, kind: &str) -> Value {
    let own = full.protocol_settings();
    let setting = |name: &str| column(own[name].clone());
    let number = |name: &str| own.get(name).and_then(val_to_i64).unwrap_or(0);
    let mut config = match kind {
        "vmess" => json!({
            "network": full.network(), "networkSettings": network_settings(full), "tls": full.tls(),
        }),
        "vless" => json!({
            "network": full.network(), "networkSettings": network_settings(full), "tls": full.tls(),
            "flow": text(full, |extra| &extra.flow), "tls_settings": tls_settings(full.tls_settings()),
            "encryption": encryption(full), "encryption_settings": column(full.encryption_settings()),
        }),
        "trojan" => json!({
            "network": full.network(), "networkSettings": network_settings(full),
            "server_name": server_name(full, &own),
        }),
        "tuic" => json!({
            "server_name": server_name(full, &own),
            "congestion_control": or(setting("congestion_control"), "cubic"),
            "zero_rtt_handshake": own.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false),
        }),
        "hysteria" => {
            let (up, down) = (number("up_mbps"), number("down_mbps"));
            let obfs = setting("obfs");
            let password = match setting("obfs_password") {
                Value::Null if !obfs.is_null() => node_crypto::server_key(created_at(full), 16).into(),
                password => password,
            };
            let version = own.get("version").and_then(val_to_i64).unwrap_or(2);
            let mut config = json!({
                "version": version, "server_name": server_name(full, &own), "up_mbps": up, "down_mbps": down,
            });
            if version == 1 {
                config["obfs"] = password;
            } else {
                config["ignore_client_bandwidth"] = (up == 0 && down == 0).into();
                config["obfs"] = obfs;
                config["obfs-password"] = password;
            }
            config
        }
        "anytls" => {
            let mut settings = full.tls_settings();
            // The panel keeps these two in both places; in PHP they are the node's own.
            if let Some(settings) = settings.as_object_mut() {
                settings.remove("allow_insecure");
                if full.tls() != 2 {
                    settings.remove("server_name");
                }
            }
            json!({
                "server_name": server_name(full, &own), "padding_scheme": list(&own["padding_scheme"]),
                "tls": full.extra.as_ref().map_or(1, |extra| extra.tls), "tls_settings": tls_settings(settings),
            })
        }
        "shadowsocks" => {
            let cipher = or(text(full, |extra| &extra.cipher), "aes-256-gcm");
            let mut config = json!({"obfs": setting("obfs"), "obfs_settings": setting("obfs_settings")});
            add_server_key(&mut config, full, &cipher);
            config["cipher"] = cipher;
            config
        }
        "mdns" => json!({
            "domain": own.get("domain").map(parse_string_list).unwrap_or_default(),
            "encryption_method": number("encryption_method"),
            "encryption_key": own["encryption_key"].as_str().unwrap_or_default(),
            "node_secret": node_crypto::server_key(created_at(full), 32),
        }),
        _ => json!({"tls": full.tls()}),
    };
    if matches!(kind, "vmess" | "vless" | "trojan" | "tuic" | "hysteria" | "anytls") {
        config["host"] = full.node.host.as_str().into();
    }
    config
}

async fn trusttunnel(full: &FullNode) -> laravel::Result<Value> {
    let own = full.protocol_settings();
    let setting = |name: &str| column(own[name].clone());
    let mut config = json!({
        "hostname": or(setting("hostname"), &full.node.host),
        "cert_type": or(setting("cert_type"), "self-signed"),
        "acme_email": setting("acme_email"),
        "cert_chain_path": setting("cert_chain_path"),
        "cert_key_path": setting("cert_key_path"),
        "upstream_protocol": or(setting("upstream_protocol"), ""),
        "has_ipv6": own.get("has_ipv6").and_then(val_to_bool).unwrap_or(false),
    });
    // The endpoint refuses a TLS name it was not told about: the node's other one, and those of the nodes that lead
    // to this one.
    let mut names: Vec<String> = vec![presented_name(full)];
    for extra in NodeExtra::query()
        .filter(NodeExtra::parent_id.eq(Some(full.node.id as i64)))
        .order_by(NodeExtra::node_id.asc())
        .get()
        .await?
    {
        if let Some(node) = Node::find(extra.node_id).await?
            && normalize_protocol(&node.protocol) == "trusttunnel"
        {
            names.push(presented_name(&FullNode {
                node,
                extra: Some(extra),
            }));
        }
    }
    let mut known = vec![config["hostname"].as_str().unwrap_or_default().to_lowercase()];
    names.retain(|name| {
        let name = name.to_lowercase();
        let new = !known.contains(&name);
        known.push(name);
        new
    });
    if !names.is_empty() {
        config["allowed_sni"] = json!(names);
    }
    Ok(config)
}

/// The TLS name customers give for a TrustTunnel node.
fn presented_name(full: &FullNode) -> String {
    let own = full.protocol_settings();
    ["custom_sni", "hostname"]
        .iter()
        .filter_map(|name| own[*name].as_str().map(str::trim))
        .find(|name| !name.is_empty())
        .unwrap_or(&full.node.host)
        .to_owned()
}

/// Mihomo's kinds. V2bX serves some of them itself, and can be the entry to a service outside of some others.
async fn mihomo(full: &FullNode, kind: &str) -> laravel::Result<Result<Value, Declined>> {
    if full
        .extra
        .as_ref()
        .and_then(|extra| extra.parent_id)
        .is_some_and(|id| id > 0)
    {
        return Ok(Err(Declined::new(
            409,
            "node_has_parent",
            "برای نود دارای والد، V2bX را به شناسهٔ نود اصلی متصل کنید.",
        )));
    }
    let own = full.protocol_settings();
    let own = own.as_object().cloned().unwrap_or_default();
    if outbound::has_gateway(kind, &own) {
        let node = outbound::Source {
            kind,
            name: &full.node.name,
            host: &full.node.host,
            port: full.node.port.into(),
            server_port: full.effective_server_port().into(),
            settings: &own,
        };
        let routes = managed::check_routes(&full.route_ids()).await?;
        return Ok(routes
            .and_then(|()| gateway::config(full.node.id, node))
            .map_err(Declined::from));
    }
    if outbound::is_managed(kind, &own) {
        return Ok(managed::config(kind, &full.node.host, &own).map_err(Declined::from));
    }
    Ok(Err(Declined::new(
        501,
        "node_unmanaged",
        "این نود در حالت سرویس خارجی است یا هنوز ورودی سرور چندکاربره ندارد.",
    )))
}

/// The configuration the program v2node asks for.
pub async fn v2node(full: &FullNode) -> laravel::Result<Value> {
    let own = full.protocol_settings();
    let setting = |name: &str| column(own[name].clone());
    let number = |name: &str| own.get(name).and_then(val_to_i64).unwrap_or(0);
    let (up, down) = (number("up_mbps"), number("down_mbps"));
    let cipher = text(full, |extra| &extra.cipher);
    let mut config = json!({
        "listen_ip": or(setting("listen_ip"), "0.0.0.0"),
        "server_port": full.effective_server_port(),
        "network": full.network(),
        "network_settings": column(full.network_settings()),
        "protocol": or(setting("protocol"), "vless"),
        "tls": full.tls(),
        "tls_settings": column(full.tls_settings()),
        "encryption": encryption(full),
        "encryption_settings": column(full.encryption_settings()),
        "flow": text(full, |extra| &extra.flow),
        "congestion_control": or(setting("congestion_control"), "cubic"),
        "zero_rtt_handshake": own.get("zero_rtt_handshake").and_then(val_to_bool).unwrap_or(false),
        "up_mbps": up,
        "down_mbps": down,
        "ignore_client_bandwidth": up == 0 && down == 0,
        "obfs": setting("obfs"),
        "obfs_password": setting("obfs_password"),
        "padding_scheme": list(&own["padding_scheme"]),
    });
    add_server_key(&mut config, full, &cipher);
    config["cipher"] = cipher;
    add_shared(&mut config, full).await?;
    Ok(config)
}

/// What every node is told: how often to come, and what it is to block or send elsewhere.
async fn add_shared(config: &mut Value, full: &FullNode) -> laravel::Result<()> {
    config["base_config"] = json!({
        "push_interval": push_interval().await?,
        "pull_interval": pull_interval().await?,
        "node_report_min_traffic": settings::get_i64("server_node_report_min_traffic", 0).await?,
        "device_online_min_traffic": settings::get_i64("server_device_online_min_traffic", 0).await?,
    });
    let chosen = full.route_ids();
    if chosen.is_empty() {
        return Ok(());
    }
    let mut routes = Vec::new();
    for id in chosen {
        if let Some(route) = ServerRoute::find(id).await? {
            routes.push(json!({
                "id": route.id,
                "match": serde_json::from_str::<Value>(&route.match_rules).unwrap_or_else(|_| json!([])),
                "action": route.action,
                "action_value": column(json!(route.action_value)),
            }));
        }
    }
    config["routes"] = routes.into();
    Ok(())
}

/// A saved setting as PHP has it: nothing is null there, and here an empty text or an empty list. Cores tell the two
/// apart. An empty mKCP seed, for one, is a seed and turns on a cipher no customer uses.
fn column(value: Value) -> Value {
    fn inner(value: Value) -> Value {
        match value {
            Value::String(text) if text.is_empty() => Value::Null,
            Value::Object(map) => map.into_iter().map(|(name, value)| (name, inner(value))).collect(),
            Value::Array(items) => items.into_iter().map(inner).collect(),
            value => value,
        }
    }
    match &value {
        Value::Object(map) if map.is_empty() => Value::Null,
        Value::Array(items) if items.is_empty() => Value::Null,
        _ => inner(value),
    }
}

fn or(value: Value, default: &str) -> Value {
    if value.is_null() { default.into() } else { value }
}

fn text(full: &FullNode, of: impl Fn(&NodeExtra) -> &String) -> Value {
    column(full.extra.as_ref().map(|extra| of(extra).trim()).into())
}

/// A list that may have been saved as its JSON.
fn list(value: &Value) -> Value {
    column(match value {
        Value::Array(_) => value.clone(),
        Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
        _ => Value::Null,
    })
}

fn created_at(full: &FullNode) -> i64 {
    full.node.created_at.as_second()
}

/// V2bX refuses a node with an encryption it does not know, and `none` is none to it.
fn encryption(full: &FullNode) -> Value {
    let encryption = text(full, |extra| &extra.encryption);
    if encryption == "none" { Value::Null } else { encryption }
}

/// Xray reads two of them as texts.
fn tls_settings(mut settings: Value) -> Value {
    for name in ["xver", "server_port"] {
        if let Some(value) = settings.get_mut(name)
            && (value.is_number() || value.is_boolean())
        {
            *value = value.to_string().into();
        }
    }
    column(settings)
}

fn network_settings(full: &FullNode) -> Value {
    let settings = full.network_settings();
    column(if full.network() == "xhttp" {
        xhttp::normalize(&settings)
    } else {
        settings
    })
}

/// The name of a node in TLS. With REALITY the one in the TLS settings is the site the node hides behind.
fn server_name(full: &FullNode, own: &Value) -> Value {
    match column(own["server_name"].clone()) {
        Value::Null if full.tls() != 2 => column(full.tls_settings()["server_name"].clone()),
        name => name,
    }
}

/// Two ciphers of Shadowsocks 2022 have a key of the node beside those of the customers.
fn add_server_key(config: &mut Value, full: &FullNode, cipher: &Value) {
    let length = match cipher.as_str() {
        Some("2022-blake3-aes-128-gcm") => 16,
        Some("2022-blake3-aes-256-gcm") => 32,
        _ => return,
    };
    config["server_key"] = node_crypto::server_key(created_at(full), length).into();
}
