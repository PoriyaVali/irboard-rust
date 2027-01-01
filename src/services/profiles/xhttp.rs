//! XHTTP options as Xray reads them, for each client format a subscription is served in (PHP Irboard: Xhttp.php).
//!
//! Xray reads a node's settings so: when `extra` is there, the settings are extra's, and only path, host and mode come
//! from the top level. A share link carries path, host, mode and extra, so whatever a client must agree on with the
//! node travels in extra, and in the matching options of each client format.

use super::{
    json,
    php::{self, Row},
    transport::Family,
};
use serde_json::{Value, json};

/// SplitHTTPConfig's booleans and plain integers. The others are texts, or ranges, which Xray also takes as texts.
const BOOLS: [&str; 3] = ["noGRPCHeader", "noSSEHeader", "xPaddingObfsMode"];
const INTS: [&str; 2] = ["scMaxBufferedPosts", "serverMaxHeaderBytes"];
/// What Xray reads as an object. An empty one means nothing, and written as `[]` it fails the node.
const OBJECTS: [&str; 3] = ["headers", "xmux", "downloadSettings"];

/// Xray's name for each option and mihomo's.
const MIHOMO: [(&str, &str); 22] = [
    ("headers", "headers"),
    ("noGRPCHeader", "no-grpc-header"),
    ("xPaddingBytes", "x-padding-bytes"),
    ("xPaddingObfsMode", "x-padding-obfs-mode"),
    ("xPaddingKey", "x-padding-key"),
    ("xPaddingHeader", "x-padding-header"),
    ("xPaddingPlacement", "x-padding-placement"),
    ("xPaddingMethod", "x-padding-method"),
    ("uplinkHTTPMethod", "uplink-http-method"),
    ("sessionIDPlacement", "session-placement"),
    ("sessionPlacement", "session-placement"),
    ("sessionIDKey", "session-key"),
    ("sessionKey", "session-key"),
    ("sessionIDTable", "session-table"),
    ("sessionIDLength", "session-length"),
    ("seqPlacement", "seq-placement"),
    ("seqKey", "seq-key"),
    ("uplinkDataPlacement", "uplink-data-placement"),
    ("uplinkDataKey", "uplink-data-key"),
    ("uplinkChunkSize", "uplink-chunk-size"),
    ("scMaxEachPostBytes", "sc-max-each-post-bytes"),
    ("scMinPostsIntervalMs", "sc-min-posts-interval-ms"),
];
const MIHOMO_XMUX: [(&str, &str); 5] = [
    ("maxConcurrency", "max-concurrency"),
    ("maxConnections", "max-connections"),
    ("cMaxReuseTimes", "c-max-reuse-times"),
    ("hMaxRequestTimes", "h-max-request-times"),
    ("hMaxReusableSecs", "h-max-reusable-secs"),
];
/// The ones Stash documents for its xhttp-opts.
const STASH: [&str; 14] = [
    "path",
    "host",
    "mode",
    "download-settings",
    "headers",
    "no-grpc-header",
    "x-padding-bytes",
    "x-padding-obfs-mode",
    "x-padding-key",
    "x-padding-header",
    "x-padding-placement",
    "x-padding-method",
    "sc-max-each-post-bytes",
    "sc-min-posts-interval-ms",
];

/// The settings with their values in Xray's types and no empty object written as an empty array.
pub fn normalize(settings: &Value) -> Value {
    let Value::Object(settings) = settings else {
        return settings.clone();
    };
    let mut settings = level(settings.clone());
    if let Some(extra) = settings.get("extra") {
        let read = match extra {
            Value::String(text) => serde_json::from_str(text).ok().filter(is_array),
            _ => None,
        };
        match read.as_ref().unwrap_or(extra) {
            Value::Null => _ = settings.shift_remove("extra"),
            Value::Object(extra) => {
                let extra = level(extra.clone());
                settings.insert("extra".to_owned(), extra.into());
            }
            _ => {}
        }
    }
    settings.into()
}

