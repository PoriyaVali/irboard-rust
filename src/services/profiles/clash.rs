//! Profiles of the Clash family (PHP Irboard: Clash.php, ClashMeta.php, Mihomo.php, ClashVerge.php, ClashNyanpasu.php
//! and Mihomo/Outbound.php). All of them are the administrator's template with the customer's nodes in its groups.

use super::{
    Account, Site, groups, left_out, mihomo,
    php::{self, Row, Set, is_one},
    template,
    transport::{self, Encryption, Family},
    xhttp, yaml,
};
use crate::services::node_crypto;
use serde_json::{Value, json};

/// The clients that read the same file but not the same nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavour {
    /// The program of old: Shadowsocks, VMess and Trojan.
    Plain,
    /// mihomo itself and what is built on our fork of it.
    Meta,
    /// Programs with the mihomo of everybody else.
    Verge,
}

pub fn profile(flavour: Flavour, account: &Account, servers: &[Row], site: &Site) -> laravel::Result<String> {
    let template = template::read(&site.rules, "clash.yaml")?;
    let config = groups::with_app_name(&template.config, &site.name);
    let proxies = proxies(&config, servers, &site.name, |server| {
        flavour.proxy(server, &account.uuid)
    });
    Ok(yaml::dump(&groups::fill(config, proxies)))
}

/// The proxies mihomo can read, every one under a name of its own.
pub fn proxies(config: &Value, servers: &[Row], app: &str, build: impl Fn(&Row) -> Option<Row>) -> Vec<Row> {
    let mut names = groups::Names::of_template(config);
    servers
        .iter()
        .filter_map(|server| {
            let mut proxy = build(server)?;
            if let Err(reason) = mihomo::check(&proxy) {
                left_out(server, reason);
                return None;
            }
            let name = php::text_of(&proxy, &["name"]).replace("$app_name", app);
            proxy.set("name", names.claim(&name));
            Some(proxy)
        })
        .collect()
}

impl Flavour {
    fn proxy(self, server: &Row, uuid: &str) -> Option<Row> {
        if self == Self::Plain {
            return plain(&transport::unwrap(server.clone()), uuid);
        }
        if let Some(Value::Object(own)) = server.get("mihomo") {
            // The lines with a customer's traffic and dates are copies of a node under another name.
            let mut own = own.clone();
            own.set("name", server.get("name").cloned().unwrap_or_default());
            return Some(own);
        }
        let server = transport::unwrap(server.clone());
        match php::text_of(&server, &["type"]).as_str() {
            "trusttunnel" => Some(trusttunnel(&server, uuid)),
            "shadowsocks" => Some(shadowsocks(&server, uuid)),
            "vmess" => vmess(&server, uuid),
            "vless" => vless(&server, uuid),
            "trojan" => Some(trojan(&server, uuid)),
            "tuic" => Some(tuic(&server, uuid)),
            // Only our fork reads reality-opts here; anywhere else the node looks fine and never connects.
            "anytls" if self != Self::Meta && server.get("tls").is_some_and(|tls| php::int(tls) == 2) => None,
            "anytls" => anytls(&server, uuid),
            "hysteria" => Some(hysteria(&server, uuid)),
            _ => None,
        }
    }
}

/// Name, type, server and port, which every proxy begins with.
pub fn proxy(server: &Row, kind: &str) -> Row {
    let of = |column: &str| server.get(column).cloned().unwrap_or_default();
    Row::from_iter([
        ("name".to_owned(), of("name")),
        ("type".to_owned(), kind.into()),
        ("server".to_owned(), of("host")),
        ("port".to_owned(), of("port")),
    ])
}

/// What a Shadowsocks customer logs in with: the ciphers of 2022 have a key of the server and one of the customer.
pub fn shadowsocks_password(server: &Row, uuid: &str) -> String {
    let length = match php::text_of(server, &["cipher"]).as_str() {
        "2022-blake3-aes-128-gcm" => 16,
        "2022-blake3-aes-256-gcm" => 32,
        _ => return uuid.to_owned(),
    };
    let created = server.get("created_at").map_or(0, php::int);
    format!(
        "{}:{}",
        node_crypto::server_key(created, length),
        node_crypto::uuid_to_base64(uuid, length)
    )
}

