//! The API V2bX talks to: who may ask, what a node is told, and what its reports leave behind.

use app::{
    models::{
        AuditLog, Plan, Posting, ServerGroup, ServerRoute, StatUserDevice, Subscription, User, UserGroup, UserProfile,
    },
    services::{access, auth_api, calendar, node_crypto, nodes::devices, protocols, settings},
};
use laravel::{
    db,
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;

const TOKEN: &str = "node-api-token";
const GIB: i64 = 1_073_741_824;

async fn plan() -> laravel::Result<Plan> {
    create!(Plan {
        name: "Nodes",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await
}

async fn group(name: &str) -> laravel::Result<u64> {
    let group = create!(ServerGroup {
        name,
        addon_enabled: false,
        price_per_gb: 0_i64,
        addon_note: "",
    })
    .await?;
    Ok(group.id)
}

/// A node of this kind for the customers of these groups.
async fn node(kind: &str, groups: &[u64], more: Value) -> laravel::Result<u64> {
    let mut settings = json!({
        "name": format!("{kind} node"), "host": "node.example.org", "port": 443, "group_id": groups,
    });
    settings
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    Ok(protocols::save_node(kind, &settings).await?.node.id)
}

/// A customer with a month and 100 GiB left, whose accounts are in this group.
async fn customer(plan: &Plan, group: u64) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile {
        group_id: Some(group as i64)
    })
    .await?;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: laravel::now().timestamp().as_second() + 30 * 86_400,
        quota_bytes: 100 * GIB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    access::issue(user.id, false).await?;
    Ok(user)
}

async fn limit_devices(user: &User, devices: i32) -> laravel::Result<()> {
    let mut profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    update!(profile { device_limit: devices }).await
}

fn path(action: &str, kind: &str, id: u64) -> String {
    format!("/api/v1/server/UniProxy/{action}?token={TOKEN}&node_type={kind}&node_id={id}")
}

/// What this node sees now: the addresses of each account.
async fn report(app: &Application, kind: &str, id: u64, seen: &[(&User, &[&str])]) {
    let seen: serde_json::Map<String, Value> = seen
        .iter()
        .map(|(user, addresses)| (user.id.to_string(), json!(addresses)))
        .collect();
    let answer = app.post(path("alive", kind, id)).json(json!(seen)).await;
    answer.assert_ok();
    assert_eq!(answer.json(), json!({"data": true}));
}

async fn online(app: &Application, kind: &str, id: u64) -> Value {
    let answer = app.get(path("alivelist", kind, id)).await;
    answer.assert_ok();
    answer.json()["alive"].clone()
}

#[laravel::test]
async fn all_nodes_together_count_the_devices_of_an_account(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("Everybody").await?);
    let vless = node("vless", &[group], json!({})).await?;
    let trojan = node("trojan", &[group], json!({})).await?;
    let limited = customer(&plan, group).await?;
    limit_devices(&limited, 3).await?;
    let unlimited = customer(&plan, group).await?;
    let (banned, used_up) = (customer(&plan, group).await?, customer(&plan, group).await?);
    for user in [&banned, &used_up] {
        limit_devices(user, 3).await?;
    }
    let mut profile = UserProfile::first_where(UserProfile::user_id.eq(banned.id))
        .await?
        .unwrap();
    update!(profile { banned: true }).await?;
    let mut sub = Subscription::first_where(Subscription::user_id.eq(used_up.id))
        .await?
        .unwrap();
    update!(sub { used_bytes: 100 * GIB }).await?;
    let deleted = customer(&plan, group).await?;
    app::services::user_removal::delete_user(0, deleted.id).await?;

    // Nodes need the numbers only of those they hold to a limit and who may connect.
    report(
        &app,
        "vless",
        vless,
        &[
            (&limited, &["192.0.2.1_a", "192.0.2.2_a"]),
            (&unlimited, &["192.0.2.5_a"]),
            (&banned, &["192.0.2.6_a"]),
            (&used_up, &["192.0.2.7_a"]),
            (&deleted, &["192.0.2.8_a"]),
        ],
    )
    .await;
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    let id = limited.id.to_string();
    assert_eq!(online(&app, "trojan", trojan).await, json!({(id.as_str()): 3}));
    // An address seen by two nodes is one device when the administrator says so.
    settings::set("device_limit_mode", "1").await?;
    assert_eq!(online(&app, "vless", vless).await, json!({(id.as_str()): 2}));
    let (devices, addresses) = devices::of_user(limited.id).await?;
    assert_eq!(devices, 2);
    assert_eq!(
        addresses,
        [format!("192.0.2.1_vless{vless}"), format!("192.0.2.2_vless{vless}")]
    );
    settings::set("device_limit_mode", "0").await?;
    assert_eq!(devices::of_user(limited.id).await?.0, 3);

    // The day's peak and average, under the panel's day.
    assert_eq!(devices::sample().await?, 4);
    report(&app, "vless", vless, &[(&limited, &["192.0.2.1_a"])]).await;
    app.command("device:sample").await.assert_successful();
    let day = StatUserDevice::first_where(StatUserDevice::user_id.eq(limited.id))
        .await?
        .unwrap();
    assert_eq!(day.day, calendar::today());
    assert_eq!((day.peak, day.samples, day.total_count), (3, 2, 5));

    // A node that stopped reporting counts until its next report is overdue.
    app.travel(90.seconds());
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    assert_eq!(online(&app, "trojan", trojan).await[&id], 2);
    app.travel(20.seconds());
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    assert_eq!(online(&app, "trojan", trojan).await[&id], 1);
    app.travel(119.seconds());
    assert_eq!(online(&app, "trojan", trojan).await[&id], 1);
    app.travel(1.seconds());
    assert_eq!(online(&app, "trojan", trojan).await, json!({}));
    assert_eq!(devices::of_user(limited.id).await?, (0, Vec::new()));
    Ok(())
}