/// Everything but path, host and mode that the node is configured with, as Xray takes it: extra when it is there, the
/// rest of the settings otherwise.
pub fn client_settings(settings: &Value) -> Row {
    let Value::Object(mut settings) = normalize(settings) else {
        return Row::new();
    };
    match settings.shift_remove("extra") {
        Some(Value::Object(extra)) => extra,
        Some(_) => Row::new(),
        None => {
            settings.retain(|key, _| !matches!(key.as_str(), "path" | "host" | "mode"));
            settings
        }
    }
}

/// A share link's extra parameter, unless there is nothing to say.
pub fn link_extra(settings: &Value) -> Option<String> {
    let extra = client_settings(settings);
    (!extra.is_empty()).then(|| json::encode(&extra.into(), json::UNESCAPED))
}

/// The `xhttp-opts` of mihomo or Stash for the node, or None when the client cannot reach it. `reality` says whether
/// the node's own connection is REALITY.
pub fn clash_options(settings: &Value, client: Family, reality: bool) -> Option<Row> {
    let settings = normalize(settings);
    let mut options = Row::new();
    for key in ["path", "host", "mode"] {
        if let Some(value) = set_text(php::at(&settings, &[key])) {
            options.insert(key.to_owned(), value.into());
        }
    }
    let extra = client_settings(&settings);
    for (from, to) in MIHOMO {
        let Some(value) = extra.get(from).filter(|_| !options.contains_key(to)) else {
            continue;
        };
        let value = match value {
            _ if to == "headers" => header_texts(value).map(Value::Object),
            Value::Bool(_) => Some(value.clone()),
            _ => set_text(Some(value)).map(Value::String),
        };
        if let Some(value) = value {
            options.insert(to.to_owned(), value);
        }
    }
    // Told only to obfuscate, mihomo sends no padding at all and the node refuses every request. These are the places
    // where Xray looks for the padding by default.
    if options.get("x-padding-obfs-mode") == Some(&Value::Bool(true)) {
        for (key, default) in [
            ("x-padding-key", "x_padding"),
            ("x-padding-header", "X-Padding"),
            ("x-padding-placement", "queryInHeader"),
            ("x-padding-method", "repeat-x"),
        ] {
            options.entry(key).or_insert_with(|| default.into());
        }
    }
    if let Some(reuse) = reuse_settings(extra.get("xmux")) {
        options.insert("reuse-settings".to_owned(), reuse.into());
    }
    if let Some(Value::Object(download)) = extra.get("downloadSettings") {
        let download = download_settings(&download.clone().into(), client, reality)?;
        options.insert("download-settings".to_owned(), download.into());
    }
    if client == Family::Stash {
        if needs_more_than_stash_has(&options) {
            return None;
        }
        options.retain(|key, _| STASH.contains(&key.as_str()));
    }
    Some(options)
}

/// Whether the node makes its clients do something Stash has no option for: send the uplink with another method, or put
/// the session, the sequence number or the uplink data somewhere else than by default. The node would refuse it.
fn needs_more_than_stash_has(options: &Row) -> bool {
    let differs = |key: &str, default: &str| options.get(key).is_some_and(|value| php::text(value) != default);
    options
        .get("uplink-http-method")
        .is_some_and(|method| !php::text(method).eq_ignore_ascii_case("POST"))
        || differs("session-placement", "path")
        || differs("seq-placement", "path")
        || options
            .get("uplink-data-placement")
            .is_some_and(|place| ["cookie", "header"].contains(&php::text(place).as_str()))
}

fn reuse_settings(xmux: Option<&Value>) -> Option<Row> {
    let xmux = xmux?;
    let mut reuse = Row::new();
    for (from, to) in MIHOMO_XMUX {
        if let Some(value) = set_text(php::at(xmux, &[from])) {
            reuse.insert(to.to_owned(), value.into());
        }
    }
    if let Some(period) = php::at(xmux, &["hKeepAlivePeriod"]).filter(|v| php::is_numeric(v)) {
        reuse.insert("h-keep-alive-period".to_owned(), php::int(period).into());
    }
    (!reuse.is_empty()).then_some(reuse)
}