pub fn shadowsocks(server: &Row, uuid: &str) -> Row {
    let mut proxy = proxy(server, "ss");
    proxy.set("cipher", server.get("cipher").cloned().unwrap_or_default());
    proxy.set("password", shadowsocks_password(server, uuid));
    proxy.set("udp", true);
    if let Some(options) = http_obfuscation(server) {
        proxy.set("plugin", "obfs");
        proxy.set("plugin-opts", options);
    }
    proxy
}

/// The options of simple-obfs, from the node's own columns or its transport.
fn http_obfuscation(server: &Row) -> Option<Row> {
    let mut options = Row::from_iter([("mode".to_owned(), "http".into())]);
    let (host, path) = if server.get("obfs").is_some_and(|obfs| obfs == "http") {
        (php::first(server, &["obfs-host"]), php::first(server, &["obfs-path"]))
    } else {
        let settings = server.get("network_settings").unwrap_or(&Value::Null);
        let host = php::at(settings, &["Host"]);
        if server.get("network").is_none_or(|network| network != "http") || host.is_none() {
            return None;
        }
        (host, php::at(settings, &["path"]))
    };
    options.set("host", host.map(php::text).unwrap_or_default());
    if let Some(path) = path {
        options.set("path", php::text(path));
    }
    Some(options)
}

pub fn vmess(server: &Row, uuid: &str) -> Option<Row> {
    let network = transport::network(server);
    // mihomo carries XHTTP for VLESS only.
    if network == "xhttp" || !transport::carries(Family::Mihomo, &network) {
        return None;
    }
    let mut proxy = proxy(server, "vmess");
    proxy.set("uuid", uuid);
    proxy.set("alterId", 0);
    proxy.set("cipher", transport::vmess_cipher(server));
    proxy.set("udp", true);
    // Without XUDP, UDP is bound to its first destination, and a second one (STUN, games) never answers.
    proxy.set("packet-encoding", "xudp");
    if php::filled(server.get("tls")).is_some() {
        proxy.set("tls", true);
        let tls = transport::tls_settings(server);
        if php::filled(php::at(tls, &["allowInsecure"])).is_some() {
            proxy.set("skip-cert-verify", true);
        }
        if let Some(name) = php::filled(php::at(tls, &["serverName"])) {
            proxy.set("servername", name.clone());
        }
        add_ech(&mut proxy, tls);
    }
    add_transport(&mut proxy, &network, transport::settings(server));
    Some(proxy)
}

fn vless(server: &Row, uuid: &str) -> Option<Row> {
    let network = transport::network(server);
    if !transport::carries(Family::Mihomo, &network) {
        return None;
    }
    let mut proxy = proxy(server, "vless");
    proxy.set("uuid", uuid);
    proxy.set("udp", true);
    if let Some(flow) = php::filled(server.get("flow")) {
        proxy.set("flow", flow.clone());
    }
    let tls = server.get("tls_settings").unwrap_or(&Value::Null);
    let security = server.get("tls").map_or(0, php::int);
    if security != 0 {
        proxy.set("tls", true);
        proxy.set("skip-cert-verify", is_one(php::at(tls, &["allow_insecure"])));
        let browser = php::filled(php::at(tls, &["fingerprint"]));
        proxy.set(
            "client-fingerprint",
            browser.cloned().unwrap_or_else(|| "chrome".into()),
        );
        if let Some(name) = php::filled(php::at(tls, &["server_name"])) {
            proxy.set("servername", name.clone());
        }
        if security == 2 {
            proxy.set("reality-opts", reality(tls)?);
        }
        add_ech(&mut proxy, tls);
    }
    let settings = server.get("network_settings").unwrap_or(&Value::Null);
    if network == "xhttp" {
        // Everything the node is configured with: a client left to its defaults is refused by a node whose padding,
        // placements or uplink method differ.
        proxy.set("network", "xhttp");
        proxy.set(
            "xhttp-opts",
            xhttp::clash_options(settings, Family::Mihomo, security == 2)?,
        );
    } else {
        add_transport(&mut proxy, &network, settings);
    }
    if let Some(encryption) =
        Encryption::of(server).filter(|_| php::filled(server.get("encryption_settings")).is_some())
    {
        proxy.set("encryption", encryption.joined());
    }
    Some(proxy)
}

/// REALITY's options, or None for a node without a key: nothing connects to that one.
pub fn reality(tls: &Value) -> Option<Value> {
    let of = |key: &str| php::at(tls, &[key]).map(php::text).unwrap_or_default();
    (!of("public_key").is_empty()).then(|| json!({"public-key": of("public_key"), "short-id": of("short_id")}))
}

