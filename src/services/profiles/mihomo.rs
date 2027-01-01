//! What mihomo refuses. It reads a profile as a whole: one proxy it cannot read, and the customer has no profile at
//! all. So every node's proxy is looked at here before it goes into one (the checks of mihomo 1.19's own constructors,
//! and of PHP Irboard's ProtocolValidator.php, which turns such nodes away when they are saved).

use super::{
    php::{self, Row},
    ssh_keys,
};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde_json::Value;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::LazyLock,
};

type Check = Result<(), &'static str>;

fn need(fine: bool, problem: &'static str) -> Check {
    if fine { Ok(()) } else { Err(problem) }
}

/// The names mihomo has taken itself.
pub const RESERVED_NAMES: [&str; 7] = [
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "COMPATIBLE",
    "PASS",
    "PASS-RULE",
    "GLOBAL",
];

const SHADOWSOCKS_CIPHERS: [&str; 30] = [
    "aes-128-gcm",
    "aes-192-gcm",
    "aes-256-gcm",
    "chacha20-ietf-poly1305",
    "xchacha20-ietf-poly1305",
    "chacha8-ietf-poly1305",
    "xchacha8-ietf-poly1305",
    "rabbit128-poly1305",
    "aes-128-ccm",
    "aes-192-ccm",
    "aes-256-ccm",
    "aes-128-gcm-siv",
    "aes-256-gcm-siv",
    "aegis-128l",
    "aegis-256",
    "2022-blake3-aes-128-gcm",
    "2022-blake3-aes-256-gcm",
    "2022-blake3-chacha20-poly1305",
    "2022-blake3-chacha8-poly1305",
    "2022-blake3-aes-128-ccm",
    "2022-blake3-aes-256-ccm",
    "aes-128-ctr",
    "aes-192-ctr",
    "aes-256-ctr",
    "aes-128-cfb",
    "aes-192-cfb",
    "aes-256-cfb",
    "rc4-md5",
    "chacha20-ietf",
    "chacha20",
];
const SSR_CIPHERS: [&str; 12] = [
    "none",
    "dummy",
    "aes-128-ctr",
    "aes-192-ctr",
    "aes-256-ctr",
    "aes-128-cfb",
    "aes-192-cfb",
    "aes-256-cfb",
    "rc4-md5",
    "chacha20",
    "chacha20-ietf",
    "xchacha20",
];
const OPENVPN_CIPHERS: [&str; 8] = [
    "AES-128-GCM",
    "AES-192-GCM",
    "AES-256-GCM",
    "AES-128-CBC",
    "AES-192-CBC",
    "AES-256-CBC",
    "AES-CBC",
    "CHACHA20-POLY1305",
];
/// The options without which each kind of proxy is refused.
fn required(kind: &str) -> &'static [&'static str] {
    match kind {
        "ss" => &["cipher", "password"],
        "vmess" => &["uuid", "cipher"],
        "vless" => &["uuid"],
        "trojan" | "anytls" => &["password"],
        "hysteria" => &["up", "down"],
        "ssr" => &["cipher", "password", "obfs", "protocol"],
        "snell" => &["psk"],
        "wireguard" => &["private-key"],
        "ssh" => &["username"],
        "mieru" => &["transport", "username", "password"],
        "sudoku" => &["key"],
        "masque" => &["private-key", "public-key"],
        "openvpn" => &["ca"],
        "zerotier" => &["network"],
        _ => &[],
    }
}

/// `Err` with the reason when mihomo would refuse a profile with this proxy.
pub fn check(proxy: &Row) -> Check {
    let kind = text(proxy, "type");
    need(!text(proxy, "name").is_empty(), "no name")?;
    for option in required(&kind) {
        need(!text(proxy, option).is_empty(), "a required option is missing")?;
    }
    let has_peers = php::filled(proxy.get("peers")).is_some();
    if !matches!(kind.as_str(), "tailscale" | "zerotier" | "easytier") && !(kind == "wireguard" && has_peers) {
        endpoint(proxy, kind == "mieru" || kind == "hysteria2" || kind == "hysteria")?;
    }
    shapes(proxy)?;
    connection(proxy)?;
    match kind.as_str() {
        "ss" => shadowsocks(proxy),
        "vmess" => need(
            ["auto", "none", "zero", "aes-128-gcm", "chacha20-poly1305"].contains(&text(proxy, "cipher").as_str()),
            "an unknown cipher",
        ),
        "vless" => vless(proxy),
        "hysteria" | "hysteria2" => hysteria(proxy, kind == "hysteria2"),
        "ssr" => shadowsocksr(proxy),
        "http" | "socks5" | "gost-relay" => plain_proxy(proxy, &kind),
        "snell" => snell(proxy),
        "wireguard" => wireguard(proxy),
        "shadowquic" => shadowquic(proxy),
        "ssh" => ssh(proxy),
        "mieru" => mieru(proxy),
        "sudoku" => sudoku(proxy),
        "masque" => masque(proxy),
        "openvpn" => openvpn(proxy),
        "zerotier" => zerotier(proxy),
        "easytier" => easytier(proxy),
        _ => Ok(()),
    }
}

fn text(row: &Row, option: &str) -> String {
    row.get(option).map(php::text).unwrap_or_default()
}

