//! What each family of clients can carry of a node's transport (PHP Irboard: ClientTransport.php, V2nodeShape.php and
//! the parts of ClashMeta.php every builder repeats). The profile builders leave out a node their client cannot reach.

use super::php::{self, Row};
use serde_json::{Value, json};

/// The clients that differ in the transports they have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Mihomo,
    Stash,
    SingBox,
}

/// None of them has mKCP, and V2Ray's QUIC, HTTP/2 and domain sockets are left out everywhere.
pub fn carries(family: Family, network: &str) -> bool {
    match network {
        "tcp" | "ws" | "grpc" => true,
        "httpupgrade" => family != Family::Stash,
        "xhttp" => family != Family::SingBox,
        _ => false,
    }
}

/// A node's transport; one without any is plain TCP.
pub fn network(server: &Row) -> String {
    php::filled_text(server, &["network"]).unwrap_or_else(|| "tcp".to_owned())
}

/// The transport's options, under the name the table of VMess nodes has for them or the others'.
pub fn settings(server: &Row) -> &Value {
    php::first(server, &["networkSettings", "network_settings"]).unwrap_or(&Value::Null)
}

/// The TLS options of a node, under either name.
pub fn tls_settings(server: &Row) -> &Value {
    php::first(server, &["tlsSettings", "tls_settings"]).unwrap_or(&Value::Null)
}

/// Whether a client that has only TCP and WebSocket can reach the node, with V2Ray's HTTP header over TCP when the
/// client has it too.
pub fn tcp_or_websocket(server: &Row, http_header: bool) -> bool {
    match network(server).as_str() {
        "ws" => true,
        "tcp" => http_header || !has_http_header(settings(server)),
        _ => false,
    }
}

/// V2Ray's HTTP header in front of a plain TCP connection.
pub fn has_http_header(settings: &Value) -> bool {
    php::at(settings, &["header", "type"]).is_some_and(|kind| kind == "http")
}

/// The HTTPUpgrade host: the node's own, which the node checks.
fn upgrade_host(settings: &Value) -> Option<String> {
    let host = match php::at(settings, &["host"])? {
        Value::Array(list) => list.first()?,
        host => host,
    };
    Some(php::text(host)).filter(|host| !host.is_empty())
}

/// HTTPUpgrade as mihomo carries it: the options of a WebSocket, with `v2ray-http-upgrade`.
pub fn mihomo_http_upgrade(settings: &Value) -> Value {
    let mut options = json!({"v2ray-http-upgrade": true});
    if let Some(path) = php::filled(php::at(settings, &["path"])) {
        options["path"] = php::text(path).into();
    }
    if let Some(host) = upgrade_host(settings) {
        options["headers"] = json!({"Host": host});
    }
    options
}

/// sing-box's HTTPUpgrade transport.
pub fn singbox_http_upgrade(settings: &Value) -> Value {
    let mut transport = json!({"type": "httpupgrade"});
    if let Some(path) = php::filled(php::at(settings, &["path"])) {
        transport["path"] = php::text(path).into();
    }
    if let Some(host) = upgrade_host(settings) {
        transport["host"] = host.into();
    }
    transport
}

/// The VMess cipher a client should use. A node over TLS names one, because sing-box turns "auto" into "zero" there,
/// which Xray's nodes no longer accept; a node the administrator set to a cipher keeps it.
pub fn vmess_cipher(server: &Row) -> String {
    let chosen = php::at(settings(server), &["security"])
        .map(php::text)
        .unwrap_or_default();
    if ["aes-128-gcm", "chacha20-poly1305"].contains(&chosen.as_str()) {
        chosen
    } else if php::filled(server.get("tls")).is_some() {
        "aes-128-gcm".to_owned()
    } else {
        "auto".to_owned()
    }
}

/// The parts of a node's VLESS encryption its clients have to know. Such a node refuses a client that does not encrypt.
#[derive(Debug, PartialEq, Eq)]
pub struct Encryption {
    pub method: String,
    pub mode: String,
    pub rtt: String,
    pub padding: String,
    pub keys: String,
}

impl Encryption {
    pub fn of(server: &Row) -> Option<Self> {
        let method = php::text_of(server, &["encryption"]);
        if method.is_empty() || method == "none" {
            return None;
        }
        let settings = server.get("encryption_settings").unwrap_or(&Value::Null);
        let of = |key: &str, or: &str| php::at(settings, &[key]).map_or_else(|| or.to_owned(), php::text);
        Some(Self {
            method,
            mode: of("mode", "native"),
            rtt: of("rtt", "1rtt"),
            padding: of("client_padding", ""),
            keys: of("password", ""),
        })
    }

    /// `mlkem768x25519plus.native.0rtt.<padding>.<keys>`, as Xray's links and mihomo have it.
    pub fn joined(&self) -> String {
        let padding = Some(self.padding.as_str()).filter(|padding| !padding.is_empty());
        [self.method.as_str(), &self.mode, &self.rtt]
            .into_iter()
            .chain(padding)
            .chain([self.keys.as_str()])
            .collect::<Vec<_>>()
            .join(".")
    }
}

/// A `v2node` node in the shape of its protocol's own table. One such row can be any protocol and keeps its options in
/// `tls_settings` and `network_settings`, where the builders read the columns of the other tables.
pub fn unwrap(mut server: Row) -> Row {
    let protocol = php::text_of(&server, &["protocol"]);
    if server.get("type").is_none_or(|kind| kind != "v2node") || protocol.is_empty() || protocol == "0" {
        return server;
    }
    let object = |key: &str| match server.get(key) {
        Some(Value::Object(map)) => map.clone(),
        _ => Row::new(),
    };
    let (tls, network) = (object("tls_settings"), object("network_settings"));
    let name = match tls.get("server_name") {
        Some(name) if name != "" => name.clone(),
        _ => Value::Null,
    };
    let insecure = Value::from(tls.get("allow_insecure").map_or(0, php::int));
    let mut set = |column: &str, value: Value| server.insert(column.to_owned(), value);
    match protocol.as_str() {
        "vmess" => {
            let mut own = Row::from_iter([("serverName".to_owned(), name), ("allowInsecure".to_owned(), insecure)]);
            for (key, value) in tls {
                own.entry(key).or_insert(value);
            }
            set("networkSettings", network.into());
            set("tlsSettings", own.into());
        }
        "trojan" => {
            set("server_name", name);
            set("allow_insecure", insecure);
        }
        "hysteria2" => {
            set("version", 2.into());
            set("server_name", name);
            set("insecure", insecure);
        }
        "tuic" | "anytls" => {
            set("server_name", name);
            set("insecure", insecure);
        }
        "shadowsocks" => {
            // The HTTP obfuscation of the shadowsocks table's own columns.
            let host = network.get("Host").filter(|v| !v.is_null()).cloned();
            let path = network.get("path").filter(|v| !v.is_null()).cloned();
            if server.get("network").is_some_and(|network| network == "http") {
                let mut set = |column: &str, value: Value| server.insert(column.to_owned(), value);
                set("obfs", "http".into());
                set("obfs-host", host.unwrap_or_else(|| "".into()));
                set("obfs-path", path.unwrap_or_else(|| "/".into()));
            }
        }
        _ => {}
    }
    let kind = if protocol == "hysteria2" { "hysteria" } else { &protocol };
    server.insert("type".to_owned(), kind.into());
    server
}
