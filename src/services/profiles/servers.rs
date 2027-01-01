//! A customer's nodes as the profile builders get them: one row per node, with the columns PHP Irboard's tables have
//! for its kind (ServerService::getAvailableServers and PublishedNodes.php).

use super::{
    left_out,
    outbound::{self, Customer, Source},
    php::{self, Row, Set},
};
use crate::{
    models::Subscription,
    services::{
        node_crypto,
        protocols::{self, FullNode, normalize_protocol},
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The nodes a customer's groups reach, in the administrator's order, every one once.
pub async fn of_customer(customer: Customer<'_>, sub: &Subscription) -> laravel::Result<Vec<Row>> {
    let (base, paid) = protocols::user_reachable_groups(customer.id, sub).await?;
    let groups: BTreeSet<u64> = base.union(&paid).copied().collect();
    let nodes = protocols::load_full_nodes().await?;
    Ok(rows(&nodes, customer, |node| {
        let own = node.group_ids();
        if own.is_empty() {
            node.node.plan_id == sub.plan_id
        } else {
            own.iter().any(|group| groups.contains(group))
        }
    }))
}

fn rows(nodes: &[FullNode], customer: Customer<'_>, is_reached: impl Fn(&FullNode) -> bool) -> Vec<Row> {
    let by_id: BTreeMap<u64, &FullNode> = nodes.iter().map(|node| (node.node.id, node)).collect();
    let mut seen = HashSet::new();
    nodes
        .iter()
        .filter(|node| node.extra.as_ref().map_or(node.node.enabled, |extra| extra.show) && is_reached(node))
        .filter_map(|node| {
            let kind = normalize_protocol(&node.node.protocol);
            let row = if super::registry::get(&kind).is_some() {
                of_mihomo(node, &kind, &by_id, customer)?
            } else {
                own(node, &kind, parent(node, &kind, &by_id))
            };
            seen.insert(identity(&row)).then(|| with_port(row))
        })
        .collect()
}

/// The same machine is often registered twice, to be in two groups. Its first entry is the one the administrator sorted
/// higher; clients react badly to a second one.
fn identity(row: &Row) -> String {
    let of = |column: &str| php::text_of(row, &[column]);
    match row.get("mihomo") {
        Some(Value::Object(proxy)) => {
            let mut proxy = proxy.clone();
            proxy.remove("name");
            format!("{}|{}", of("type"), Value::Object(proxy))
        }
        _ => format!("{}|{}|{}", of("type"), of("host"), of("port")).to_lowercase(),
    }
}

fn parent<'a>(node: &FullNode, kind: &str, by_id: &BTreeMap<u64, &'a FullNode>) -> Option<&'a FullNode> {
    let id = node.extra.as_ref()?.parent_id.filter(|id| *id > 0)?;
    by_id
        .get(&(id as u64))
        .copied()
        .filter(|parent| normalize_protocol(&parent.node.protocol) == kind)
}

/// The columns every kind has.
fn common(node: &FullNode, kind: &str) -> Row {
    let extra = node.extra.as_ref();
    Row::from_iter([
        ("id".to_owned(), node.node.id.into()),
        ("type".to_owned(), kind.into()),
        ("name".to_owned(), node.node.name.as_str().into()),
        ("host".to_owned(), node.node.host.trim().into()),
        ("port".to_owned(), node.port_display()),
        ("server_port".to_owned(), node.effective_server_port().into()),
        ("parent_id".to_owned(), extra.and_then(|extra| extra.parent_id).into()),
        ("tags".to_owned(), node.tags().into()),
        ("sort".to_owned(), extra.map_or(0, |extra| extra.sort).into()),
        ("created_at".to_owned(), node.node.created_at.as_second().into()),
        ("updated_at".to_owned(), node.node.updated_at.as_second().into()),
    ])
}

/// A node of one of mihomo's kinds, already as its customer's proxy: nothing else of it may reach them. A relay has the
/// options of the node it leads to.
fn of_mihomo(node: &FullNode, kind: &str, by_id: &BTreeMap<u64, &FullNode>, customer: Customer<'_>) -> Option<Row> {
    let settings = |node: &FullNode| match node.protocol_settings() {
        Value::Object(settings) => settings,
        _ => Row::new(),
    };
    let own = settings(node);
    let mut source = node;
    let mut seen = HashSet::from([node.node.id]);
    while source
        .extra
        .as_ref()
        .and_then(|extra| extra.parent_id)
        .is_some_and(|id| id > 0)
    {
        let Some(next) = parent(source, kind, by_id).filter(|parent| seen.insert(parent.node.id)) else {
            left_out(&common(node, kind), "the node it leads to is gone or of another kind");
            return None;
        };
        source = next;
    }
    let mut inherited = if seen.len() > 1 { settings(source) } else { own.clone() };
    if seen.len() > 1 && (outbound::has_gateway(kind, &own) || outbound::has_gateway(kind, &inherited)) {
        return None;
    }
    let mut row = common(node, kind);
    let source = Source {
        kind,
        name: &node.node.name,
        host: node.node.host.trim(),
        port: node.node.port.into(),
        server_port: node.effective_server_port().into(),
        settings: &inherited,
    };
    let proxy = outbound::render(source, customer)?;
    if outbound::has_gateway(kind, &inherited) {
        row.set("host", inherited.remove("gateway_host").unwrap_or_default());
        row.set("port", node.effective_server_port());
    }
    row.set("mihomo", proxy);
    Some(row)
}