/// The actions of V2bX with the method it uses.
const ACTIONS: [(&str, bool); 6] = [
    ("config", false),
    ("user", false),
    ("alivelist", false),
    ("push", true),
    ("alive", true),
    ("status", true),
];

async fn ask(app: &Application, action: &str, sends: bool, query: &str) -> (u16, Value) {
    let path = format!("/api/v1/server/UniProxy/{action}?{query}");
    let answer = if sends {
        app.post(&path).json(json!({})).await
    } else {
        app.get(&path).await
    };
    (answer.status().as_u16(), answer.json())
}

#[laravel::test]
async fn a_node_that_is_gone_is_told_so_in_the_words_v2bx_stops_at(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let hysteria = node("hysteria", &[], json!({})).await?;
    let vmess = node("vmess", &[], json!({"show": 0})).await?;
    let said = |words: &str| (500, json!({"message": words}));
    for (action, sends) in ACTIONS {
        for (query, answer) in [
            ("node_type=vmess&node_id=1".to_owned(), said("token is null")),
            (
                format!("token=0&node_type=vmess&node_id={vmess}"),
                said("token is null"),
            ),
            (
                format!("token=other&node_type=vmess&node_id={vmess}"),
                said("token is error"),
            ),
            (
                format!("token={TOKEN}&node_type=vmess&node_id=999999"),
                said("server is not exist"),
            ),
            (
                format!("token={TOKEN}&node_type=vmess&node_id=abc"),
                said("server is not exist"),
            ),
            (format!("token={TOKEN}&node_type=vmess"), said("server is not exist")),
            // The setup of V2bX finds the kind of a node by asking for one after the other.
            (
                format!("token={TOKEN}&node_type=trojan&node_id={vmess}"),
                said("server is not exist"),
            ),
            (
                format!("token={TOKEN}&node_type=v2node&node_id={vmess}"),
                said("server is not exist"),
            ),
            (format!("token={TOKEN}&node_id={vmess}"), said("server is not exist")),
        ] {
            assert_eq!(ask(&app, action, sends, &query).await, answer, "{action}?{query}");
        }
        // Hidden nodes run before customers see them, and two kinds have two names.
        for query in [
            format!("token={TOKEN}&node_type=v2ray&node_id={vmess}"),
            format!("token={TOKEN}&node_type=hysteria2&node_id={hysteria}"),
        ] {
            assert_eq!(ask(&app, action, sends, &query).await.0, 200, "{action}?{query}");
        }
    }
    protocols::drop_node(vmess).await?;
    for (action, sends) in ACTIONS {
        let query = format!("token={TOKEN}&node_type=vmess&node_id={vmess}");
        assert_eq!(ask(&app, action, sends, &query).await, said("server is not exist"));
    }

    // The older programs have their own words, and the configuration of v2node is no error by its status.
    let words = async |path: &str| {
        let answer = app.get(format!("/api/{path}")).await;
        (answer.status().as_u16(), answer.json())
    };
    for (path, answer) in [
        (
            "v2/server/config".to_owned(),
            (200, json!({"status": "fail", "message": "token is null"})),
        ),
        (
            "v2/server/config?token=x".into(),
            (200, json!({"status": "fail", "message": "token is error"})),
        ),
        (
            format!("v2/server/config?token={TOKEN}&node_id=9"),
            (200, json!({"status": "fail", "message": "server is not exist"})),
        ),
        (
            "v1/server/Deepbwork/user?token=x&node_id=9".into(),
            said("token is error"),
        ),
        (
            format!("v1/server/Deepbwork/user?token={TOKEN}&node_id=9"),
            said("fail"),
        ),
        (
            format!("v1/server/Deepbwork/config?token={TOKEN}&node_id=9"),
            said("پارامتر نادرست است"),
        ),
        (
            format!("v1/server/TrojanTidalab/config?token={TOKEN}&node_id=9&local_port=1"),
            said("节点 یافت نشد"),
        ),
        (
            format!("v1/server/ShadowsocksTidalab/submit?token={TOKEN}&node_id=9"),
            (200, json!({"ret": 0, "msg": "server is not found"})),
        ),
    ] {
        assert_eq!(words(&path).await, answer, "{path}");
    }
    // These are answers and no failures of the panel: everybody could fill the log with them.
    assert_eq!(AuditLog::query().count().await?, 0);
    Ok(())
}