/// `download-settings` from Xray's downloadSettings, a stream setting of its own; None when the profile cannot carry it.
///
/// Whatever is left out here, mihomo takes from the node's own connection: its path, host and headers, its server name
/// and certificate check, its REALITY and its ECH. Xray builds the download leg from downloadSettings alone, so each of
/// these is said as Xray decides it.
fn download_settings(download: &Value, client: Family, reality: bool) -> Option<Row> {
    let xhttp = php::at(download, &["xhttpSettings"])
        .filter(|settings| settings.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    // Path and host come from the leg's top level, the rest from its extra, as for the node's own settings.
    let effective = client_settings(&xhttp);
    let security = php::at(download, &["security"]).map_or_else(|| "none".to_owned(), php::text);
    let section = if security == "reality" {
        "realitySettings"
    } else {
        "tlsSettings"
    };
    let secure = download.get(section).unwrap_or(&Value::Null);
    let secure_text = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| php::at(secure, &[key]))
            .map(php::text)
            .unwrap_or_default()
    };
    let address = set_text(php::at(download, &["address"]));
    let encrypted = matches!(security.as_str(), "tls" | "reality");
    if !encrypted && !matches!(security.as_str(), "none" | "") {
        return None;
    }
    // The leg's server name: its own, else its address.
    let server_name = php::filled(php::at(secure, &["serverName"]).filter(|_| encrypted))
        .map(php::text)
        .or_else(|| address.clone());

    let mut out = Row::new();
    let mut set = |key: &str, value: Value| out.insert(key.to_owned(), value);
    set(
        "path",
        set_text(php::at(&xhttp, &["path"]))
            .unwrap_or_else(|| "/".to_owned())
            .into(),
    );
    // Host: the leg's own, else its server name, else its address.
    if let Some(host) = set_text(php::at(&xhttp, &["host"])).or_else(|| server_name.clone()) {
        set("host", host.into());
    }
    if let Some(headers) = effective.get("headers").and_then(header_texts) {
        set("headers", headers.into());
    }
    if client != Family::Stash
        && let Some(reuse) = reuse_settings(effective.get("xmux"))
    {
        set("reuse-settings", reuse.into());
    }
    if let Some(address) = address {
        set("server", address.into());
    }
    if let Some(port) = php::at(download, &["port"]).filter(|v| php::is_numeric(v)) {
        set("port", php::int(port).into());
    }
    set("tls", encrypted.into());
    if encrypted && let Some(name) = server_name {
        let key = if client == Family::Stash { "sni" } else { "servername" };
        set(key, name.into());
    }
    if security == "reality" {
        let fingerprint = Some(secure_text(&["fingerprint"])).filter(|f| !f.is_empty() && f != "0");
        set("client-fingerprint", fingerprint.as_deref().unwrap_or("chrome").into());
        set(
            "reality-opts",
            json!({"public-key": secure_text(&["password", "publicKey"]), "short-id": secure_text(&["shortId"])}),
        );
    } else {
        if security == "tls" {
            if let Some(fingerprint) = php::filled(php::at(secure, &["fingerprint"])) {
                set("client-fingerprint", php::text(fingerprint).into());
            }
            if let Some(alpn) = php::filled(php::at(secure, &["alpn"])) {
                let list = match alpn {
                    Value::Array(list) => list.iter().map(php::text).collect(),
                    one => vec![php::text(one)],
                };
                set("alpn", list.into());
            }
            let insecure = php::filled(php::at(secure, &["allowInsecure"])).is_some();
            set("skip-cert-verify", insecure.into());
        }
        if reality {
            // Not the node's REALITY: an empty key turns it off in mihomo. Stash documents no such override.
            if client == Family::Stash {
                return None;
            }
            set("reality-opts", json!({"public-key": ""}));
        }
    }
    if client != Family::Stash {
        // Nor the node's ECH, which Xray's leg does not have unless its own settings give it one; that is not carried
        // over.
        set("ech-opts", json!({"enable": false}));
    }
    Some(out)
}