/// The options of Encrypted Client Hello. A configuration of the node's own is one Base64 text in mihomo; PHP puts it
/// in a list, which mihomo refuses.
fn add_ech(proxy: &mut Row, tls: &Value) {
    let options = match php::at(tls, &["ech"]).map(php::text).as_deref() {
        Some("cloudflare") => json!({"enable": true, "query-server-name": "cloudflare-ech.com"}),
        Some("custom") => match ech_config(tls) {
            Some(config) => json!({"enable": true, "config": config}),
            None => return,
        },
        _ => return,
    };
    proxy.set("ech-opts", options);
}

/// The node's ECH configuration as one line of Base64.
pub fn ech_config(tls: &Value) -> Option<String> {
    let config = match php::filled(php::at(tls, &["ech_config"]))? {
        Value::Array(lines) => lines.iter().map(php::text).collect::<Vec<_>>().join("\n"),
        text => php::text(text),
    };
    let lines = config.lines().filter(|line| !line.contains("-----"));
    Some(lines.flat_map(str::split_whitespace).collect())
}

/// The options of TCP with an HTTP header, WebSocket, gRPC and HTTPUpgrade. What a node leaves open is left out: PHP
/// writes an empty list there, which mihomo refuses.
fn add_transport(proxy: &mut Row, network: &str, settings: &Value) {
    let text = |path: &[&str]| php::filled(php::at(settings, path)).map(first_text);
    let (network, name, options) = match network {
        "tcp" if transport::has_http_header(settings) => {
            let request = php::at(settings, &["header", "request"]).unwrap_or(&Value::Null);
            let mut options = Row::new();
            if let Some(host) = php::at(request, &["headers", "Host"]) {
                options.set("headers", json!({"Host": as_list(host)}));
            }
            if let Some(path) = php::at(request, &["path"]) {
                options.set("path", as_list(path));
            }
            ("http", "http-opts", options)
        }
        "ws" => {
            let mut options = Row::new();
            if let Some(path) = text(&["path"]) {
                options.set("path", path);
            }
            if let Some(host) = text(&["headers", "Host"]) {
                options.set("headers", json!({"Host": host}));
            }
            ("ws", "ws-opts", options)
        }
        "grpc" => {
            let service =
                php::at(settings, &["serviceName"]).map(|name| ("grpc-service-name".to_owned(), name.clone()));
            ("grpc", "grpc-opts", service.into_iter().collect())
        }
        // mihomo's HTTPUpgrade is its WebSocket with v2ray-http-upgrade.
        "httpupgrade" => match transport::mihomo_http_upgrade(settings) {
            Value::Object(options) => ("ws", "ws-opts", options),
            _ => return,
        },
        _ => return,
    };
    proxy.set("network", network);
    if !options.is_empty() {
        proxy.set(name, options);
    }
}

/// Values mihomo reads as lists, which an administrator may have written as one text.
pub fn as_list(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(list) => list.iter().map(|item| php::text(item).into()).collect(),
        one => vec![php::text(one).into()],
    }
}

/// Values mihomo reads as one text, which an administrator may have written as a list.
fn first_text(value: &Value) -> String {
    match value {
        Value::Array(list) => list.first().map(php::text).unwrap_or_default(),
        one => php::text(one),
    }
}

pub fn trojan(server: &Row, uuid: &str) -> Row {
    let mut proxy = proxy(server, "trojan");
    proxy.set("password", uuid);
    proxy.set("udp", true);
    add_trojan_transport(&mut proxy, server);
    let tls = server.get("tls_settings").unwrap_or(&Value::Null);
    proxy.set("sni", own_or(server, "server_name", php::at(tls, &["server_name"])));
    proxy.set("skip-cert-verify", is_insecure(server, "allow_insecure"));
    add_ech(&mut proxy, tls);
    proxy
}

fn add_trojan_transport(proxy: &mut Row, server: &Row) {
    let settings = server.get("network_settings").unwrap_or(&Value::Null);
    let of = |path: &[&str]| php::at(settings, path).map(first_text);
    match php::text_of(server, &["network"]).as_str() {
        "grpc" => {
            proxy.set("network", "grpc");
            if let Some(service) = of(&["serviceName"]) {
                proxy.set("grpc-opts", json!({"grpc-service-name": service}));
            }
        }
        "ws" => {
            proxy.set("network", "ws");
            let mut options = Row::new();
            if let Some(path) = of(&["path"]) {
                options.set("path", path);
            }
            if let Some(host) = of(&["headers", "Host"]) {
                options.set("headers", json!({"Host": host}));
            }
            if !options.is_empty() {
                proxy.set("ws-opts", options);
            }
        }
        _ => {}
    }
}

