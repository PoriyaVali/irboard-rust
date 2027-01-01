//! The profiles of the client apps: what PHP's own classes answer for the same nodes, and the link itself.

use app::{
    models::{AccessKey, Plan, Subscription, User, UserProfile},
    services::{
        access, auth_api,
        profiles::{self, Account, Client, Site, php::Row},
        protocols, settings,
    },
};
use laravel::{
    model::{create, update},
    testing::prelude::*,
};
use serde_json::{Value, json};
use std::path::Path;

const GIB: i64 = 1_073_741_824;

/// The customer and the nodes PHP's classes were given (tests/fixtures/profiles/php holds their answers).
fn recorded() -> (Account, Vec<Row>) {
    let recorded: Value = serde_json::from_str(include_str!("fixtures/profiles/nodes.json")).unwrap();
    let customer = &recorded["customer"];
    let account = Account {
        id: customer["id"].as_u64().unwrap(),
        uuid: customer["uuid"].as_str().unwrap().to_owned(),
        token: customer["token"].as_str().unwrap().to_owned(),
        uploaded: customer["u"].as_i64().unwrap(),
        downloaded: customer["d"].as_i64().unwrap(),
        quota: customer["transfer_enable"].as_i64().unwrap(),
        expires: customer["expired_at"].as_i64(),
    };
    let nodes = recorded["nodes"].as_array().unwrap().iter();
    (account, nodes.map(|node| node.as_object().unwrap().clone()).collect())
}

/// The panel of the recordings, with an administrator's own templates.
fn site() -> Site {
    Site {
        name: "V2Board".to_owned(),
        url: "https://panel.example.test".to_owned(),
        rules: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/profiles/rules"),
    }
}

fn profile_of(client: &str, nodes: &[Row]) -> String {
    let client = Client::of(client).unwrap();
    profiles::answer(client, &recorded().0, nodes, &site()).unwrap().body
}

fn proxies(profile: &str) -> Vec<Value> {
    let profile: Value = serde_yaml_ng::from_str(profile).unwrap();
    profile["proxies"].as_array().unwrap().clone()
}

fn names(list: &[Value]) -> Vec<&str> {
    list.iter().map(|entry| entry["name"].as_str().unwrap()).collect()
}

#[track_caller]
fn assert_same_text(client: &str, own: &str, php: &str) {
    for (i, (own, php)) in own.lines().zip(php.lines()).enumerate() {
        assert_eq!(own, php, "{client}, line {}", i + 1);
    }
    assert_eq!(own, php, "{client}");
}

#[laravel::test]
async fn clients_get_the_profiles_of_php(_app: Application) -> laravel::Result<()> {
    let (account, nodes) = recorded();
    // The Clash of old has none of these transports. PHP writes the nodes as plain TCP, which never connects.
    let unknown_to_clash = ["vmess/kcp", "vmess/httpupgrade", "vmess/xhttp"];
    for (flag, recording) in [
        (
            "clashmeta/2.11 mihomo/1.19",
            include_str!("fixtures/profiles/php/mihomo.txt"),
        ),
        ("clash.meta", include_str!("fixtures/profiles/php/mihomo.txt")),
        ("clash-verge/v2.4", include_str!("fixtures/profiles/php/verge.txt")),
        ("clash-nyanpasu/1.6", include_str!("fixtures/profiles/php/verge.txt")),
        ("clash/1.18", include_str!("fixtures/profiles/php/clash.txt")),
    ] {
        let answer = profiles::answer(Client::of(flag).unwrap(), &account, &nodes, &site())?;
        assert_same_text(flag, &answer.body, recording);
        let header = |name: &str| {
            answer
                .headers
                .iter()
                .find(|(own, _)| *own == name)
                .map(|(_, value)| value.as_str())
        };
        let traffic = "upload=3221225472; download=7516192768; total=53687091200; expire=";
        assert_eq!(header("subscription-userinfo"), Some(traffic), "{flag}");
        assert_eq!(
            header("content-disposition"),
            Some("attachment;filename*=UTF-8''V2Board"),
            "{flag}"
        );
    }
    let plain = profile_of("clash", &nodes);
    let plain = proxies(&plain);
    assert!(!names(&plain).iter().any(|name| unknown_to_clash.contains(name)));
    Ok(())
}

