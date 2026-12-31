//! What a mihomo client gets for a node of one of mihomo's own kinds (PHP Irboard: Mihomo/{Outbound,ManagedServer,
//! Gateway}.php).
//!
//! Such a node is one of three things. An external service, whose credentials are the same for everybody: the profile
//! has them as they were saved. A node V2bX serves (`managed`), where every customer has their own. Or a V2bX listener
//! in front of an external service (`gateway_host`), where customers get the listener and never the service behind it.

use super::{
    php::{self, Row},
    registry, ssh_keys, sudoku,
};
use serde_json::{Value, json};

/// Kinds V2bX can serve to many customers itself.
const MANAGED: [&str; 6] = ["http", "socks5", "mieru", "shadowquic", "sudoku", "snell"];
/// Kinds V2bX can stand in front of.
const GATEWAYS: [&str; 7] = [
    "wireguard",
    "gostrelay",
    "ssh",
    "openvpn",
    "tailscale",
    "zerotier",
    "easytier",
];
/// Kinds that are a network of their own and have no address to connect to.
const OVERLAYS: [&str; 3] = ["tailscale", "zerotier", "easytier"];

/// The customer a profile is made for.
#[derive(Debug, Clone, Copy)]
pub struct Customer<'a> {
    pub id: u64,
    pub uuid: &'a str,
}

/// A node of one of these kinds: its settings, and where it is reached.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub host: &'a str,
    pub port: i64,
    pub server_port: i64,
    pub settings: &'a Row,
}

pub fn has_gateway(kind: &str, settings: &Row) -> bool {
    GATEWAYS.contains(&kind) && gateway_host(settings).is_some()
}

fn gateway_host(settings: &Row) -> Option<&str> {
    settings
        .get("gateway_host")?
        .as_str()
        .map(str::trim)
        .filter(|host| !host.is_empty())
}

/// Whether V2bX serves the node itself, each customer with credentials of their own.
pub fn is_managed(kind: &str, settings: &Row) -> bool {
    MANAGED.contains(&kind)
        && php::first(settings, &["managed"])
            .and_then(crate::services::protocols::val_to_bool)
            .unwrap_or(false)
}

/// The proxy a customer's profile has for this node, or None where there is none that could work.
pub fn render(node: Source<'_>, customer: Customer<'_>) -> Option<Row> {
    let Source { kind, settings, .. } = node;
    let protocol = registry::get(kind)?;
    if has_gateway(kind, settings) {
        return Some(gateway(node, customer));
    }
    let mut options = protocol.options(settings);
    if !OVERLAYS.contains(&kind) && !node.host.is_empty() {
        options.insert("server".to_owned(), node.host.into());
        // A port range takes the place of the port.
        if node.port > 0 && !(kind == "mieru" && php::filled(options.get("port-range")).is_some()) {
            options.insert("port".to_owned(), node.port.into());
        }
    }
    if is_managed(kind, settings) {
        options = own_credentials(kind, options, customer)?;
    }
    let options = as_adapter_reads(kind, options);
    let mut proxy = Row::from_iter([
        ("name".to_owned(), node.name.into()),
        ("type".to_owned(), protocol.mihomo_type.as_str().into()),
    ]);
    proxy.extend(
        options
            .into_iter()
            .map(|(option, value)| (option, fill_in(value, customer))),
    );
    Some(proxy)
}

/// The V2bX listener in front of an external service: SOCKS5 over TLS.
fn gateway(node: Source<'_>, customer: Customer<'_>) -> Row {
    let udp = registry::get(node.kind)
        .and_then(|protocol| protocol.options(node.settings).get("udp").cloned())
        .is_some_and(|udp| php::truthy(&udp));
    let proxy = json!({
        "name": node.name, "type": "socks5", "server": gateway_host(node.settings), "port": node.server_port,
        "username": customer.uuid, "password": customer.uuid, "tls": true, "skip-cert-verify": false, "udp": udp,
    });
    match proxy {
        Value::Object(proxy) => proxy,
        _ => Row::new(),
    }
}

/// A served node's options with this customer's credentials. A blank one stands for their UUID.
fn own_credentials(kind: &str, mut options: Row, customer: Customer<'_>) -> Option<Row> {
    let templates: &[&str] = match kind {
        "sudoku" => {
            // Anything but the customer's own split would let its holder connect as anybody.
            let master = options.get("key")?.as_str()?;
            let key = sudoku::user_key(master, customer.uuid)?;
            options.insert("key".to_owned(), key.into());
            &[]
        }
        "snell" => &["psk"],
        _ => &["username", "password"],
    };
    for field in templates {
        if php::filled(options.get(*field)).is_none() {
            options.insert((*field).to_owned(), "{{uuid}}".into());
        }
    }
    if kind == "snell"
        && let Some(psk) = options.get("psk").cloned()
        && let Some(Value::Object(obfs)) = options.get_mut("obfs-opts")
    {
        // ShadowTLS tells Snell's customers apart: its password is theirs.
        obfs.insert("password".to_owned(), psk);
    }
    Some(options)
}