async fn configuration(app: &Application, kind: &str, id: u64) -> (u16, Value) {
    let answer = app.get(path("config", kind, id)).await;
    (answer.status().as_u16(), answer.json())
}

/// The part of a configuration that is about the node and not the same for all.
async fn of_node(app: &Application, kind: &str, settings: Value) -> laravel::Result<Value> {
    let id = node(kind, &[], settings).await?;
    let (status, mut config) = configuration(app, kind, id).await;
    assert_eq!(status, 200, "{config}");
    let shared = config.as_object_mut().unwrap().remove("base_config");
    assert_eq!(
        shared,
        Some(json!({
            "push_interval": 60, "pull_interval": 60, "node_report_min_traffic": 0, "device_online_min_traffic": 0,
        }))
    );
    Ok(config)
}

#[laravel::test]
async fn a_node_gets_the_configuration_php_sends(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let host = "node.example.org";
    // What is not set is null. An empty mKCP seed would be a seed, and an encryption "none" an unknown one.
    let kcp = json!({"network": "kcp", "networkSettings": {"header": {"type": "none"}, "seed": ""}, "server_port": 2443,
        "encryption": "none"});
    assert_eq!(
        of_node(&app, "vless", kcp).await?,
        json!({"server_port": 2443, "network": "kcp", "networkSettings": {"header": {"type": "none"}, "seed": null},
            "tls": 0, "flow": null, "tls_settings": null, "encryption": null, "encryption_settings": null, "host": host})
    );
    let xhttp = json!({"network": "xhttp", "networkSettings": {"path": "/x", "host": "", "mode": "auto",
        "noGRPCHeader": "true", "headers": []}});
    assert_eq!(
        of_node(&app, "vmess", xhttp).await?,
        json!({"server_port": 443, "network": "xhttp", "tls": 0, "host": host,
            "networkSettings": {"path": "/x", "host": null, "mode": "auto", "noGRPCHeader": true}})
    );
    let anytls = json!({"server_name": "tls.example.org", "insecure": 0, "padding_scheme": ""});
    assert_eq!(
        of_node(&app, "anytls", anytls).await?,
        json!({"server_port": 443, "server_name": "tls.example.org", "padding_scheme": null, "tls": 1,
            "tls_settings": null, "host": host})
    );
    let reality = json!({"tls": 2, "tls_settings": {"server_name": "cover.example.org", "public_key": "p",
        "private_key": "k", "short_id": "ab", "server_port": 443}});
    assert_eq!(
        of_node(&app, "anytls", reality).await?,
        json!({"server_port": 443, "server_name": null, "padding_scheme": null, "tls": 2, "host": host,
            "tls_settings": {"server_name": "cover.example.org", "public_key": "p", "private_key": "k",
                "short_id": "ab", "server_port": "443"}})
    );
    assert_eq!(
        of_node(&app, "shadowsocks", json!({"cipher": "aes-128-gcm", "obfs": ""})).await?,
        json!({"server_port": 443, "cipher": "aes-128-gcm", "obfs": null, "obfs_settings": null})
    );

    // TrustTunnel's endpoint is told every name its customers give, also through the nodes that lead to it.
    let endpoint = node("trusttunnel", &[], json!({"custom_sni": "front.example.org"})).await?;
    node(
        "trusttunnel",
        &[],
        json!({"host": "relay.example.org", "parent_id": endpoint}),
    )
    .await?;
    node(
        "trusttunnel",
        &[],
        json!({"host": "other.example.org", "custom_sni": "NODE.example.org",
        "parent_id": endpoint}),
    )
    .await?;
    let (_, config) = configuration(&app, "trusttunnel", endpoint).await;
    assert_eq!(config["allowed_sni"], json!(["front.example.org", "relay.example.org"]));
    assert_eq!(
        (&config["upstream_protocol"], &config["acme_email"]),
        (&json!(""), &Value::Null)
    );

    // Mihomo's kinds: only what the listener needs, and V2bX puts each customer's UUID in the templates.
    let http = json!({"managed": 1, "tls": 1, "certificate": "the customers'", "dialer_proxy": "", "password": ""});
    assert_eq!(
        of_node(&app, "http", http).await?,
        json!({"server_port": 443, "host": host, "username": "{{uuid}}", "password": "{{uuid}}", "tls": true,
            "server_name": host})
    );
    let mieru = json!({"managed": true, "transport": "UDP", "username": "u{{user_id}}", "traffic_pattern": ""});
    assert_eq!(
        of_node(&app, "mieru", mieru).await?,
        json!({"server_port": 443, "host": host, "username": "u{{user_id}}", "password": "{{uuid}}",
            "transport": "UDP"})
    );
    let snell = json!({"managed": true, "version": "4", "psk": "",
        "obfs_opts": {"mode": "shadow-tls", "host": "cover.example.org", "version": "3"}});
    assert_eq!(
        of_node(&app, "snell", snell).await?,
        json!({"server_port": 443, "host": host, "username": "{{uuid}}", "password": "{{uuid}}", "version": 4,
            "obfs_opts": {"mode": "shadow-tls", "host": "cover.example.org", "version": 3}})
    );
    let key = "1a1786c2533e7d5b5b1015d717ea8ce09165858dec91327c66bb958dcbd0050a";
    let sudoku = json!({"managed": true, "key": key, "padding_min": "2", "http_mask": false,
        "httpmask": {"disable": false, "mode": "stream"}, "http_mask_host": "front.example.org"});
    assert_eq!(
        of_node(&app, "sudoku", sudoku).await?,
        json!({"server_port": 443, "host": host, "username": "{{uuid}}", "password": "{{uuid}}", "key": key,
            "padding_min": 2, "http_mask": true, "http_mask_mode": "stream"})
    );

    // A node in front of another one has no listener, and a service outside is not V2bX's.
    let root = node("socks5", &[], json!({"managed": true})).await?;
    let relay = node("socks5", &[], json!({"managed": true, "parent_id": root})).await?;
    let outside = node("socks5", &[], json!({"username": "u", "password": "p"})).await?;
    for (id, status, code) in [(relay, 409, "node_has_parent"), (outside, 501, "node_unmanaged")] {
        let (got, words) = configuration(&app, "socks5", id).await;
        assert_eq!((got, &words["code"]), (status, &json!(code)));
    }
    Ok(())
}