fn is_port(value: Option<&Value>) -> bool {
    value.is_some_and(|port| php::is_numeric(port) && (1..=65535).contains(&php::int(port)))
}

fn endpoint(proxy: &Row, may_have_a_range: bool) -> Check {
    need(!text(proxy, "server").trim().is_empty(), "no address")?;
    let has_range = ["ports", "port-range"]
        .iter()
        .any(|option| php::filled(proxy.get(*option)).is_some());
    need(
        is_port(proxy.get("port")) || (may_have_a_range && has_range && php::filled(proxy.get("port")).is_none()),
        "no valid port",
    )
}

/// What mihomo's decoder takes for an option. It makes numbers of texts and the other way round, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Switch,
    Number,
    List,
    Map,
}

/// The options of mihomo's 24 kinds of proxies that are no texts. One name means the same in all of them.
static KINDS: LazyLock<HashMap<&'static str, Kind>> = LazyLock::new(|| {
    const SWITCHES: &str = "accept-dns accept-routes dhcp disable disable-cookies disable-kcp-input \
        disable-mtu-discovery disable-p2p disable-quic-input disable-reuse disable-sni enable enable-encryption \
        enable-exit-node enable-kcp-proxy enable-pure-downlink enable-quic-proxy encrypted-hello ephemeral \
        exit-node-allow-lan-access fast-open forward global-padding health-check http-mask http-mask-tls latency-first \
        low-bandwidth mptcp mux no-grpc-header no-listener packet-addr private-mode quic random-trailers reduce-rtt \
        remote-dns-resolve reuse secure-mode skip-cert-verify support-x25519mlkem768 tfo tls udp udp-over-stream \
        udp-over-tcp v2ray-http-upgrade v2ray-http-upgrade-fast-open ws x-padding-obfs-mode xudp zero-rtt";
    const NUMBERS: &str = "alterid conns cwnd down-speed h-keep-alive-period handshake-timeout heartbeat-interval \
        idle-session-check-interval idle-session-timeout itime jc jmax jmin keep-alive-interval \
        max-datagram-frame-size max-early-data max-open-streams max-streams max-udp-relay-packet-size \
        min-idle-session min-streams mtu obfs-max-packet-size obfs-min-packet-size padding-max padding-min padding-rate persistent-keepalive \
        physical-mtu ping ping-interval ping-restart port primary-port recv-window recv-window-conn \
        refresh-server-ip-interval remote-trace-level request-timeout routing-mark s1 s2 s3 s4 secondary-port tran-window \
        udp-over-stream-version udp-over-tcp-version up-speed version workers";
    const LISTS: &str = "advertise-tags allowed-ips alpn custom-tables data-ciphers dns exit-nodes host-key \
        host-key-algorithms listeners mapped-listeners orbit peers proxy-networks quic-versions reserved";
    const MAPS: &str = "amnezia-wg-option download-settings ech-opts grpc-opts headers http-opts httpmask ip-stack \
        jls-opts obfs-opts peer-info plugin-opts reality-opts restls-opts reuse-settings shadow-tls-opts ws-opts \
        xhttp-opts";
    [
        (SWITCHES, Kind::Switch),
        (NUMBERS, Kind::Number),
        (LISTS, Kind::List),
        (MAPS, Kind::Map),
    ]
    .into_iter()
    .flat_map(|(names, kind)| names.split_whitespace().map(move |name| (name, kind)))
    .collect()
});

/// Whether mihomo's decoder takes the value of an option, and of everything inside it.
fn is_decoded(option: &str, value: &Value, inside: Option<&str>) -> bool {
    let option = option.replace('_', "-").to_ascii_lowercase();
    // The HTTP header of VMess and VLESS has lists where all others have one text.
    let kind = match inside {
        Some("http-opts") if option == "path" => Kind::List,
        _ => KINDS.get(option.as_str()).copied().unwrap_or(Kind::Text),
    };
    match (kind, value) {
        (_, Value::Null) => true,
        (Kind::Text, Value::String(_) | Value::Number(_)) => true,
        (Kind::Switch, Value::Bool(_)) => true,
        (Kind::Switch, Value::Number(number)) => !number.is_f64(),
        // None of them has a sense below zero; some kinds are refused for it.
        (Kind::Number, Value::Number(number)) => number.as_f64() >= Some(0.0) || option == "secondary-port",
        (Kind::Number, Value::String(text)) => text.parse::<u32>().is_ok(),
        (Kind::List, Value::Array(list)) => list.iter().all(|item| match item {
            Value::Object(map) => ["peers", "orbit"].contains(&option.as_str()) && are_decoded(map, Some(&option)),
            item => is_decoded("", item, None),
        }),
        (Kind::Map, Value::Object(map)) if ["headers", "peer-info"].contains(&option.as_str()) => {
            map.values().all(|value| match value {
                Value::Array(list) if inside == Some("http-opts") => list.iter().all(|item| is_decoded("", item, None)),
                value => inside != Some("http-opts") && !value.is_null() && is_decoded("", value, None),
            })
        }
        (Kind::Map, Value::Object(map)) => {
            let may_have_null = !["obfs-opts", "plugin-opts"].contains(&option.as_str());
            are_decoded(map, Some(&option)) && (may_have_null || !map.values().any(Value::is_null))
        }
        _ => false,
    }
}

fn are_decoded(map: &Row, inside: Option<&str>) -> bool {
    map.iter().all(|(option, value)| is_decoded(option, value, inside))
}

