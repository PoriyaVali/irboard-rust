//! V2bX as the entry to one service outside (PHP Irboard: Mihomo/Gateway.php). Customers connect to V2bX with SOCKS5
//! over TLS and their UUID, and it goes on to the service with the account of the service. They never see that one.

use super::managed::Problem;
use crate::services::profiles::{
    outbound::{self, Customer, Source},
    php::{self, Row},
    registry,
};
use serde_json::{Value, json};

/// What only the administrator of the server may choose: its interfaces, its files and its other ways out.
const LOCAL: [&str; 9] = [
    "dialer_proxy",
    "interface_name",
    "routing_mark",
    "state_dir",
    "planet",
    "listeners",
    "mapped_listeners",
    "proxy_networks",
    "enable_exit_node",
];

fn host(settings: &Row) -> &str {
    settings
        .get("gateway_host")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
}

/// Whether V2bX can be the entry to this service.
pub fn check(node: Source<'_>) -> Result<(), Problem> {
    let Source { kind, settings, .. } = node;
    let options = registry::get(kind)
        .map(|protocol| protocol.options(settings))
        .unwrap_or_default();
    let filled = |name: &str| php::filled(options.get(name)).filter(|value| *value != "");
    let problem = |field: &'static str, text: &str| Err((field, text.to_owned()));
    let entry = host(settings);
    if !is_public_name(entry) {
        return problem("gateway_host", "دامنهٔ عمومی سرور V2bX را بدون مسیر و پورت وارد کنید.");
    }
    if !(1..=65535).contains(&node.server_port) {
        return problem("server_port", "پورت ورودی درگاه را تعیین کنید.");
    }
    if entry.eq_ignore_ascii_case(node.host.trim_end_matches('.')) && node.port == node.server_port {
        return problem("gateway_host", "آدرس و پورت مقصد نمی‌تواند همان ورودی درگاه باشد.");
    }
    if let Some(field) = LOCAL.iter().find(|field| filled(&field.replace('_', "-")).is_some()) {
        return problem(field, "این گزینه برای خروجی درگاه V2bX مجاز نیست.");
    }
    if matches!(kind, "tailscale" | "zerotier" | "easytier") && !node.host.is_empty() {
        return problem("host", "شبکهٔ مجازی به آدرس و پورت سرویس جداگانه نیاز ندارد.");
    }
    if kind == "ssh" && filled("host-key").is_none() {
        return problem("host_key", "برای درگاه، کلید عمومی تأییدشدهٔ میزبان SSH را وارد کنید.");
    }
    if kind == "easytier" && filled("peers").is_none() {
        return problem("peers", "درگاه EasyTier حداقل یک همتای خروجی می‌خواهد.");
    }
    if kind == "tailscale"
        && let Some(url) = filled("control-url")
        && !is_secure_url(&php::text(url))
    {
        return problem("control_url", "نشانی کنترلر Headscale باید با https:// شروع شود.");
    }
    let of_customers = |text: &str| text.contains("{{uuid}}") || text.contains("{{user_id}}");
    let column = registry::get(kind)
        .into_iter()
        .flat_map(|protocol| &protocol.fields)
        .find(|field| {
            options
                .get(&field.option)
                .is_some_and(|value| of_customers(&value.to_string()))
        })
        .map(|field| field.column.as_str());
    if let Some(field) = column.or(of_customers(node.host).then_some("host")) {
        return Err((
            field,
            "درگاه از یک حساب ثابت سرویس بیرونی استفاده می‌کند. قالب کاربر را از این فیلد حذف کنید.".into(),
        ));
    }
    // Mihomo refuses the service without these.
    let has = |names: &[&str]| names.iter().all(|name| filled(name).is_some());
    let missing = match kind {
        "wireguard" if !has(&["private-key"]) => Some("private_key"),
        "wireguard" if !has(&["ip"]) && !has(&["ipv6"]) => Some("ip"),
        "wireguard" if !has(&["peers"]) && !has(&["public-key"]) => Some("public_key"),
        "wireguard" if !has(&["peers"]) && (node.host.is_empty() || node.port == 0) => Some("host"),
        "ssh" if !has(&["username"]) => Some("username"),
        "ssh" if !has(&["password"]) && !has(&["private-key"]) => Some("password"),
        "openvpn" if !has(&["ca"]) => Some("ca"),
        "openvpn" if !has(&["username", "password"]) && !has(&["cert", "key"]) => Some("username"),
        "zerotier"
            if !filled("network").map(php::text).is_some_and(|network| {
                network.len() == 16 && network.bytes().all(|digit| digit.is_ascii_hexdigit())
            }) =>
        {
            Some("network")
        }
        "easytier" if !has(&["network-name"]) => Some("network_name"),
        _ => None,
    };
    match missing {
        Some(field) => Err((field, format!("مقدار معتبر {field} برای خروجی درگاه الزامی است."))),
        None => Ok(()),
    }
}

/// What V2bX gets: its listener, and under `gateway` the way on as mihomo's own options.
pub fn config(id: u64, node: Source<'_>) -> Result<Value, Problem> {
    check(node)?;
    let entry = host(node.settings);
    let mut service = node.settings.clone();
    service.remove("gateway_host");
    // Without the entry it is a service like any other, as mihomo clients would get it.
    let source = Source {
        settings: &service,
        ..node
    };
    let mut options = outbound::render(source, Customer { id: 0, uuid: "" }).unwrap_or_default();
    options.retain(|name, value| {
        name != "name" && *value != "" && !LOCAL.iter().any(|field| field.replace('_', "-") == *name)
    });
    if node.kind == "easytier" {
        options.insert("no-listener".to_owned(), true.into());
    }
    if node.kind == "tailscale" && php::filled(options.get("hostname")).is_none() {
        options.insert("hostname".to_owned(), format!("irboard-{id}").into());
    }
    Ok(json!({
        "host": entry, "server_name": entry, "tls": true, "username": "{{uuid}}", "password": "{{uuid}}",
        "gateway": options,
    }))
}

/// A domain others can look up.
fn is_public_name(name: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    name.len() <= 253
        && name.split('.').all(is_label)
        && name
            .rsplit_once('.')
            .is_some_and(|(_, last)| last.len() >= 2 && last.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// `https://` with a host, and no account in front of it.
fn is_secure_url(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !url.contains([' ', '@'])
    })
}