#[laravel::test]
async fn a_node_v2bx_could_not_serve_is_refused_when_it_is_saved(_app: Application) -> laravel::Result<()> {
    let dns = create!(ServerRoute {
        remarks: "Own DNS",
        match_rules: "[]",
        action: "dns",
        action_value: Some("192.0.2.53"),
    })
    .await?;
    for (kind, settings, reason) in [
        (
            "http",
            json!({"username": "everybody", "password": ""}),
            "باید برای هر کاربر یکتا باشند",
        ),
        (
            "http",
            json!({"username": "{{user_id}}", "password": "{{user_id}}"}),
            "قابل حدس است",
        ),
        (
            "mieru",
            json!({"transport": "TCP", "password": "{{name}}"}),
            "قالب مشخصات معتبر نیست",
        ),
        (
            "mieru",
            json!({"transport": "TCP", "port_range": "2000-3000"}),
            "از یک پورت سرویس",
        ),
        ("snell", json!({"version": 4}), "ShadowTLS نسخهٔ ۳"),
        ("sudoku", json!({"key": "short"}), "۶۴ رقم hex"),
        ("http", json!({"route_id": [dns.id]}), "Own DNS"),
    ] {
        let mut settings = settings;
        settings["managed"] = json!(true);
        let refused = node(kind, &[], settings).await.expect_err(reason);
        assert!(refused.to_string().contains(reason), "{kind}: {refused}");
    }
    Ok(())
}