fn as_adapter_reads(kind: &str, mut options: Row) -> Row {
    // The export from PHP writes "tcp" where a node has no transport; MASQUE's is a kind of HTTP.
    if kind == "masque" && options.get("network").is_some_and(|network| network == "tcp") {
        options.remove("network");
    }
    if kind == "ssh"
        && php::filled(options.get("host-key-algorithms")).is_none()
        && let Some(Value::Array(keys)) = options.get("host-key")
    {
        let algorithms = ssh_keys::host_key_algorithms(keys.iter().filter_map(Value::as_str));
        if !algorithms.is_empty() {
            options.insert("host-key-algorithms".to_owned(), json!(algorithms));
        }
    }
    // Mihomo's short form for one peer can ignore allowed-ips, so explicit routes go into the long form.
    if kind == "wireguard"
        && php::filled(options.get("peers")).is_none()
        && php::filled(options.get("allowed-ips")).is_some()
    {
        const PEER: [&str; 6] = [
            "server",
            "port",
            "public-key",
            "pre-shared-key",
            "reserved",
            "allowed-ips",
        ];
        let (peer, mut rest): (Row, Row) = options.into_iter().partition(|(name, _)| PEER.contains(&name.as_str()));
        rest.insert("peers".to_owned(), json!([peer]));
        options = rest;
    }
    options
}

/// The customer's own values in place of the `{{uuid}}` and `{{user_id}}` an administrator wrote.
fn fill_in(value: Value, customer: Customer<'_>) -> Value {
    match value {
        Value::String(text) if text.contains("{{") => text
            .replace("{{uuid}}", customer.uuid)
            .replace("{{user_id}}", &customer.id.to_string())
            .into(),
        Value::Array(list) => list.into_iter().map(|item| fill_in(item, customer)).collect(),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, v)| (key, fill_in(v, customer))).collect()),
        other => other,
    }
}

/// Readies the settings of a node that is about to be saved over `before`: one name per option, no credentials carried
/// from one mode into the other, and a new master key for a Sudoku node V2bX is to serve and that has none. Fails with
/// a text for the administrator when a Sudoku key cannot be used.
pub fn prepare(kind: &str, settings: &mut Row, before: &Row, is_relay: bool) -> Result<(), &'static str> {
    let Some(protocol) = registry::get(kind) else {
        return Ok(());
    };
    protocol.name_by_column(settings, before);
    // A provider's secret must not become everybody's template, nor a master key be published.
    if !before.is_empty() && is_managed(kind, before) != is_managed(kind, settings) {
        let mut saved = before.clone();
        protocol.name_by_column(&mut saved, before);
        for column in authentication_columns(kind) {
            if settings.get(*column) == saved.get(*column) {
                settings.remove(*column);
            }
        }
    }
    if kind != "sudoku" || is_relay {
        return Ok(());
    }
    let key = php::text_of(settings, &["key"]);
    match (key.trim().is_empty(), is_managed(kind, settings)) {
        (true, true) => {
            settings.insert("key".to_owned(), sudoku::generate().into());
            Ok(())
        }
        (true, false) => Err("کلید سرویس Sudoku را وارد کنید."),
        (false, true) => sudoku::problem(&key).map_or(Ok(()), Err),
        (false, false) => Ok(()),
    }
}

/// The columns that hold who may connect; they belong to the mode the node was saved in.
fn authentication_columns(kind: &str) -> &'static [&'static str] {
    match kind {
        "sudoku" => &["key"],
        "snell" => &["psk"],
        "http" | "socks5" => &["username", "password", "certificate", "private_key"],
        "mieru" | "shadowquic" => &["username", "password"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(value: Value) -> Row {
        value.as_object().unwrap().clone()
    }

    fn prepared(kind: &str, settings: Value, before: Value) -> Row {
        let mut settings = row(settings);
        prepare(kind, &mut settings, &row(before), false).unwrap();
        settings
    }

    #[test]
    fn an_edit_keeps_the_options_saved_under_mihomos_names() {
        // Nothing but the name was changed.
        let old = json!({"private-key": "a", "allowed-ips": ["0.0.0.0/0"], "mtu": 1400});
        let kept = json!({"private_key": "a", "allowed_ips": ["0.0.0.0/0"], "mtu": 1400});
        assert_eq!(prepared("wireguard", old.clone(), old.clone()), row(kept));
        // The form writes the column, pasted options the other name: the one that is new counts.
        let mut form = row(old.clone());
        form.insert("private_key".to_owned(), "b".into());
        assert_eq!(prepared("wireguard", form.into(), old)["private_key"], "b");
        let pasted = json!({"private_key": "a", "private-key": "c"});
        let settings = prepared("wireguard", pasted, json!({"private_key": "a"}));
        assert_eq!(settings, row(json!({"private_key": "c"})));
    }

    #[test]
    fn another_mode_starts_without_the_credentials_of_the_last() {
        let before = json!({"managed": 1, "username": "{{uuid}}", "private-key": "pem", "certificate": "pem"});
        let mut settings = row(before.clone());
        settings.insert("managed".to_owned(), 0.into());
        assert_eq!(
            prepared("http", settings.clone().into(), before.clone()),
            row(json!({"managed": 0}))
        );
        // What was typed for the new mode stays.
        settings.insert("username".to_owned(), "provider".into());
        let settings = prepared("http", settings.into(), before);
        assert_eq!(settings, row(json!({"managed": 0, "username": "provider"})));
    }

    #[test]
    fn a_masque_profile_has_no_transport_the_export_made_up() {
        let customer = Customer { id: 1, uuid: "u" };
        let network = |network: &str| {
            let settings = row(json!({"network": network, "private_key": "k"}));
            let node = Source {
                kind: "masque",
                name: "M",
                host: "m.example.org",
                port: 443,
                server_port: 443,
                settings: &settings,
            };
            render(node, customer).unwrap().get("network").cloned()
        };
        assert_eq!(network("tcp"), None);
        assert_eq!(network("h2"), Some(json!("h2")));
    }
}