/// `$server[$column] ?? ($other ?? '')`
pub fn own_or(server: &Row, column: &str, other: Option<&Value>) -> String {
    php::first(server, &[column])
        .or(other)
        .map(php::text)
        .unwrap_or_default()
}

/// Whether a client is told not to check the node's certificate: by the column of its table or its TLS settings.
pub fn is_insecure(server: &Row, column: &str) -> bool {
    let tls = server.get("tls_settings").unwrap_or(&Value::Null);
    is_one(php::first(server, &[column]).or_else(|| php::at(tls, &["allow_insecure"])))
}

pub fn tuic(server: &Row, uuid: &str) -> Row {
    let is_on = |column: &str| php::filled(server.get(column)).is_some();
    let mut proxy = proxy(server, "tuic");
    proxy.set("uuid", uuid);
    proxy.set("password", uuid);
    proxy.set("alpn", json!(["h3"]));
    proxy.set("disable-sni", is_on("disable_sni"));
    proxy.set("reduce-rtt", is_on("zero_rtt_handshake"));
    proxy.set(
        "udp-relay-mode",
        own_or(server, "udp_relay_mode", Some(&"native".into())),
    );
    proxy.set(
        "congestion-controller",
        own_or(server, "congestion_control", Some(&"cubic".into())),
    );
    proxy.set("skip-cert-verify", is_insecure(server, "insecure"));
    let tls = server.get("tls_settings").unwrap_or(&Value::Null);
    proxy.set("sni", own_or(server, "server_name", php::at(tls, &["server_name"])));
    proxy
}

fn anytls(server: &Row, uuid: &str) -> Option<Row> {
    let tls = server.get("tls_settings").unwrap_or(&Value::Null);
    let mut proxy = proxy(server, "anytls");
    proxy.set("password", uuid);
    proxy.set("client-fingerprint", "chrome");
    proxy.set("udp", true);
    proxy.set("alpn", json!(["h2", "http/1.1"]));
    proxy.set("sni", own_or(server, "server_name", php::at(tls, &["server_name"])));
    proxy.set("skip-cert-verify", is_insecure(server, "insecure"));
    if server.get("tls").is_some_and(|tls| php::int(tls) == 2) {
        proxy.set("reality-opts", reality(tls)?);
    }
    Some(proxy)
}

/// The first port of a node that listens on a range or several, and all of them when there are more.
pub fn ports(server: &Row) -> (i64, Option<String>) {
    let all = php::text_of(server, &["port"]);
    let first = php::int(&all.split([',', '-']).next().unwrap_or_default().into());
    (first, all.contains([',', '-']).then_some(all))
}

fn hysteria(server: &Row, uuid: &str) -> Row {
    let of = |column: &str| server.get(column).cloned().unwrap_or_default();
    let (first, all) = ports(server);
    let mut proxy = Row::from_iter([("name".to_owned(), of("name")), ("server".to_owned(), of("host"))]);
    proxy.set("port", first);
    if let Some(all) = all {
        proxy.set("ports", all.as_str());
        proxy.set("mport", all);
    }
    proxy.set("udp", true);
    proxy.set("skip-cert-verify", is_one(server.get("insecure")));
    if let Some(name) = php::first(server, &["server_name"]) {
        proxy.set("sni", name.clone());
    }
    let obfs = php::first(server, &["obfs"]);
    if server.get("version").is_none_or(|version| php::int(version) == 2) {
        proxy.set("type", "hysteria2");
        proxy.set("password", uuid);
        if let Some(obfs) = obfs {
            proxy.set("obfs", obfs.clone());
            proxy.set("obfs-password", of("obfs_password"));
        }
    } else {
        proxy.set("type", "hysteria");
        proxy.set("auth_str", uuid);
        if let Some(password) = php::first(server, &["obfs_password"]).filter(|_| obfs.is_some()) {
            proxy.set("obfs", password.clone());
        }
        // The node sends what its customers receive.
        proxy.set("up", of("down_mbps"));
        proxy.set("down", of("up_mbps"));
        proxy.set("protocol", "udp");
    }
    proxy
}