#[laravel::test]
async fn v2bx_is_the_entry_to_a_service_outside(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let host_key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
    let with = |settings: Value| {
        let mut all = json!({"host": "service.example.org", "port": 22, "server_port": 8443,
            "gateway_host": "gate.example.org"});
        all.as_object_mut()
            .unwrap()
            .extend(settings.as_object().unwrap().clone());
        all
    };
    // An overlay network has no address of its own.
    let within = |settings: Value| {
        let mut all = with(settings);
        all["host"] = json!("");
        all["port"] = Value::Null;
        all
    };
    // The ways on are what PHP answers for the same nodes.
    for (kind, settings, gateway) in [
        (
            "ssh",
            with(json!({"username": "root", "password": "pw", "host_key": [host_key]})),
            json!({"type": "ssh", "username": "root", "password": "pw", "host-key": [host_key],
                "host-key-algorithms": ["ssh-ed25519"], "server": "service.example.org", "port": 22}),
        ),
        (
            "wireguard",
            with(
                json!({"port": 51820, "ip": "10.0.0.2", "private_key": "own", "public_key": "its", "udp": true,
                "allowed_ips": ["0.0.0.0/0"]}),
            ),
            json!({"type": "wireguard", "ip": "10.0.0.2", "private-key": "own", "udp": true, "peers": [{
                "public-key": "its", "allowed-ips": ["0.0.0.0/0"], "server": "service.example.org", "port": 51820}]}),
        ),
        (
            "gostrelay",
            with(json!({"port": 8443, "username": "u", "password": "p", "tls": 1, "udp": true, "sni": ""})),
            json!({"type": "gost-relay", "udp": true, "tls": true, "username": "u", "password": "p",
                "server": "service.example.org", "port": 8443}),
        ),
        (
            "openvpn",
            with(json!({"port": 1194, "proto": "udp", "ca": "the CA", "username": "u", "password": "p"})),
            json!({"type": "openvpn", "proto": "udp", "ca": "the CA", "username": "u", "password": "p",
                "server": "service.example.org", "port": 1194}),
        ),
        (
            "zerotier",
            within(json!({"network": "8056c2e21c000001", "udp": true})),
            json!({"type": "zerotier", "network": "8056c2e21c000001", "udp": true}),
        ),
        (
            "easytier",
            within(json!({"network_name": "net", "network_secret": "s", "peers": ["tcp://peer.example.org:11010"]})),
            json!({"type": "easytier", "network-name": "net", "network-secret": "s",
                "peers": ["tcp://peer.example.org:11010"], "no-listener": true}),
        ),
    ] {
        assert_eq!(
            of_node(&app, kind, settings).await?,
            json!({"host": "gate.example.org", "server_name": "gate.example.org", "server_port": 8443, "tls": true,
                "username": "{{uuid}}", "password": "{{uuid}}", "gateway": gateway}),
            "{kind}"
        );
    }
    let tailscale = node("tailscale", &[], within(json!({"auth_key": "tskey-1", "udp": true}))).await?;
    let (_, config) = configuration(&app, "tailscale", tailscale).await;
    assert_eq!(
        config["gateway"],
        json!({"type": "tailscale", "auth-key": "tskey-1", "udp": true, "hostname": format!("irboard-{tailscale}")})
    );
    // Without an entry of V2bX's these are services outside.
    let outside = node("zerotier", &[], json!({"network": "8056c2e21c000001"})).await?;
    assert_eq!(configuration(&app, "zerotier", outside).await.0, 501);

    for (kind, settings, reason) in [
        (
            "gostrelay",
            with(json!({"gateway_host": "https://gate.example.org/x"})),
            "دامنهٔ عمومی",
        ),
        ("gostrelay", with(json!({"server_port": null})), "پورت ورودی درگاه"),
        (
            "gostrelay",
            with(json!({"host": "GATE.example.org", "port": 8443})),
            "همان ورودی درگاه",
        ),
        ("gostrelay", with(json!({"interface_name": "eth0"})), "مجاز نیست"),
        ("gostrelay", with(json!({"username": "{{uuid}}"})), "قالب کاربر"),
        ("gostrelay", with(json!({"parent_id": tailscale})), "بدون والد"),
        ("ssh", with(json!({"username": "root", "password": "pw"})), "کلید عمومی"),
        (
            "ssh",
            with(json!({"username": "root", "host_key": [host_key]})),
            "password",
        ),
        ("tailscale", with(json!({"auth_key": "k"})), "شبکهٔ مجازی"),
        (
            "tailscale",
            within(json!({"control_url": "http://head.example.org"})),
            "https://",
        ),
        ("zerotier", within(json!({"network": "x"})), "network"),
        ("easytier", within(json!({"network_name": "net"})), "همتای خروجی"),
    ] {
        let refused = node(kind, &[], settings).await.expect_err(reason);
        assert!(refused.to_string().contains(reason), "{kind}: {refused}");
    }
    Ok(())
}