#[laravel::test]
async fn one_bad_node_does_not_spoil_a_profile(_app: Application) -> laravel::Result<()> {
    let (_, nodes) = recorded();
    let named = |name: &str| nodes.iter().find(|node| node["name"] == name).unwrap().clone();
    let change = |name: &str, column: &str, value: Value| {
        let mut node = Value::Object(named(name));
        *node.pointer_mut(column).unwrap() = value;
        node.as_object().unwrap().clone()
    };
    let good = [
        named("vless/tcp-reality-vision"),
        named("hysteria2/salamander"),
        named("trojan/ws"),
    ];
    let bad = [
        change(
            "vless/tcp-reality-vision",
            "/tls_settings/public_key",
            json!("no key at all"),
        ),
        change("vless/tcp-tls-vision", "/flow", json!("xtls-rprx-direct")),
        change("shadowsocks/aes-128-gcm", "/cipher", json!("des-cfb")),
        change("tuic/bbr", "/udp_relay_mode", json!("neither")),
        change("http/plain", "/mihomo/port", json!("eighty")),
        change("ext/ssr", "/mihomo/obfs", json!("unknown")),
    ];
    let mixed: Vec<Row> = bad
        .iter()
        .zip(good.iter().cycle())
        .flat_map(|(bad, good)| [bad.clone(), good.clone()])
        .collect();
    for client in ["mihomo", "verge"] {
        let profile = profile_of(client, &mixed);
        let proxies = proxies(&profile);
        assert_eq!(
            names(&proxies)[..4],
            ["own", "vless/tcp-reality-vision", "hysteria2/salamander", "trojan/ws"],
            "{client}"
        );
        assert!(
            !profile.contains("xtls-rprx-direct") && !profile.contains("eighty"),
            "{client}"
        );
    }

    // Two nodes of one name, and one named like a group or like what mihomo itself has.
    let twice = ["trojan/ws", "trojan/ws", "⚡ Auto", "DIRECT", "own"].map(|name| {
        let mut node = named("trojan/ws");
        node.insert("name".to_owned(), name.into());
        node
    });
    let proxies = proxies(&profile_of("mihomo", &twice));
    assert_eq!(
        names(&proxies),
        ["own", "trojan/ws", "trojan/ws 2", "⚡ Auto 2", "DIRECT 2", "own 2"]
    );
    Ok(())
}

#[laravel::test]
async fn a_group_without_members_is_in_no_rule(_app: Application) -> laravel::Result<()> {
    let (_, nodes) = recorded();
    let only: Vec<Row> = nodes.into_iter().filter(|node| node["name"] == "gw/ssh").collect();
    let profile: Value = serde_yaml_ng::from_str(&profile_of("mihomo", &only)).unwrap();
    let groups = profile["proxy-groups"].as_array().unwrap();
    // "Served here" takes no gateway, and nobody has the name "Nobody" asks for.
    assert_eq!(names(groups), ["V2Board", "⚡ Auto", "XHTTP"]);
    assert_eq!(
        groups[0]["proxies"],
        json!(["⚡ Auto", "XHTTP", "own", "DIRECT", "gw/ssh"])
    );
    assert_eq!(groups[2]["proxies"], json!(["DIRECT"]));
    let rules = profile["rules"].as_array().unwrap();
    assert_eq!(rules.last().unwrap(), "MATCH,V2Board");
    // Without a single node there is a profile too, and only what has something in it is named.
    let empty: Value = serde_yaml_ng::from_str(&profile_of("mihomo", &[])).unwrap();
    assert_eq!(names(empty["proxy-groups"].as_array().unwrap()), ["V2Board", "XHTTP"]);
    assert_eq!(empty["proxy-groups"][0]["proxies"], json!(["XHTTP", "own", "DIRECT"]));
    Ok(())
}

/// A customer of a plan with one node, and the address of their subscription.
async fn customer(nodes: &[Value]) -> laravel::Result<(User, AccessKey, String)> {
    let plan = create!(Plan {
        name: "Profiles",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 1_000_i64,
        enabled: true
    })
    .await?;
    for node in nodes {
        let mut node = node.clone();
        node["plan_id"] = json!(plan.id);
        protocols::save_node(node["type"].as_str().unwrap(), &node).await?;
    }
    let user = User::factory().create().await?;
    auth_api::ensure_profile(user.id).await?;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: laravel::now().timestamp().as_second() + 30 * 86_400,
        quota_bytes: 100 * GIB,
        used_bytes: 5 * GIB,
        uploaded: GIB,
    })
    .await?;
    access::issue(user.id, false).await?;
    let key = AccessKey::first_where(AccessKey::user_id.eq(user.id)).await?.unwrap();
    let link = format!("/api/v1/client/subscribe?token={}", key.token);
    Ok((user, key, link))
}

fn a_node(name: &str) -> Value {
    json!({"type": "vmess", "name": name, "host": "node.example.org", "port": 443, "server_port": 443, "network": "tcp", "tls": 0})
}