fn trusttunnel(server: &Row, uuid: &str) -> Row {
    let host = php::text_of(server, &["host"]);
    let hostname = php::filled_text(server, &["hostname"]).unwrap_or_else(|| host.clone());
    let sni = php::filled_text(server, &["custom_sni"]).unwrap_or_else(|| hostname.clone());
    let is_self_signed = own_or(server, "cert_type", Some(&"self-signed".into())) == "self-signed";
    let mut proxy = proxy(server, "trusttunnel");
    proxy.set("port", server.get("port").map_or(0, php::int));
    proxy.set("username", uuid);
    proxy.set("password", uuid);
    proxy.set("udp", true);
    proxy.set("health-check", true);
    proxy.set("sni", sni.as_str());
    proxy.set("quic", php::text_of(server, &["upstream_protocol"]) == "http3");
    proxy.set("skip-cert-verify", is_self_signed);
    // The certificate is the hostname's, whichever name is presented.
    if !is_self_signed && !sni.eq_ignore_ascii_case(&hostname) {
        proxy.set("name-cert-verify", hostname);
    }
    proxy
}

/// The three kinds the program of old knows, with the transports it has.
pub fn plain(server: &Row, uuid: &str) -> Option<Row> {
    const CIPHERS: [&str; 4] = ["aes-128-gcm", "aes-192-gcm", "aes-256-gcm", "chacha20-ietf-poly1305"];
    let has_transport = ["tcp", "ws", "grpc"].contains(&transport::network(server).as_str());
    match php::text_of(server, &["type"]).as_str() {
        "shadowsocks" if CIPHERS.contains(&php::text_of(server, &["cipher"]).as_str()) => {
            let mut proxy = proxy(server, "ss");
            proxy.set("cipher", server.get("cipher").cloned().unwrap_or_default());
            proxy.set("password", uuid);
            proxy.set("udp", true);
            if server.get("obfs").is_some_and(|obfs| obfs == "http") {
                let host = php::first(server, &["obfs-host"]).map(|host| ("host".to_owned(), host.clone()));
                let mode = ("mode".to_owned(), "http".into());
                proxy.set("plugin", "obfs");
                proxy.set("plugin-opts", [mode].into_iter().chain(host).collect::<Row>());
            }
            Some(proxy)
        }
        "vmess" if has_transport => Some(plain_vmess(server, uuid)),
        "trojan" if has_transport => {
            let tls = server.get("tls_settings").unwrap_or(&Value::Null);
            let mut proxy = proxy(server, "trojan");
            proxy.set("password", uuid);
            proxy.set("udp", true);
            add_trojan_transport(&mut proxy, server);
            proxy.set("sni", own_or(server, "server_name", php::at(tls, &["server_name"])));
            let insecure = php::at(tls, &["allow_insecure"]).or_else(|| server.get("allow_insecure"));
            proxy.set("skip-cert-verify", insecure.map_or(0, php::int) == 1);
            Some(proxy)
        }
        _ => None,
    }
}

fn plain_vmess(server: &Row, uuid: &str) -> Row {
    let settings = php::first(server, &["network_settings", "networkSettings"]).unwrap_or(&Value::Null);
    let network = transport::network(server);
    let mut proxy = proxy(server, "vmess");
    proxy.set("uuid", uuid);
    proxy.set("alterId", 0);
    let cipher = php::at(settings, &["security"])
        .map(php::text)
        .filter(|_| network == "ws");
    let known = ["auto", "none", "aes-128-gcm", "chacha20-poly1305"];
    proxy.set(
        "cipher",
        cipher.as_deref().filter(|c| known.contains(c)).unwrap_or("auto"),
    );
    proxy.set("udp", true);
    if php::filled(server.get("tls")).is_some() {
        let tls = php::first(server, &["tls_settings", "tlsSettings"]).unwrap_or(&Value::Null);
        let of = |keys: [&str; 2]| keys.iter().find_map(|key| php::at(tls, &[key]));
        proxy.set("tls", true);
        let insecure = of(["allow_insecure", "allowInsecure"]).map_or(0, php::int);
        proxy.set("skip-cert-verify", insecure == 1);
        proxy.set(
            "servername",
            of(["server_name", "serverName"]).map(php::text).unwrap_or_default(),
        );
    }
    add_transport(&mut proxy, &network, settings);
    proxy
}