/// A node that keeps its list like V2bX: it says which one it has, applies the changes it is sent, and
/// works out the hash of what it ends up with.
struct Follower {
    path: String,
    etag: String,
    users: BTreeMap<u64, Value>,
}

#[derive(Debug, PartialEq)]
enum Told {
    Nothing,
    Everything,
    /// How many accounts were set and how many taken away.
    Changes(usize, usize),
}

impl Follower {
    fn of(kind: &str, node: u64) -> Self {
        Self {
            path: path("user", kind, node),
            etag: String::new(),
            users: BTreeMap::new(),
        }
    }

    fn hash(&self) -> String {
        let limit = |user: &Value, name: &str| user[name].as_i64().unwrap_or(0);
        let lines: Vec<_> = self
            .users
            .iter()
            .map(|(id, user)| {
                let (speed, devices) = (limit(user, "speed_limit"), limit(user, "device_limit"));
                format!("{id},{speed},{devices},{}", user["uuid"].as_str().unwrap())
            })
            .collect();
        node_crypto::hex_lower(&Sha1::digest(lines.join("\n")))
    }

    async fn ask(&mut self, app: &Application) -> Told {
        let asked = app
            .get(&self.path)
            .header("If-None-Match", &self.etag)
            .header("X-Response-Format", "msgpack")
            .header("X-User-Delta", if self.etag.is_empty() { "" } else { "1" })
            .await;
        let etag = asked.header("etag").unwrap().to_owned();
        let whole = app.get(&self.path).await;
        assert_eq!(whole.header("etag"), Some(etag.as_str()));
        let of = |users: &Value| -> BTreeMap<u64, Value> {
            let users = users.as_array().unwrap().iter();
            users.map(|user| (user["id"].as_u64().unwrap(), user.clone())).collect()
        };
        let told = if asked.status() == 304 {
            assert_eq!(etag, self.etag);
            Told::Nothing
        } else {
            asked.assert_ok();
            assert_eq!(asked.header("content-type"), Some("application/x-msgpack"));
            let body: Value = rmp_serde::from_slice(asked.bytes()).unwrap();
            if asked.header("x-user-delta") == Some("1") {
                assert_eq!(format!("{:?}", body["base"].as_str().unwrap()), self.etag);
                let (set, del) = (of(&body["set"]), body["del"].as_array().unwrap());
                let told = Told::Changes(set.len(), del.len());
                self.users.extend(set);
                self.users.retain(|id, _| !del.contains(&json!(id)));
                assert_eq!(self.hash(), body["hash"]);
                told
            } else {
                self.users = of(&body["users"]);
                Told::Everything
            }
        };
        assert_eq!(self.users, of(&whole.json()["users"]));
        assert_eq!(format!("{:?}", self.hash()), etag);
        self.etag = etag;
        told
    }
}