/// Options every kind has to have right.
fn shapes(proxy: &Row) -> Check {
    need(are_decoded(proxy, None), "an option of another type than mihomo's")?;
    let stack = proxy.get("ip-stack").unwrap_or(&Value::Null);
    let chosen = |key: &str| php::at(stack, &[key]).map(php::text).unwrap_or_default();
    need(
        ["", "auto", "gvisor", "mips"].contains(&chosen("mode").to_ascii_lowercase().as_str())
            && ["", "cubic", "reno", "bbr", "bbr3"].contains(&chosen("congestion-controller").as_str()),
        "an unknown network stack",
    )?;
    for option in ["state-dir", "planet"] {
        need(
            is_inside_the_clients_directory(&text(proxy, option)),
            "a path outside the client's directory",
        )?;
    }
    Ok(())
}

/// mihomo's `IsSafePath`, on every system.
fn is_inside_the_clients_directory(path: &str) -> bool {
    let has_drive = path.as_bytes().get(1) == Some(&b':') && path.starts_with(|c: char| c.is_ascii_alphabetic());
    !path.starts_with(['/', '\\']) && !has_drive && path.split(['/', '\\']).all(|part| part != "..")
}

/// TLS and transport options every kind shares.
fn connection(proxy: &Row) -> Check {
    for section in [Some(proxy), download_settings(proxy)].into_iter().flatten() {
        if let Some(Value::Object(reality)) = section.get("reality-opts") {
            let key = text(reality, "public-key");
            need(is_reality_key(&key), "an invalid REALITY public key")?;
            need(is_short_id(&text(reality, "short-id")), "an invalid REALITY short id")?;
        }
        if let Some(Value::Object(ech)) = section.get("ech-opts") {
            let config = text(ech, "config");
            need(
                config.is_empty() || BASE64_STANDARD.decode(go_base64(&config)).is_ok(),
                "an invalid ECH configuration",
            )?;
        }
    }
    Ok(())
}

fn download_settings(proxy: &Row) -> Option<&Row> {
    proxy.get("xhttp-opts")?.get("download-settings")?.as_object()
}

/// Go's decoder skips line breaks.
fn go_base64(text: &str) -> String {
    text.replace(['\r', '\n'], "")
}

pub fn is_reality_key(key: &str) -> bool {
    BASE64_URL_SAFE_NO_PAD
        .decode(go_base64(key))
        .is_ok_and(|key| key.len() == 32)
}