/// A node of the panel's own kinds.
fn own(node: &FullNode, kind: &str, parent: Option<&FullNode>) -> Row {
    let mut row = common(node, kind);
    if let Some(parent) = parent.filter(|_| !matches!(kind, "vless" | "vmess" | "trojan")) {
        // The server's keys of Shadowsocks 2022 and Hysteria's obfuscation come from it.
        row.set("created_at", parent.node.created_at.as_second());
    }
    let settings = match node.protocol_settings() {
        Value::Object(settings) => settings,
        _ => Row::new(),
    };
    // The operator's address, and paths on the node's own disk.
    const PRIVATE: [&str; 6] = [
        "port_raw",
        "acme_email",
        "cert_chain_path",
        "cert_key_path",
        "ruleSettings",
        "dnsSettings",
    ];
    for (column, value) in settings {
        if !PRIVATE.contains(&column.as_str()) && !row.contains_key(&column) {
            row.set(&column, null_if_blank(value));
        }
    }
    let extra = node.extra.as_ref();
    let column = |of: fn(&crate::models::NodeExtra) -> &String| {
        null_if_blank(extra.map(|extra| of(extra).as_str()).unwrap_or_default().into())
    };
    let tls = without(node.tls_settings(), &["private_key", "ech_key"]);
    match kind {
        "shadowsocks" => {
            row.set("cipher", column(|extra| &extra.cipher));
            // The nodes serve plain Shadowsocks: nobody answers a client that obfuscates.
            row.set("obfs", Value::Null);
            row.set("obfs_settings", Value::Null);
        }
        "vmess" => {
            row.set("tls", node.tls());
            row.set("network", column(|extra| &extra.network));
            row.set("networkSettings", node.network_settings());
            row.set("tlsSettings", in_camel_case(tls));
        }
        "trojan" => {
            row.set("network", column(|extra| &extra.network));
            row.set("network_settings", node.network_settings());
            take_from(&mut row, "server_name", &tls, "server_name");
            take_from(&mut row, "allow_insecure", &tls, "allow_insecure");
        }
        "hysteria" | "tuic" => {
            take_from(&mut row, "server_name", &tls, "server_name");
            take_from(&mut row, "insecure", &tls, "allow_insecure");
        }
        "anytls" => {
            row.set("tls", if node.tls() == 2 { 2 } else { 1 });
            // Saving copies these two into the TLS settings of every node.
            let copied: &[&str] = if node.tls() == 2 {
                &[]
            } else {
                &["server_name", "allow_insecure"]
            };
            take_from(&mut row, "server_name", &tls, "server_name");
            take_from(&mut row, "insecure", &tls, "allow_insecure");
            row.set("tls_settings", without(tls, copied));
        }
        "vless" | "v2node" => {
            row.set("tls", node.tls());
            row.set("tls_settings", tls);
            row.set("flow", column(|extra| &extra.flow));
            row.set("network", column(|extra| &extra.network));
            row.set("network_settings", node.network_settings());
            row.set("encryption", column(|extra| &extra.encryption));
            row.set(
                "encryption_settings",
                without(node.encryption_settings(), &["private_key"]),
            );
            if kind == "v2node" {
                row.set("cipher", column(|extra| &extra.cipher));
                if php::filled(row.get("protocol")).is_none() {
                    row.set("protocol", "vless");
                }
            }
        }
        _ => {}
    }
    if kind == "hysteria" {
        let created = row.get("created_at").map_or(0, php::int);
        row.set("server_key", node_crypto::server_key(created, 16));
    }
    if matches!(kind, "vless" | "anytls" | "v2node")
        && let Some(parent) = parent
    {
        with_parents_keys(&mut row, parent);
    }
    row
}

/// A relay leads to its parent, so its clients need the parent's keys, whatever the form once made for the relay.
fn with_parents_keys(row: &mut Row, parent: &FullNode) {
    if parent.tls() == 2
        && row.get("tls").is_some_and(|tls| php::int(tls) == 2)
        && let Some(Value::Object(tls)) = row.get_mut("tls_settings")
    {
        let keys = parent.tls_settings();
        for key in ["public_key", "short_id"] {
            if let Some(value) = php::at(&keys, &[key]) {
                tls.set(key, value.clone());
            }
        }
    }
    let encryption = parent.extra.as_ref().map(|extra| extra.encryption.as_str());
    if php::filled(row.get("encryption")).is_some_and(|own| own.as_str() == encryption)
        && let Some(password) = php::at(&parent.encryption_settings(), &["password"])
        && let Some(Value::Object(settings)) = row.get_mut("encryption_settings")
    {
        settings.set("password", password.clone());
    }
}