/// `isset($value) && $value !== ''`, as a text.
fn set_text(value: Option<&Value>) -> Option<String> {
    value
        .filter(|value| !value.is_null() && !is_array(value))
        .map(|value| match value {
            Value::Bool(false) => String::new(),
            value => php::text(value),
        })
        .filter(|text| !text.is_empty())
}

fn header_texts(headers: &Value) -> Option<Row> {
    let Value::Object(headers) = headers else {
        return None;
    };
    let headers: Row = headers
        .iter()
        .filter(|(_, value)| !is_array(value))
        .map(|(name, value)| (name.clone(), php::text(value).into()))
        .collect();
    (!headers.is_empty()).then_some(headers)
}

fn is_array(value: &Value) -> bool {
    value.is_array() || value.is_object()
}

fn level(mut level: Row) -> Row {
    as_bools(&mut level, &BOOLS);
    as_ints(&mut level, &INTS);
    if let Some(Value::Object(xmux)) = level.get_mut("xmux") {
        as_ints(xmux, &["hKeepAlivePeriod"]);
    }
    if let Some(Value::Object(download)) = level.get_mut("downloadSettings") {
        normalize_download(download);
    }
    drop_empty(&mut level, &OBJECTS);
    level
}

/// downloadSettings is a stream setting: what the admin's form sends there is typed as Xray's StreamConfig takes it.
fn normalize_download(download: &mut Row) {
    as_ints(download, &["port"]);
    if let Some(xhttp) = download
        .get_mut("xhttpSettings")
        .filter(|settings| settings.is_object())
    {
        *xhttp = normalize(xhttp);
    }
    type Typed = (&'static str, &'static [&'static str], &'static [&'static str]);
    const TYPED: [Typed; 3] = [
        (
            "tlsSettings",
            &["allowInsecure", "disableSystemRoot", "enableSessionResumption"],
            &[],
        ),
        ("realitySettings", &["show"], &[]),
        (
            "sockopt",
            &["acceptProxyProtocol", "tcpMptcp", "penetrate", "v6only"],
            &[
                "mark",
                "tcpKeepAliveInterval",
                "tcpKeepAliveIdle",
                "tcpUserTimeout",
                "tcpMaxSeg",
                "tcpWindowClamp",
            ],
        ),
    ];
    for (section, bools, ints) in TYPED {
        if let Some(Value::Object(section)) = download.get_mut(section) {
            as_bools(section, bools);
            as_ints(section, ints);
            // A boolean, or a number of pending connections.
            if section.get("tcpFastOpen").is_some_and(Value::is_string) {
                as_ints(section, &["tcpFastOpen"]);
                as_bools_of_texts(section, "tcpFastOpen");
            }
        }
    }
    drop_empty(
        download,
        &["tlsSettings", "realitySettings", "sockopt", "xhttpSettings"],
    );
}

fn as_bools(row: &mut Row, keys: &[&str]) {
    for key in keys {
        if let Some(value) = row.get_mut(*key)
            && let Some(flag) = php::as_bool(value)
        {
            *value = flag.into();
        }
    }
}

fn as_bools_of_texts(row: &mut Row, key: &str) {
    if row.get(key).is_some_and(Value::is_string) {
        as_bools(row, &[key]);
    }
}

fn as_ints(row: &mut Row, keys: &[&str]) {
    for key in keys {
        if let Some(value) = row.get_mut(*key)
            && let Value::String(text) = value
        {
            let digits = text.trim();
            let digits = digits.strip_prefix('-').unwrap_or(digits);
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                *value = php::int(value).into();
            }
        }
    }
}

fn drop_empty(row: &mut Row, keys: &[&str]) {
    row.retain(|key, value| {
        !keys.contains(&key.as_str())
            || match value {
                Value::Null => false,
                Value::Array(list) => !list.is_empty(),
                Value::Object(map) => !map.is_empty(),
                _ => true,
            }
    });
}