async fn changes_of_access() -> laravel::Result<i64> {
    let changes = db::query!("SELECT seq FROM sqlite_sequence WHERE name = 'access_changes'");
    Ok(changes.scalar().await?.unwrap())
}

/// One statement about one account, as somebody at the database would write it.
async fn write(sql: &'static str, account: u64) -> laravel::Result<()> {
    let written = db::default_connection()?.query(sql).bind(account).update().await?;
    assert_eq!(written, 1, "{sql}");
    Ok(())
}

async fn pay(user: &User, amount: i64) -> laravel::Result<()> {
    let reference = format!("test:{}:{amount}", user.id);
    create!(Posting {
        user_id: user.id,
        amount,
        reference: &reference,
    })
    .await?;
    Ok(())
}

#[laravel::test]
async fn a_node_hears_of_every_change_of_its_users_and_of_nothing_else(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let plan = plan().await?;
    let (own, relay) = (group("own").await?, group("relay").await?);
    let node = node("vless", &[own, relay], json!({})).await?;
    let (user, other) = (customer(&plan, own).await?, customer(&plan, own).await?);
    let guest = customer(&plan, 999).await?;
    let mut v2bx = Follower::of("vless", node);
    assert_eq!(v2bx.ask(&app).await, Told::Everything);
    assert_eq!(v2bx.users.keys().copied().collect::<Vec<_>>(), [user.id, other.id]);
    assert_eq!(v2bx.ask(&app).await, Told::Nothing);

    // What decides nothing does not even make the panel look: traffic within a plan, money of somebody
    // who bought no group, a new link.
    let before = changes_of_access().await?;
    let traffic = json!({(user.id.to_string()): [GIB, GIB], (other.id.to_string()): [1, 2]});
    app.post(path("push", "vless", node)).json(traffic).await.assert_ok();
    pay(&user, 500).await?;
    write("UPDATE access_keys SET token = 'another' WHERE user_id = ?", user.id).await?;
    write("UPDATE user_profiles SET remarks = 'known' WHERE user_id = ?", user.id).await?;
    assert_eq!(changes_of_access().await?, before);
    assert_eq!(v2bx.ask(&app).await, Told::Nothing);

    for (sql, told) in [
        (
            "UPDATE user_profiles SET speed_limit = 50 WHERE user_id = ?",
            Told::Changes(1, 0),
        ),
        (
            "UPDATE user_profiles SET device_limit = 3 WHERE user_id = ?",
            Told::Changes(1, 0),
        ),
        (
            "UPDATE user_profiles SET speed_limit = 0 WHERE user_id = ?",
            Told::Changes(1, 0),
        ),
        (
            "UPDATE access_keys SET uuid = 'another' WHERE user_id = ?",
            Told::Changes(1, 0),
        ),
        (
            "UPDATE user_profiles SET banned = 1 WHERE user_id = ?",
            Told::Changes(0, 1),
        ),
        (
            "UPDATE user_profiles SET banned = 0 WHERE user_id = ?",
            Told::Changes(1, 0),
        ),
        (
            "UPDATE user_profiles SET group_id = 999 WHERE user_id = ?",
            Told::Changes(0, 1),
        ),
        ("UPDATE subscriptions SET expires = 1 WHERE user_id = ?", Told::Nothing),
    ] {
        write(sql, user.id).await?;
        assert_eq!(v2bx.ask(&app).await, told, "{sql}");
    }

    // A plan that is used up, and one whose time is over: nobody writes that down.
    let mut month = Subscription::first_where(Subscription::user_id.eq(other.id))
        .await?
        .unwrap();
    let all = json!({(other.id.to_string()): [0, 100 * GIB]});
    app.post(path("push", "vless", node)).json(all).await.assert_ok();
    assert_eq!(v2bx.ask(&app).await, Told::Changes(0, 1));
    let ends = laravel::now().timestamp().as_second() + 100;
    update!(month {
        used_bytes: 0_i64,
        expires: ends
    })
    .await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(1, 0));
    for (seconds, told) in [(100, Told::Nothing), (1, Told::Changes(0, 1))] {
        app.travel(seconds.seconds());
        assert_eq!(v2bx.ask(&app).await, told);
    }

    // A group beside the plan's, for a while.
    let now = laravel::now().timestamp().as_second();
    let mut grant = create!(UserGroup {
        user_id: guest.id,
        group_id: relay,
        is_paid: true,
        unbilled_bytes: 0_i64,
        expired_at: Some(now + 60),
    })
    .await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(1, 0));
    for (seconds, told) in [(59, Told::Nothing), (1, Told::Changes(0, 1))] {
        app.travel(seconds.seconds());
        assert_eq!(v2bx.ask(&app).await, told);
    }
    update!(grant { expired_at: None }).await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(1, 0));
    // Once it has a price, it takes a wallet with something in it.
    let mut tier = ServerGroup::find_or_fail(relay).await?;
    update!(tier {
        addon_enabled: true,
        price_per_gb: 1000_i64
    })
    .await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(0, 1));
    pay(&guest, 5_000).await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(1, 0));
    let before = changes_of_access().await?;
    for (gigabytes, told) in [(1, Told::Nothing), (2, Told::Nothing), (3, Told::Changes(0, 1))] {
        let traffic = json!({(guest.id.to_string()): [gigabytes * GIB, 0]});
        app.post(path("push", "vless", node)).json(traffic).await.assert_ok();
        assert_eq!(v2bx.ask(&app).await, told);
    }
    assert_eq!(changes_of_access().await?, before + 1);
    update!(tier { addon_enabled: false }).await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(1, 0));
    UserGroup::query().filter(UserGroup::id.eq(grant.id)).delete().await?;
    assert_eq!(v2bx.ask(&app).await, Told::Changes(0, 1));
    assert!(v2bx.users.is_empty());
    Ok(())
}