/// A column saved only among the TLS settings.
fn take_from(row: &mut Row, column: &str, tls: &Value, key: &str) {
    if php::first(row, &[column]).is_none()
        && let Some(value) = php::at(tls, &[key])
    {
        row.set(column, null_if_blank(value.clone()));
    }
}

fn without(mut settings: Value, keys: &[&str]) -> Value {
    if let Value::Object(settings) = &mut settings {
        settings.retain(|key, _| !keys.contains(&key.as_str()));
    }
    settings
}

/// The table of VMess nodes names its TLS settings as V2Ray does.
fn in_camel_case(mut tls: Value) -> Value {
    if let Value::Object(settings) = &mut tls {
        for (snake, camel) in [("server_name", "serverName"), ("allow_insecure", "allowInsecure")] {
            if let Some(value) = settings.shift_remove(snake)
                && !settings.contains_key(camel)
            {
                settings.set(camel, value);
            }
        }
    }
    tls
}

/// An empty text stands for PHP's null.
fn null_if_blank(value: Value) -> Value {
    if value == "" { Value::Null } else { value }
}

/// A node behind a range of ports, or a list of them, is given out with one of them. Only Hysteria's clients hop.
fn with_port(mut row: Row) -> Row {
    let Some(Value::String(ports)) = row.get("port").cloned() else {
        return row;
    };
    let hops = ["type", "protocol"].iter().any(|column| {
        row.get(*column)
            .is_some_and(|kind| kind == "hysteria" || kind == "hysteria2")
    });
    if hops {
        row.set("mport", ports);
        return row;
    }
    let ranges: Vec<(i64, i64)> = ports
        .split([',', '/'])
        .filter_map(|part| {
            let (from, to) = part.split_once('-').unwrap_or((part, part));
            let (from, to) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
            (from <= to).then_some((from, to))
        })
        .collect();
    let all: i64 = ranges.iter().map(|(from, to)| to - from + 1).sum();
    let mut chosen = i64::from(u32::from_le_bytes(
        node_crypto::random_bytes(4).try_into().unwrap_or_default(),
    )) % all.max(1);
    for (from, to) in ranges {
        if chosen <= to - from {
            row.set("port", from + chosen);
            break;
        }
        chosen -= to - from + 1;
    }
    row
}

/// Copies of the first node whose names tell the customer about their package.
pub fn with_lines(mut servers: Vec<Row>, lines: &[String]) -> Vec<Row> {
    if let Some(first) = servers.first().cloned() {
        let lines = lines.iter().map(|line| {
            let mut row = first.clone();
            row.set("name", line.as_str());
            row
        });
        servers.splice(0..0, lines);
    }
    servers
}

/// What is left of a package, as PHP's `Helper::trafficConvert` writes it.
pub fn traffic(bytes: i64) -> String {
    let (unit, size) = match bytes {
        ..0 => return "0".to_owned(),
        0..=1024 => return format!("{bytes} B"),
        1025..=1_048_576 => ("KB", 1024.0),
        1_048_577..=1_073_741_824 => ("MB", 1_048_576.0),
        _ => ("GB", 1_073_741_824.0),
    };
    let number = (bytes as f64 / size * 100.0).round() / 100.0;
    format!("{} {unit}", json!(number).to_string().trim_end_matches(".0"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_left_is_written_as_in_php() {
        for (bytes, text) in [
            (-5, "0"),
            (0, "0 B"),
            (1024, "1024 B"),
            (1536, "1.5 KB"),
            (1_073_741_824, "1024 MB"),
            (42_949_672_960, "40 GB"),
            (42_955_041_669, "40 GB"),
            (42_955_041_670, "40.01 GB"),
            (42_949_672_960_000, "40000 GB"),
        ] {
            assert_eq!(traffic(bytes), text);
        }
    }

    #[test]
    fn one_port_of_a_range_is_given_out_except_to_clients_that_hop() {
        let row = |kind: &str, port: &str| {
            with_port(Row::from_iter([
                ("type".to_owned(), kind.into()),
                ("port".to_owned(), port.into()),
            ]))
        };
        let mut chosen = BTreeSet::new();
        for _ in 0..200 {
            let row = row("tuic", "100-102, 200");
            chosen.insert(row["port"].as_i64().unwrap());
            assert!(!row.contains_key("mport"));
        }
        assert_eq!(chosen, BTreeSet::from([100, 101, 102, 200]));
        let hopping = row("hysteria", "100-200,300");
        assert_eq!(
            (&hopping["port"], &hopping["mport"]),
            (&json!("100-200,300"), &json!("100-200,300"))
        );
    }
}
