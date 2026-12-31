//! The profiles client apps get, beside PHP Irboard's.

use app::{
    models::{AccessKey, Plan, Subscription, User},
    services::{
        access, auth_api, node_crypto,
        profiles::sudoku,
        protocols::{self, FullNode},
        settings,
    },
};
use axum::http::HeaderMap;
use laravel::{model::create, testing::prelude::*};
use serde_json::Value;

const GIB: i64 = 1_073_741_824;

async fn plan() -> laravel::Result<Plan> {
    create!(Plan {
        name: "Profiles",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await
}

/// A customer of this plan with a token.
async fn customer(plan: &Plan) -> laravel::Result<(User, AccessKey)> {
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
    Ok((user, key))
}

async fn node(plan: &Plan, kind: &str, mut settings: Value) -> laravel::Result<FullNode> {
    settings["plan_id"] = json!(plan.id);
    protocols::save_node(kind, &settings).await
}

/// The profile a client app naming itself like this gets.
async fn profile(app: &Application, key: &AccessKey, client: &str) -> String {
    let answer = app
        .get(format!("/api/v1/client/subscribe?token={}", key.token))
        .header("User-Agent", client)
        .await;
    answer.assert_ok();
    answer.text()
}

#[laravel::test]
async fn a_sudoku_master_key_reaches_the_node_and_no_customer(app: Application) -> laravel::Result<()> {
    settings::set("server_token", "profiles-node-token").await?;
    let plan = plan().await?;
    let sudoku_node = json!({"name": "Sudoku", "host": "s.example.org", "port": 8443, "managed": true, "key": ""});
    let saved = node(&plan, "sudoku", sudoku_node).await?;
    let master = saved.protocol_settings()["key"].as_str().unwrap().to_owned();
    assert_eq!(sudoku::problem(&master), None);

    // V2bX derives the customers' keys from the master itself.
    let config = app
        .get(format!(
            "/api/v1/server/UniProxy/config?token=profiles-node-token&node_type=sudoku&node_id={}",
            saved.node.id
        ))
        .await;
    config.assert_ok();
    assert_eq!(config.json()["key"], json!(master));

    let mut keys = Vec::new();
    for _ in 0..2 {
        let (user, key) = customer(&plan).await?;
        let own = sudoku::user_key(&master, &key.uuid).unwrap();
        let clash = profile(&app, &key, "mihomo/1.19.36").await;
        assert!(clash.contains(&own), "{clash}");
        let (jwt, _, _) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
        let list = app
            .get("/api/v1/user/server/fetch")
            .header("Authorization", &jwt)
            .await
            .text();
        assert!(list.contains("s.example.org"), "{list}");
        for client in [
            "v2rayN/7",
            "Hiddify/2",
            "sing-box 1.12.0",
            "Stash/2",
            "Loon/3",
            "Surge/5",
            "",
        ] {
            assert!(!profile(&app, &key, client).await.contains(&master), "{client}");
        }
        assert!(!clash.contains(&master) && !list.contains(&master));
        assert!(!list.contains(&own[64..]));
        keys.push(own);
    }
    assert_ne!(keys[0], keys[1]);
    Ok(())
}

#[laravel::test]
async fn a_sudoku_key_belongs_to_the_mode_it_was_saved_in(app: Application) -> laravel::Result<()> {
    settings::set("server_token", "profiles-node-token").await?;
    let plan = plan().await?;
    let base = json!({"name": "Sudoku", "host": "s.example.org", "port": 8443});
    let with = |more: Value| {
        let mut settings = base.clone();
        settings
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        settings
    };
    // Not a private key; not a reduced one; an outside service without its key.
    for bad in [
        json!({"managed": true, "key": "11111111-2222-3333-4444-555555555555"}),
        json!({"managed": true, "key": "f".repeat(64)}),
        json!({"managed": false}),
    ] {
        assert!(node(&plan, "sudoku", with(bad)).await.is_err());
    }

    // A provider's key is everybody's, and no V2bX of ours serves with it.
    let provider = node_crypto::hex_lower(&[7; 64]);
    let outside = node(&plan, "sudoku", with(json!({"key": provider}))).await?;
    let (_, key) = customer(&plan).await?;
    assert!(profile(&app, &key, "mihomo/1.19.36").await.contains(&provider));
    app.get(format!(
        "/api/v1/server/UniProxy/config?token=profiles-node-token&node_type=sudoku&node_id={}",
        outside.node.id
    ))
    .await
    .assert_status(501);

    // Served by V2bX from now on: the provider's key is dropped for one of its own, which later edits keep.
    let edit = |more: Value| {
        with({
            let mut more = more;
            more["id"] = json!(outside.node.id);
            more
        })
    };
    let served = node(&plan, "sudoku", edit(json!({"managed": true, "key": provider}))).await?;
    let master = served.protocol_settings()["key"].as_str().unwrap().to_owned();
    assert_eq!(sudoku::problem(&master), None);
    let renamed = node(&plan, "sudoku", edit(json!({"padding-min": 3}))).await?;
    let settings = renamed.protocol_settings();
    assert_eq!(
        (settings["key"].as_str(), &settings["padding_min"]),
        (Some(&*master), &json!(3))
    );
    // And back outside, where the master would be published, a new key is wanted.
    assert!(
        node(&plan, "sudoku", edit(json!({"managed": false, "key": master})))
            .await
            .is_err()
    );
    let back = node(&plan, "sudoku", edit(json!({"managed": false, "key": provider}))).await?;
    assert_eq!(back.protocol_settings()["key"], json!(provider));
    Ok(())
}

#[laravel::test]
async fn customers_see_the_gateway_and_nothing_behind_it(app: Application) -> laravel::Result<()> {
    let plan = plan().await?;
    let behind = json!({
        "name": "Behind", "host": "hidden.example.org", "port": 1194, "server_port": 8443,
        "gateway_host": "edge.example.org", "username": "provider-name", "password": "provider-word",
        "ca": "provider-ca", "tls-crypt": "provider-tls-crypt", "udp": 1,
    });
    node(&plan, "openvpn", behind).await?;
    let (user, key) = customer(&plan).await?;
    let (jwt, _, _) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
    let list = app
        .get("/api/v1/user/server/fetch")
        .header("Authorization", &jwt)
        .await
        .json();
    let entry = &list["data"][0];
    assert_eq!(
        (&entry["host"], &entry["port"]),
        (&json!("edge.example.org"), &json!(8443))
    );
    let clash = profile(&app, &key, "mihomo/1.19.36").await;
    assert!(
        clash.contains("edge.example.org") && clash.contains("skip-cert-verify\":false"),
        "{clash}"
    );
    for text in [list.to_string(), clash] {
        assert!(
            !text.contains("provider-") && !text.contains("hidden.example.org"),
            "{text}"
        );
    }
    Ok(())
}