pub fn is_short_id(id: &str) -> bool {
    id.len() <= 16 && id.len().is_multiple_of(2) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn shadowsocks(proxy: &Row) -> Check {
    let cipher = text(proxy, "cipher");
    need(SHADOWSOCKS_CIPHERS.contains(&cipher.as_str()), "an unknown cipher")?;
    if cipher.starts_with("2022-") {
        let length = if cipher.contains("128") { 16 } else { 32 };
        need(
            text(proxy, "password")
                .split(':')
                .all(|key| BASE64_STANDARD.decode(key).is_ok_and(|key| key.len() == length)),
            "a cipher whose keys the panel does not make",
        )?;
    }
    if text(proxy, "plugin") == "obfs" {
        let mode = proxy.get("plugin-opts").and_then(|options| options.get("mode"));
        need(
            mode.is_some_and(|mode| mode == "http" || mode == "tls"),
            "an unknown obfuscation",
        )?;
    }
    Ok(())
}

fn vless(proxy: &Row) -> Check {
    let flow = text(proxy, "flow");
    need(
        flow.len() < 16 || flow.starts_with("xtls-rprx-vision"),
        "an unknown flow",
    )?;
    need(is_encryption(&text(proxy, "encryption")), "an invalid VLESS encryption")?;
    match proxy.get("xhttp-opts") {
        Some(Value::Object(options)) => xhttp(options),
        _ => Ok(()),
    }
}

/// `mlkem768x25519plus.<mode>.<rtt>[.<padding>…].<key>…`
pub fn is_encryption(encryption: &str) -> bool {
    if encryption.is_empty() || encryption == "none" {
        return true;
    }
    let parts: Vec<&str> = encryption.split('.').collect();
    let [method, mode, rtt, rest @ ..] = parts.as_slice() else {
        return false;
    };
    let (paddings, keys): (Vec<&str>, Vec<&str>) = rest.iter().partition(|part| part.len() < 20);
    *method == "mlkem768x25519plus"
        && ["native", "xorpub", "random"].contains(mode)
        && ["1rtt", "0rtt"].contains(rtt)
        && !keys.is_empty()
        && keys.iter().all(|key| {
            BASE64_URL_SAFE_NO_PAD
                .decode(key)
                .is_ok_and(|key| [32, 1184].contains(&key.len()))
        })
        && are_paddings(&paddings)
}

/// `<probability>-<from>-<to>`, lengths and gaps in turn.
fn are_paddings(paddings: &[&str]) -> bool {
    let mut longest = 0;
    for (i, padding) in paddings.iter().enumerate() {
        let numbers: Option<Vec<i64>> = padding.split('-').take(3).map(|part| part.parse().ok()).collect();
        let Some(&[probability, from, to]) = numbers.as_deref() else {
            return false;
        };
        if i == 0 && (probability < 100 || from < 35 || to < 35) {
            return false;
        }
        if i % 2 == 0 {
            longest += from.max(to);
        }
    }
    longest <= 18 + 65535
}

fn xhttp(options: &Row) -> Check {
    let mode = text(options, "mode");
    need(
        ["", "auto", "packet-up", "stream-up", "stream-one"].contains(&mode.as_str()),
        "an unknown XHTTP mode",
    )?;
    let download = options.get("download-settings").and_then(Value::as_object);
    need(
        mode != "stream-one" || download.is_none(),
        "XHTTP in one stream with a download of its own",
    )?;
    for option in ["sc-max-each-post-bytes", "sc-min-posts-interval-ms"] {
        let value = text(options, option);
        need(
            value.trim().is_empty() || range(&value).is_some_and(|(_, to)| to != 0),
            "an invalid XHTTP range",
        )?;
    }
    for section in [Some(options), download].into_iter().flatten() {
        if let Some(Value::Object(reuse)) = section.get("reuse-settings") {
            let fine = reuse
                .iter()
                .filter(|(option, _)| *option != "h-keep-alive-period")
                .all(|(_, value)| php::text(value).trim().is_empty() || range(&php::text(value)).is_some());
            need(fine, "an invalid XHTTP range")?;
        }
    }
    let table = text(options, "session-table");
    if table.is_empty() || table == "uuid" {
        return Ok(());
    }
    let letters = match table.as_str() {
        "ALPHABET" | "alphabet" => 26,
        "Alphabet" => 52,
        "BASE36" | "base36" => 36,
        "Base62" => 62,
        "HEX" | "hex" => 16,
        "number" => 10,
        own => own.len(),
    };
    let length = text(options, "session-length");
    let (from, to) = range(if length.trim().is_empty() { "16-32" } else { &length }).unwrap_or((0, 0));
    let room: f64 = (from..=to.min(from + 64))
        .map(|length| (letters as f64).powi(length as i32))
        .sum();
    need(
        from > 0 && table.is_ascii() && room >= f64::from(1_u32 << 31),
        "too few XHTTP session ids",
    )
}

/// `7` or `1-5`
fn range(text: &str) -> Option<(i64, i64)> {
    match text.trim().split_once('-') {
        None => text.trim().parse().ok().map(|number| (number, number)),
        Some((from, to)) => {
            let (from, to) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
            (0 <= from && from <= to).then_some((from, to))
        }
    }
}

fn hysteria(proxy: &Row, second: bool) -> Check {
    let ports = text(proxy, "ports");
    let parts: Vec<&str> = ports.trim().split([',', '/']).collect();
    let fine = parts.len() <= 28
        && parts.iter().filter(|part| !part.is_empty()).all(|part| {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            [from, to].iter().all(|port| port.trim().parse::<u16>().is_ok())
        });
    need(fine, "an invalid range of ports")?;
    if second {
        let obfs = text(proxy, "obfs");
        return need(
            obfs.is_empty()
                || (["salamander", "gecko"].contains(&obfs.as_str()) && !text(proxy, "obfs-password").is_empty()),
            "an unknown obfuscation, or one without a password",
        );
    }
    need(
        ["up", "down"]
            .iter()
            .all(|option| text(proxy, option).parse::<u32>().is_ok_and(|speed| speed > 0)),
        "no speed",
    )
}

fn is_one_of(proxy: &Row, option: &str, choices: &[&str]) -> bool {
    let chosen = text(proxy, option);
    chosen.is_empty() || choices.contains(&chosen.as_str())
}

fn shadowsocksr(proxy: &Row) -> Check {
    const OBFS: [&str; 6] = [
        "plain",
        "http_simple",
        "http_post",
        "random_head",
        "tls1.2_ticket_auth",
        "tls1.2_ticket_fastauth",
    ];
    const PROTOCOLS: [&str; 6] = [
        "origin",
        "auth_sha1_v4",
        "auth_aes128_md5",
        "auth_aes128_sha1",
        "auth_chain_a",
        "auth_chain_b",
    ];
    need(
        SSR_CIPHERS.contains(&text(proxy, "cipher").to_ascii_lowercase().as_str()),
        "an unknown cipher",
    )?;
    need(
        is_one_of(proxy, "obfs", &OBFS) && is_one_of(proxy, "protocol", &PROTOCOLS),
        "an unknown obfuscation or protocol",
    )
}

/// The SHA-256 of a certificate, which is not to be confused with the name of a browser.
fn fingerprint(options: &Row) -> Check {
    let fingerprint = text(options, "fingerprint").replace(':', "");
    need(
        fingerprint.is_empty() || is_hex(fingerprint.trim(), 64),
        "an invalid fingerprint of the certificate",
    )
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// HTTP, SOCKS5 and GOST relays.
fn plain_proxy(proxy: &Row, kind: &str) -> Check {
    fingerprint(proxy)?;
    need(
        is_client_certificate(&text(proxy, "certificate"), &text(proxy, "private-key")),
        "an invalid certificate of the client",
    )?;
    if kind == "socks5" {
        need(
            ["username", "password"].iter().all(|f| text(proxy, f).len() <= 255),
            "a name or password SOCKS5 cannot carry",
        )?;
    }
    if let Some(Value::Object(headers)) = proxy.get("headers") {
        let fine = |text: &str| !text.contains(['\r', '\n']);
        need(
            headers
                .iter()
                .all(|(name, value)| fine(name) && value.as_str().is_some_and(fine)),
            "an invalid header",
        )?;
    }
    Ok(())
}

/// Unless both are PEM texts that belong together, mihomo reads them as files, which the customers do not have.
fn is_client_certificate(certificate: &str, key: &str) -> bool {
    if certificate.is_empty() && key.is_empty() {
        return true;
    }
    let (Ok(certificate), Ok(key)) = (
        CertificateDer::from_pem_slice(certificate.as_bytes()),
        PrivateKeyDer::from_pem_slice(key.as_bytes()),
    ) else {
        return false;
    };
    rustls::crypto::aws_lc_rs::sign::any_supported_type(&key).is_ok_and(|key| {
        !matches!(
            rustls::sign::CertifiedKey::new(vec![certificate], key).keys_match(),
            Err(rustls::Error::InconsistentKeys(rustls::InconsistentKeys::KeyMismatch)
                | rustls::Error::InvalidCertificate(_))
        )
    })
}

fn snell(proxy: &Row) -> Check {
    let version = proxy.get("version").filter(|v| !v.is_null()).map_or(1, php::int);
    need((0..=6).contains(&version), "an unknown version of Snell")?;
    need(
        ![0, 1, 2].contains(&version) || php::filled(proxy.get("udp")).is_none(),
        "UDP over a version of Snell without it",
    )?;
    let none = Row::new();
    let options = proxy.get("obfs-opts").and_then(Value::as_object).unwrap_or(&none);
    let has = |names: &[&str]| names.iter().all(|name| !text(options, name).is_empty());
    need(
        match text(options, "mode").as_str() {
            "" => true,
            "tls" | "http" => version != 6,
            "shadow-tls" => has(&["host"]),
            "jls" => has(&["host", "username", "password"]),
            "restls" => {
                has(&["host", "password"])
                    && ["tls12", "tls13"].contains(&text(options, "version-hint").as_str())
                    && text(options, "restls-script").split(',').all(is_restls_line)
            }
            _ => false,
        },
        "an unknown obfuscation, or one that lacks an option",
    )?;
    fingerprint(options)?;
    need(
        version != 6 || (12..=255).contains(&text(proxy, "psk").len()),
        "a key Snell 6 does not take",
    )
}

/// `300?100<1`: a length, a number added to it at random, and the answers waited for.
fn is_restls_line(line: &str) -> bool {
    let line = line.replace(' ', "");
    let (length, answers) = line.split_once('<').unwrap_or((line.as_str(), "0"));
    let (least, random) = length.split_once(['?', '~']).unwrap_or((length, "0"));
    let number = |text: &str| text.parse::<u32>().ok().filter(|_| !text.starts_with('+'));
    line.is_empty()
        || matches!(
            (number(least), number(random), number(answers)),
            (Some(least), Some(random), Some(0..255)) if least < 1 << 15 && random < 1 << 15 && least + random <= 1 << 15
        )
}

fn is_wireguard_key(key: &str) -> bool {
    BASE64_STANDARD.decode(go_base64(key)).is_ok_and(|key| key.len() == 32)
}

/// An address, with the length of its network when `network` says it may have one.
fn is_address(text: &str, network: bool) -> Option<bool> {
    let (address, length) = match text.split_once('/') {
        Some((address, length)) if network => (address, Some(length)),
        Some(_) => return None,
        None => (text, None),
    };
    let address: IpAddr = address.parse().ok()?;
    let most = if address.is_ipv4() { 32 } else { 128 };
    length
        .is_none_or(|length| {
            length.bytes().all(|b| b.is_ascii_digit()) && length.parse::<u8>().is_ok_and(|length| length <= most)
        })
        .then_some(address.is_ipv4())
}

/// The addresses of a WireGuard or MASQUE client: one at least.
fn own_addresses(proxy: &Row) -> Check {
    let (four, six) = (text(proxy, "ip"), text(proxy, "ipv6"));
    need(!four.is_empty() || !six.is_empty(), "no address of the client")?;
    need(
        (four.is_empty() || is_address(&four, true) == Some(true))
            && (six.is_empty() || is_address(&six, true) == Some(false)),
        "an invalid address of the client",
    )
}

fn wireguard(proxy: &Row) -> Check {
    need(is_wireguard_key(&text(proxy, "private-key")), "an invalid private key")?;
    own_addresses(proxy)?;
    name_servers(proxy)?;
    let peers = match proxy.get("peers") {
        Some(Value::Array(peers)) if !peers.is_empty() => peers.iter().map(Value::as_object).collect(),
        Some(peers) if php::truthy(peers) => return Err("peers that are no list"),
        _ => vec![Some(proxy)],
    };
    let in_long_form = php::filled(proxy.get("peers")).is_some();
    for peer in peers {
        let peer = peer.ok_or("a peer that is no map")?;
        endpoint(peer, false)?;
        need(is_wireguard_key(&text(peer, "public-key")), "an invalid public key")?;
        let shared = text(peer, "pre-shared-key");
        need(shared.is_empty() || is_wireguard_key(&shared), "an invalid shared key")?;
        let reserved = match peer.get("reserved") {
            None | Some(Value::Null) => true,
            Some(Value::Array(bytes)) => {
                bytes.is_empty()
                    || (bytes.len() == 3
                        && bytes
                            .iter()
                            .all(|b| php::is_numeric(b) && (0..=255).contains(&php::int(b))))
            }
            Some(_) => false,
        };
        need(reserved, "reserved bytes that are not three")?;
        let networks = match peer.get("allowed-ips") {
            None | Some(Value::Null) => !in_long_form,
            Some(Value::Array(networks)) => {
                (!networks.is_empty() || !in_long_form)
                    && networks.iter().all(|network| {
                        network
                            .as_str()
                            .is_some_and(|network| network.contains('/') && is_address(network, true).is_some())
                    })
            }
            Some(_) => false,
        };
        need(networks, "invalid networks of a peer")?;
    }
    Ok(())
}

/// The DNS servers mihomo looks at when it loads the proxy.
fn name_servers(proxy: &Row) -> Check {
    const SCHEMES: [&str; 14] = [
        "udp",
        "tcp",
        "tls",
        "http",
        "https",
        "quic",
        "system",
        "ts",
        "tailscale",
        "et",
        "easytier",
        "dhcp",
        "rcode",
        "h3",
    ];
    let servers = proxy.get("dns").and_then(Value::as_array);
    let fine = servers.into_iter().flatten().filter_map(Value::as_str).all(|server| {
        !server.is_empty()
            && !server.contains(|c: char| c.is_whitespace() || c.is_control())
            && server
                .split_once("://")
                .is_none_or(|(scheme, _)| SCHEMES.contains(&scheme))
    });
    need(fine, "an invalid DNS server")
}

fn shadowquic(proxy: &Row) -> Check {
    const VERSIONS: [&str; 8] = ["v1", "1", "rfc9000", "rfc-9000", "v2", "2", "rfc9369", "rfc-9369"];
    let versions = proxy.get("quic-versions").and_then(Value::as_array);
    need(
        versions.into_iter().flatten().all(|version| {
            let version = php::text(version).trim().to_ascii_lowercase().replace('_', "-");
            VERSIONS.contains(&version.as_str())
        }),
        "an unknown version of QUIC",
    )
}

fn ssh(proxy: &Row) -> Check {
    let key = text(proxy, "private-key");
    need(
        key.is_empty() || is_ssh_private_key(&key, &text(proxy, "private-key-passphrase")),
        "an invalid private key",
    )?;
    let hosts = proxy.get("host-key").and_then(Value::as_array);
    need(
        hosts.into_iter().flatten().all(|entry| {
            entry
                .as_str()
                .is_some_and(|entry| ssh_keys::host_key_type(entry).is_some())
        }),
        "an invalid key of the host",
    )
}

/// A PEM block with a key inside that matches its name. Without one mihomo reads the text as the path of a file.
fn is_ssh_private_key(key: &str, passphrase: &str) -> bool {
    let Some((_, rest)) = key.split_once("-----BEGIN ") else {
        return false;
    };
    let Some((kind, rest)) = rest.split_once("-----") else {
        return false;
    };
    let Some((body, _)) = rest.split_once(&format!("-----END {kind}-----")) else {
        return false;
    };
    let is_encrypted = body.contains("ENCRYPTED");
    let body: String = match body.rsplit_once("\n\n").filter(|_| body.contains(':')) {
        Some((_, body)) => body,
        None => body,
    }
    .split_whitespace()
    .collect();
    let Ok(der) = BASE64_STANDARD.decode(body) else {
        return false;
    };
    let is_sequence = der.len() > 16 && der[0] == 0x30;
    match kind {
        "OPENSSH PRIVATE KEY" => der
            .strip_prefix(b"openssh-key-v1\0\0\0\0\x04none")
            .is_some_and(|_| passphrase.is_empty()),
        "RSA PRIVATE KEY" | "EC PRIVATE KEY" if is_encrypted => !passphrase.is_empty(),
        "RSA PRIVATE KEY" | "EC PRIVATE KEY" | "PRIVATE KEY" => is_sequence && !is_encrypted && passphrase.is_empty(),
        _ => false,
    }
}

fn mieru(proxy: &Row) -> Check {
    let has_port = php::filled(proxy.get("port")).is_some();
    let ports = text(proxy, "port-range");
    need(has_port != !ports.is_empty(), "a port and a range of them, or neither")?;
    let ends = ports
        .split_once('-')
        .map(|(from, to)| (from.parse::<u16>(), to.parse::<u16>()));
    need(
        ports.is_empty() || matches!(ends, Some((Ok(from), Ok(to))) if 0 < from && from <= to),
        "an invalid range of ports",
    )?;
    need(
        ["TCP", "UDP"].contains(&text(proxy, "transport").as_str()),
        "an unknown transport",
    )?;
    need(
        ["username", "password"].iter().all(|f| text(proxy, f).len() <= 64),
        "a name or password Mieru does not take",
    )?;
    const LEVELS: [&str; 5] = [
        "MULTIPLEXING_DEFAULT",
        "MULTIPLEXING_OFF",
        "MULTIPLEXING_LOW",
        "MULTIPLEXING_MIDDLE",
        "MULTIPLEXING_HIGH",
    ];
    const HANDSHAKES: [&str; 3] = ["HANDSHAKE_DEFAULT", "HANDSHAKE_STANDARD", "HANDSHAKE_NO_WAIT"];
    need(
        is_one_of(proxy, "multiplexing", &LEVELS) && is_one_of(proxy, "handshake-mode", &HANDSHAKES),
        "an unknown multiplexing or handshake",
    )?;
    let pattern = text(proxy, "traffic-pattern");
    need(
        pattern.is_empty() || super::mieru::is_traffic_pattern(&pattern),
        "an invalid traffic pattern",
    )
}

fn sudoku(proxy: &Row) -> Check {
    const TABLES: [&str; 4] = [
        "prefer_ascii",
        "prefer_entropy",
        "up_ascii_down_entropy",
        "up_entropy_down_ascii",
    ];
    const MASKS: [&str; 5] = ["legacy", "stream", "poll", "auto", "ws"];
    const SWITCHES: [&str; 3] = ["off", "on", "auto"];
    need(
        is_one_of(proxy, "aead-method", &["aes-128-gcm", "chacha20-poly1305", "none"])
            && is_one_of(proxy, "table-type", &TABLES)
            && is_one_of(proxy, "http-mask-mode", &MASKS)
            && is_one_of(proxy, "multiplex", &SWITCHES)
            && is_one_of(proxy, "http-mask-multiplex", &SWITCHES),
        "an unknown option of Sudoku",
    )?;
    let none = Row::new();
    let mask = proxy.get("httpmask").and_then(Value::as_object).unwrap_or(&none);
    need(
        is_one_of(mask, "mode", &MASKS) && is_one_of(mask, "multiplex", &SWITCHES),
        "an unknown option of Sudoku",
    )?;
    // Versions before 1.19.33 draw the padding between two percentages.
    let percent = |option| proxy.get(option).filter(|share| !share.is_null()).map(php::int);
    let (from, to) = (percent("padding-min"), percent("padding-max"));
    need(
        [from, to].into_iter().flatten().all(|share| (0..=100).contains(&share))
            && from.zip(to).is_none_or(|(from, to)| from <= to),
        "a padding outside of 0 to 100",
    )?;
    let root = php::text_of(mask, &["path-root"]);
    let root = if root.is_empty() {
        text(proxy, "path-root")
    } else {
        root
    };
    need(
        root.trim_matches('/')
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "an HTTP mask whose path is not one part",
    )?;
    let own = text(proxy, "custom-table");
    let tables = proxy.get("custom-tables").and_then(Value::as_array);
    need(
        tables
            .into_iter()
            .flatten()
            .map(php::text)
            .chain([own])
            .all(|table| table.trim().is_empty() || is_sudoku_table(&table)),
        "an invalid table of Sudoku",
    )
}

/// Two x, two p and four v in any order.
fn is_sudoku_table(table: &str) -> bool {
    let mut letters = table.trim().to_ascii_lowercase().into_bytes();
    letters.retain(|letter| *letter != b' ');
    letters.sort_unstable();
    letters == b"ppvvvvxx"
}

fn masque(proxy: &Row) -> Check {
    need(
        is_one_of(proxy, "network", &["h2", "h3", "h3-l4proxy"]),
        "an unknown network",
    )?;
    own_addresses(proxy)?;
    name_servers(proxy)?;
    let private = BASE64_STANDARD
        .decode(go_base64(&text(proxy, "private-key")))
        .unwrap_or_default();
    need(
        rustls::crypto::aws_lc_rs::sign::any_ecdsa_type(&PrivateKeyDer::Sec1(private.into())).is_ok(),
        "an invalid private key",
    )?;
    // A SubjectPublicKeyInfo ends with the point.
    let public = BASE64_STANDARD
        .decode(go_base64(&text(proxy, "public-key")))
        .unwrap_or_default();
    need(
        public.first() == Some(&0x30)
            && [65, 97, 133]
                .iter()
                .any(|size| public.len() > *size && ssh_keys::is_point(&public[public.len() - size..])),
        "an invalid public key",
    )
}

fn openvpn(proxy: &Row) -> Check {
    need(
        is_one_of(
            proxy,
            "proto",
            &["udp", "udp4", "tcp", "tcp-client", "tcp4", "tcp4-client"],
        ) && is_one_of(proxy, "dev", &["tun"])
            && is_one_of(proxy, "key-direction", &["0", "1"]),
        "an unknown option of OpenVPN",
    )?;
    let keys = ["tls-auth", "tls-crypt", "tls-crypt-v2"]
        .iter()
        .filter(|option| php::filled(proxy.get(**option)).is_some());
    need(keys.count() <= 1, "more than one TLS key")?;
    for option in ["cipher", "data-ciphers-fallback"] {
        let cipher = text(proxy, option).to_ascii_uppercase();
        need(
            cipher.is_empty() || OPENVPN_CIPHERS.contains(&cipher.as_str()),
            "an unknown cipher",
        )?;
    }
    let digest = text(proxy, "auth").to_ascii_uppercase();
    need(
        ["", "MD5", "SHA1", "SHA-1", "SHA256", "SHA384", "SHA512"].contains(&digest.as_str()),
        "an unknown digest",
    )?;
    need(
        CertificateDer::from_pem_slice(text(proxy, "ca").as_bytes()).is_ok(),
        "an invalid certificate of the authority",
    )?;
    let (certificate, key) = (text(proxy, "cert"), text(proxy, "key"));
    need(
        is_client_certificate(&certificate, &key),
        "an invalid certificate of the client",
    )?;
    need(
        !certificate.is_empty() || !text(proxy, "username").trim().is_empty(),
        "neither a certificate nor a name",
    )?;
    let is_key = |option: &str| {
        let key = text(proxy, option);
        key.trim().is_empty() || is_static_key(&key)
    };
    let wrapped = text(proxy, "tls-crypt-v2");
    let wrapped: String = wrapped
        .lines()
        .filter(|line| !line.contains("-----"))
        .map(str::trim)
        .collect();
    need(
        is_key("tls-auth")
            && is_key("tls-crypt")
            && (wrapped.is_empty() || BASE64_STANDARD.decode(wrapped).is_ok_and(|key| key.len() > 256)),
        "an invalid TLS key",
    )?;
    name_servers(proxy)
}

/// OpenVPN's static key: 256 bytes as hexadecimal lines.
fn is_static_key(key: &str) -> bool {
    let is_digits = |line: &&str| !line.starts_with('#') && !line.contains(" OpenVPN Static key");
    let digits: String = key.lines().map(str::trim).filter(is_digits).collect();
    is_hex(&digits, 512)
}

fn zerotier(proxy: &Row) -> Check {
    need(is_hex(&text(proxy, "network"), 16), "an invalid network")?;
    need(text(proxy, "planet").is_empty(), "a file customers do not have")?;
    let mut worlds: Vec<String> = Vec::new();
    for orbit in proxy.get("orbit").and_then(Value::as_array).into_iter().flatten() {
        let of = |key: &str| orbit.get(key).map(php::text).unwrap_or_default();
        let (world, seed) = (of("world"), of("seed"));
        need(
            is_hex(&world, 16) && is_hex(&seed, 10) && !world.trim_matches('0').is_empty() && !worlds.contains(&world),
            "an invalid orbit",
        )?;
        worlds.push(world);
    }
    let is_within = |option: &str, from: i64, to: i64| {
        let value = proxy.get(option).map_or(0, php::int);
        value == 0 || (from..=to).contains(&value)
    };
    need(
        is_within("mtu", 1280, 10_000)
            && is_within("physical-mtu", 510, 10_324)
            && is_within("primary-port", 0, 65_535)
            && is_within("secondary-port", -1, 65_535)
            && is_within("remote-trace-level", 0, 30)
            && is_one_of(proxy, "tcp-fallback-mode", &["auto", "force", "disable"]),
        "an option outside its range",
    )?;
    let target = text(proxy, "remote-trace-target");
    need(
        target.is_empty() || is_hex(&target, 10),
        "an invalid target of the trace",
    )?;
    name_servers(proxy)
}

fn easytier(proxy: &Row) -> Check {
    let is_uri = |uri: &Value| {
        uri.as_str()
            .and_then(|uri| uri.split_once("://"))
            .is_some_and(|(scheme, rest)| {
                scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
                    && !rest.is_empty()
                    && !rest.contains(char::is_whitespace)
            })
    };
    let list = |option: &str| proxy.get(option).and_then(Value::as_array).cloned().unwrap_or_default();
    for option in ["peers", "listeners", "mapped-listeners"] {
        need(list(option).iter().all(is_uri), "an invalid address of a peer")?;
    }
    let listens = match proxy.get("no-listener").filter(|v| !v.is_null()) {
        Some(no) if php::truthy(no) => {
            need(list("listeners").is_empty(), "listeners and none at the same time")?;
            false
        }
        no => no.is_some() || !list("listeners").is_empty(),
    };
    need(
        !text(proxy, "network-name").trim().is_empty() && (listens || !list("peers").is_empty()),
        "no network, or no peer in it",
    )?;
    let address = text(proxy, "ipv4");
    need(
        address.is_empty() || is_address(&address, true) == Some(true),
        "an invalid address of the client",
    )
}

/// Whether the text is an address of either family, for callers that treat names differently.
pub fn is_ip(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.parse::<Ipv4Addr>().is_ok() || host.parse::<Ipv6Addr>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Changed {
        node: String,
        option: String,
        value: Value,
        reason: Option<String>,
    }

    /// Every kind as the panel writes it, and then with one option changed. mihomo 1.19.36 itself was given the same list:
    /// it opens whatever stays, and refuses what is left out but for nodes that could never connect.
    #[test]
    fn what_mihomo_refuses_is_left_out() {
        let profile = include_str!("../../../tests/fixtures/profiles/php/mihomo.txt");
        let profile: Value = serde_yaml_ng::from_str(profile).unwrap();
        let proxies = profile["proxies"].as_array().unwrap();
        for proxy in proxies {
            assert_eq!(check(proxy.as_object().unwrap()), Ok(()), "{}", proxy["name"]);
        }
        let list = include_str!("../../../tests/fixtures/profiles/mihomo_options.json");
        let list: Vec<Changed> = serde_json::from_str(list).unwrap();
        assert!(list.len() > 70);
        for Changed {
            node,
            option,
            value,
            reason,
        } in list
        {
            let mut proxy = proxies.iter().find(|proxy| proxy["name"] == node).unwrap().clone();
            let mut at = &mut proxy;
            for part in option.split('.') {
                at = &mut at[part];
            }
            *at = value;
            let verdict = check(proxy.as_object().unwrap());
            assert_eq!(verdict.err(), reason.as_deref(), "{node}: {option}");
        }
    }
}
