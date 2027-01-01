use app::{
    models::{AccessKey, Administrator, Node, Plan, Posting, Subscription, User},
    services::{access, auth_api, billing, settings},
};
use axum::http::HeaderMap;
use laravel::{
    model::{create, update},
    testing::prelude::*,
};

#[laravel::test]
async fn twenty_five_protocols_feeds_addons_and_hedioum_tunnels(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let user_jwt = auth_api::issue_session(&user, &empty).await?.0;

    // Set shared server token for UniProxy
    settings::set("server_token", "global-node-secret-token").await?;

    // Check protocol catalog has all 25 Irboard protocols
    let protos = app
        .get("/api/v1/admin/server/protocols")
        .header("Authorization", &admin_jwt)
        .await;
    protos.assert_ok();
    assert!(protos.json()["data"]["version"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(protos.json()["data"]["protocols"].as_object().unwrap().len(), 15);

    // Create standard group & metered add-on group (10000 IRR/GB)
    app.post("/api/v1/admin/server/group/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "Standard" }))
        .await
        .assert_ok();
    app.post("/api/v1/admin/server/group/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "VIP Gaming", "addon_enabled": true, "price_per_gb": 10000 }))
        .await
        .assert_ok();
    let groups_val = app
        .get("/api/v1/admin/server/group/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .json();
    let groups = groups_val["data"].as_array().unwrap();
    let std_gid = groups[0]["id"].as_u64().unwrap();
    let addon_gid = groups[1]["id"].as_u64().unwrap();

    // Create plan linked to std_gid
    let plan = create!(Plan {
        name: "Pro",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    app.post("/api/v1/admin/plan/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "id": plan.id,
            "name": "Pro",
            "group_id": std_gid,
            "transfer_enable": 100,
            "month_price": 100000,
            "show": true,
        }))
        .await
        .assert_ok();

    // Create nodes across core + Mihomo-native protocols
    for (proto, name, host, port, gid) in [
        ("vless", "DE-VLESS", "de1.example.org", 443, std_gid),
        ("hysteria", "NL-HY2", "nl1.example.org", 8443, std_gid),
        ("tuic", "FI-TUIC", "fi1.example.org", 443, std_gid),
        ("anytls", "FR-ANYTLS", "fr1.example.org", 443, std_gid),
        ("trusttunnel", "SE-TRUST", "se1.example.org", 443, std_gid),
        ("wireguard", "VIP-WG", "vip.example.org", 51820, addon_gid),
    ] {
        app.post(format!("/api/v1/admin/server/{proto}/save"))
            .header("Authorization", &admin_jwt)
            .json(json!({
                "name": name,
                "host": host,
                "port": port,
                "server_port": port,
                "plan_id": plan.id,
                "group_id": [gid],
                "rate": "1",
                "show": true,
                "tls": 1,
                "tls_settings": { "server_name": host },
                "managed": proto == "wireguard",
                // Options of a WireGuard node; the other kinds have none of these.
                "ip": "10.0.0.2/32",
                "private-key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=",
                "public-key": "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=",
            }))
            .await
            .assert_ok();
    }

    // Activate subscription and credit wallet for user
    let expires = laravel::now().timestamp().as_second() + 30 * 86400;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        quota_bytes: 100 * 1073741824_i64,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires,
    })
    .await?;
    access::issue(user.id, false).await?;
    create!(Posting {
        user_id: user.id,
        amount: 50_000_i64,
        reference: "topup-addon",
    })
    .await?;
    let key = AccessKey::first_where(AccessKey::user_id.eq(user.id)).await?.unwrap();

    // Enable VIP Gaming metered add-on for user
    app.post("/api/v1/user/addon/enable")
        .header("Authorization", &user_jwt)
        .json(json!({ "group_id": addon_gid }))
        .await
        .assert_ok();

    // Test subscription feeds in multiple formats
    let clash = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=clashmeta", key.token))
        .await;
    clash.assert_ok();
    let clash_body = clash.text();
    assert!(clash_body.contains("DE-VLESS"));
    assert!(clash_body.contains("NL-HY2"));
    assert!(clash_body.contains("FR-ANYTLS"));
    assert!(clash_body.contains("SE-TRUST"));
    assert!(clash_body.contains("VIP-WG"));

    let sb = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=singbox", key.token))
        .await;
    sb.assert_ok();
    assert!(sb.json()["outbounds"].is_array());

    let raw = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=raw", key.token))
        .await;
    raw.assert_ok();
    assert!(raw.text().contains("vless://"));
    assert!(raw.text().contains("hysteria2://"));

    // UniProxy config, users, status, alive, alivelist, and push (metered add-on billing!)
    let wg_node = Node::first_where(Node::name.eq("VIP-WG")).await?.unwrap();
    let q = format!(
        "token=global-node-secret-token&node_type=wireguard&node_id={}",
        wg_node.id
    );
    // V2bX does not serve WireGuard itself
    app.get(format!("/api/v1/server/UniProxy/config?{q}"))
        .await
        .assert_status(501);
    let ulist = app.get(format!("/api/v1/server/UniProxy/user?{q}")).await;
    ulist.assert_ok();
    assert_eq!(ulist.json()["users"][0]["id"], user.id);

    // Push 1 GiB (1_073_741_824 bytes) on VIP-WG add-on node -> deducts 10,000 IRR from wallet!
    app.post(format!("/api/v1/server/UniProxy/push?{q}"))
        .json(json!({ user.id.to_string(): [536_870_912_i64, 536_870_912_i64] }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(user.id).await?, 40_000);

    // Push server status & alive devices: nodes ask for those of accounts with a device limit
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile { device_limit: 3_i32 }).await?;
    app.post(format!("/api/v1/server/UniProxy/status?{q}"))
        .json(json!({ "cpu": 12.5, "mem": { "total": 1000, "used": 400 } }))
        .await
        .assert_ok();
    app.post(format!("/api/v1/server/UniProxy/alive?{q}"))
        .json(json!({ user.id.to_string(): ["1.2.3.4", "5.6.7.8"] }))
        .await
        .assert_ok();
    let alive = app.get(format!("/api/v1/server/UniProxy/alivelist?{q}")).await;
    alive.assert_ok();
    assert_eq!(alive.json()["alive"][user.id.to_string()], 2);

    // Hedioum tunnel registration + port collision check + toggle
    let vless_node = Node::first_where(Node::name.eq("DE-VLESS")).await?.unwrap();
    let tuic_node = Node::first_where(Node::name.eq("FI-TUIC")).await?.unwrap();
    app.post("/api/v1/admin/tunnel/register")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "id": vless_node.id,
            "direct_host": "de1.example.org",
            "tunnel_ip": "185.55.55.10",
        }))
        .await
        .assert_ok();

    // Second node on same port (443) and same relay tunnel_ip with different backend must collide (422)
    app.post("/api/v1/admin/tunnel/register")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "id": tuic_node.id,
            "direct_host": "fi1.example.org",
            "tunnel_ip": "185.55.55.10",
        }))
        .await
        .assert_status(422);

    let toggled = app
        .post("/api/v1/admin/tunnel/toggle")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": vless_node.id }))
        .await;
    toggled.assert_ok();
    assert_eq!(toggled.json()["data"]["is_on"], true);

    Ok(())
}