#[laravel::test]
async fn a_link_says_why_it_is_refused(app: Application) -> laravel::Result<()> {
    let (user, _, link) = customer(&[a_node("One")]).await?;
    for (link, why) in [
        ("?token=", "token is null"),
        ("", "token is null"),
        ("?token=abc", "token is error"),
    ] {
        let answer = app
            .get(format!("/api/v1/client/subscribe{link}"))
            .header("User-Agent", "mihomo")
            .await;
        answer.assert_forbidden().assert_json(json!({ "message": why }));
    }
    let refused = "اشتراک شما منقضی شده یا غیرفعال است.";
    let now = laravel::now().timestamp().as_second();
    for (expires, quota, used, is_served) in [
        (now + 60, 100 * GIB, 0, true),
        (0, 100 * GIB, 0, true),
        (now - 1, 100 * GIB, 0, false),
        (now + 60, 0, 0, false),
        // The nodes let a customer wait whose traffic is used up. The app still shows them that it is.
        (now + 60, 100 * GIB, 100 * GIB, true),
    ] {
        let mut sub = Subscription::first_where(Subscription::user_id.eq(user.id))
            .await?
            .unwrap();
        update!(sub {
            expires,
            quota_bytes: quota,
            used_bytes: used
        })
        .await?;
        let answer = app.get(&link).header("User-Agent", "mihomo").await;
        if is_served {
            answer.assert_ok().assert_see("One");
        } else {
            assert_eq!(answer.assert_forbidden().text(), refused);
        }
    }
    let mut profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    update!(profile { banned: true }).await?;
    assert_eq!(
        app.get(&link)
            .header("User-Agent", "mihomo")
            .await
            .assert_forbidden()
            .text(),
        refused
    );
    Ok(())
}

#[laravel::test]
async fn the_link_gives_a_clash_app_its_profile(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    let (_, key, link) = customer(&[a_node("One"), a_node("Two")]).await?;
    settings::set("app_name", "Panel of ours").await?;
    let get = async |agent: &str| app.get(&link).header("User-Agent", agent).await;

    let answer = get("ClashMetaForAndroid/2.11").await;
    answer.assert_ok();
    let userinfo = format!(
        "upload={GIB}; download={}; total={}; expire={}",
        4 * GIB,
        100 * GIB,
        laravel::now().timestamp().as_second() + 30 * 86_400
    );
    for (name, value) in [
        ("subscription-userinfo", userinfo.as_str()),
        ("profile-update-interval", "24"),
        ("content-disposition", "attachment;filename*=UTF-8''Panel%20of%20ours"),
        ("content-type", "text/yaml; charset=utf-8"),
        ("cache-control", "private, no-store"),
    ] {
        assert_eq!(answer.header(name), Some(value), "{name}");
    }
    assert_eq!(answer.header("profile-web-page-url"), None);
    let list = proxies(&answer.text());
    // The second node has the address and the port of the first: it is the same one.
    assert_eq!(names(&list), ["One"]);
    assert_eq!(list[0]["uuid"], json!(key.uuid));
    assert!(get("clash").await.header("profile-web-page-url").is_some());
    // Every rule of the template that comes with the panel leads to a group of the profile.
    let profile: Value = serde_yaml_ng::from_str(&answer.text()).unwrap();
    let groups = names(profile["proxy-groups"].as_array().unwrap());
    assert!(groups.len() >= 2, "{groups:?}");
    let rules = profile["rules"].as_array().unwrap();
    for rule in rules.iter().map(|rule| rule.as_str().unwrap()) {
        let parts: Vec<&str> = rule.split(',').filter(|part| *part != "no-resolve").collect();
        let target = parts.last().unwrap();
        assert!(
            groups.contains(target) || ["DIRECT", "REJECT"].contains(target),
            "{rule}"
        );
    }

    // The nodes that only say what is left: first the traffic, then the days, then the end.
    settings::set("show_info_to_server_enable", "1").await?;
    let text = get("mihomo").await.text();
    let list = proxies(&text);
    let names = names(&list);
    assert_eq!(names[0], "ترافیک：95 GB");
    assert!(names[1].starts_with("روزهای باقی‌مانده تا بازنشانی بعدی："), "{names:?}");
    assert!(names[2].starts_with("تاریخ：14"), "{names:?}");
    assert_eq!(names[3..], ["One"]);
    assert_eq!(list[0]["server"], "node.example.org");
    Ok(())
}

#[laravel::test]
async fn the_panels_own_app_gets_the_nodes_it_knows(app: Application) -> laravel::Result<()> {
    let mut vless = a_node("Vless");
    vless["type"] = json!("vless");
    let (user, _, link) = customer(&[a_node("One"), vless]).await?;
    let link = link.replace("/subscribe?", "/app/getConfig?");
    let answer = app.get(&link).await;
    answer.assert_ok().assert_header("content-type", "text/yaml");
    let config: Value = serde_yaml_ng::from_str(&answer.text()).unwrap();
    assert_eq!(names(config["proxies"].as_array().unwrap()), ["One"]);
    let groups = config["proxy-groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    assert!(
        groups
            .iter()
            .all(|group| group["proxies"].as_array().unwrap().last() == Some(&json!("One")))
    );

    // An account that is over gets the app's settings and no nodes: the app is how its owner buys again.
    let mut sub = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    update!(sub { expires: 1_i64 }).await?;
    let config: Value = serde_yaml_ng::from_str(&app.get(&link).await.assert_ok().text()).unwrap();
    assert_eq!(config["proxies"], json!([]));
    app.get("/api/v1/client/app/getConfig?token=abc")
        .await
        .assert_forbidden();
    Ok(())
}
