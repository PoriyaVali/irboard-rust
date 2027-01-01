use app::{
    models::{
        AccessKey, Administrator, CardPayment, KnowledgeArticle, Node, Payment, ServerGroup, Subscription, Ticket,
        TicketMessage, User,
    },
    services::{auth_api, settings},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{hash, model::create, storage, testing::prelude::*};

async fn make_user(name: &str, email: &str, is_admin: bool) -> laravel::Result<(User, String, AccessKey)> {
    let pw = hash::make("SecretPass123!").await?;
    let user = create!(User {
        name,
        email,
        password: &pw,
    })
    .await?;
    auth_api::ensure_profile(user.id).await?;
    if is_admin {
        create!(Administrator { user_id: user.id }).await?;
    }
    let key = auth_api::ensure_access_key(user.id).await?;
    let (jwt, _k, _created) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
    Ok((user, jwt, key))
}

#[laravel::test]
async fn all_node_protocols_uniproxy_v2node_subs_and_security(app: Application) -> laravel::Result<()> {
    let (_admin, admin_jwt, _ak) = make_user("NodeAdmin", "node-admin@example.com", true).await?;
    let (user, user_jwt, user_key) = make_user("NodeUser", "node-user@example.com", false).await?;
    settings::set("server_token", "node-parity-token").await?;

    // 1. Mihomo protocol catalog
    let catalog = app
        .get("/api/v1/admin/server/protocols")
        .header("Authorization", &admin_jwt)
        .await;
    catalog.assert_ok();
    let cat_data = &catalog.json()["data"];
    assert!(cat_data["version"].as_str().is_some_and(|s| !s.is_empty()));
    let protos = cat_data["protocols"].as_object().expect("protocols object");
    assert_eq!(protos.len(), 15);
    for key in [
        "ssr",
        "socks5",
        "http",
        "snell",
        "wireguard",
        "shadowquic",
        "gostrelay",
        "ssh",
        "mieru",
        "sudoku",
        "masque",
        "openvpn",
        "tailscale",
        "zerotier",
        "easytier",
    ] {
        assert!(protos.contains_key(key), "missing mihomo protocol {key}");
    }

    // Create group & plan
    let grp_res = app
        .post("/api/v1/admin/server/group/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "ParityGroup" }))
        .await;
    grp_res.assert_ok();
    let groups_val = app
        .get("/api/v1/admin/server/group/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .json();
    let gid = groups_val["data"][0]["id"].as_u64().unwrap();

    let plan_res = app
        .post("/api/v1/admin/plan/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "پلن آزمایشی فارسی با نام نسبتاً طولانی برای تست طول کاراکتر",
            "transfer_enable": 100,
            "month_price": 150000,
            "month_price_usd": 2.5,
            "group_id": gid,
            "show": 1,
        }))
        .await;
    plan_res.assert_ok();
    let plan_id = plan_res.json()["data"].as_u64().unwrap();

    // Activate subscription for user
    let expires = laravel::now().timestamp().as_second() + 30 * 86400;
    create!(Subscription {
        user_id: user.id,
        plan_id,
        quota_bytes: 100 * 1_073_741_824_i64,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires,
    })
    .await?;

    // 2. Create VMess (camelCase tlsSettings/networkSettings)
    let vmess = app
        .post("/api/v1/admin/server/vmess/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "VMess-DE",
            "host": "vmess.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "network": "ws",
            "tls": 1,
            "tlsSettings": { "serverName": "vmess.example.org", "allowInsecure": true },
            "networkSettings": { "path": "/ws", "headers": { "Host": "vmess.example.org" } },
            "show": 1,
        }))
        .await;
    vmess.assert_ok();
    let vmess_id = vmess.json()["id"].as_u64().unwrap();

    // 3. Create VLESS with REALITY auto-keygen & hidden show=0 for UniProxy auth test
    let vless = app
        .post("/api/v1/admin/server/vless/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "VLESS-REALITY",
            "host": "vless.example.org",
            "port": 443,
            "server_port": "8443",
            "group_id": [gid],
            "network": "tcp",
            "tls": 2,
            "flow": "xtls-rprx-vision",
            "tls_settings": { "dest": "www.example.com:443", "server_name": "www.example.com" },
            "show": 0,
        }))
        .await;
    vless.assert_ok();
    let vless_id = vless.json()["id"].as_u64().unwrap();

    // 4. Create Trojan
    let trojan = app
        .post("/api/v1/admin/server/trojan/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "Trojan-NL",
            "host": "trojan.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "server_name": "cdn.example.org",
            "allow_insecure": 1,
            "show": 1,
        }))
        .await;
    trojan.assert_ok();

    // 5. Create SS-2022
    let ss = app
        .post("/api/v1/admin/server/shadowsocks/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "SS2022-FI",
            "host": "ss.example.org",
            "port": 9443,
            "server_port": 9443,
            "group_id": [gid],
            "cipher": "2022-blake3-aes-128-gcm",
            "show": 1,
        }))
        .await;
    ss.assert_ok();
    let ss_id = ss.json()["id"].as_u64().unwrap();

    // 6. Create Hysteria v2 with port range & obfs
    let hy2 = app
        .post("/api/v1/admin/server/hysteria/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "HY2-AT",
            "host": "hy2.example.org",
            "port": "20000-20010",
            "server_port": 443,
            "group_id": [gid],
            "version": 2,
            "obfs": "salamander",
            "obfs_password": "secret obfs!",
            "ignore_client_bandwidth": true,
            "show": 1,
        }))
        .await;
    hy2.assert_ok();
    let hy2_id = hy2.json()["id"].as_u64().unwrap();

    // 7. Create TUIC
    let tuic = app
        .post("/api/v1/admin/server/tuic/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "TUIC-CH",
            "host": "tuic.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "congestion_control": "bbr",
            "udp_relay_mode": "quic",
            "zero_rtt_handshake": true,
            "disable_sni": false,
            "show": 1,
        }))
        .await;
    tuic.assert_ok();

    // 8. Create AnyTLS with padding_scheme string
    let anytls = app
        .post("/api/v1/admin/server/anytls/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "AnyTLS-FR",
            "host": "anytls.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "padding_scheme": "[\"stop=8\",\"0=30-30\"]",
            "show": 1,
        }))
        .await;
    anytls.assert_ok();
    let anytls_id = anytls.json()["id"].as_u64().unwrap();

    // 9. Create V2node
    let v2node = app
        .post("/api/v1/admin/server/v2node/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "V2node-SE",
            "host": "v2node.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "protocol": "vless",
            "tls": 2,
            "tls_settings": { "dest": "www.example.com:443", "server_name": "www.example.com" },
            "show": 1,
        }))
        .await;
    v2node.assert_ok();
    let v2node_id = v2node.json()["id"].as_u64().unwrap();

    // 10. Create MDNS
    let mdns = app
        .post("/api/v1/admin/server/mdns/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "MDNS-IR",
            "host": "ns1.example.org",
            "port": 53,
            "server_port": 53,
            "group_id": [gid],
            "domain": ["a.example.org", "b.example.org"],
            "show": 1,
        }))
        .await;
    mdns.assert_ok();

    // 11. Create TrustTunnel
    let tt = app
        .post("/api/v1/admin/server/trusttunnel/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "TT-UK",
            "host": "tt.example.org",
            "port": 443,
            "server_port": 443,
            "group_id": [gid],
            "hostname": "tt.example.org",
            "custom_sni": "sni.example.org",
            "has_ipv6": true,
            "show": 1,
        }))
        .await;
    tt.assert_ok();

    // 12. Create Mihomo overlay node with null host
    let ts = app
        .post("/api/v1/admin/server/tailscale/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "TS-Overlay",
            "group_id": [gid],
            "auth_key": "tskey-auth-test",
            "show": 1,
        }))
        .await;
    ts.assert_ok();
    let ts_id = ts.json()["id"].as_u64().unwrap();
    assert!(ts_id > 0);

    // 13. Copy node creates hidden disabled clone
    let copy_res = app
        .post("/api/v1/admin/server/vmess/copy")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": vmess_id }))
        .await;
    copy_res.assert_ok();

    // 14. Admin getNodes includes VMess camelCase aliases & VLESS REALITY generated keys
    let nodes_res = app
        .get("/api/v1/admin/server/manage/getNodes")
        .header("Authorization", &admin_jwt)
        .await;
    nodes_res.assert_ok();
    let nodes_arr = nodes_res.json()["data"].as_array().cloned().unwrap_or_default();
    let vmess_admin = nodes_arr.iter().find(|n| n["id"].as_u64() == Some(vmess_id)).unwrap();
    assert!(vmess_admin["tlsSettings"].is_object());
    assert!(vmess_admin["networkSettings"].is_object());
    let vless_admin = nodes_arr.iter().find(|n| n["id"].as_u64() == Some(vless_id)).unwrap();
    assert!(
        vless_admin["tls_settings"]["private_key"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        vless_admin["tls_settings"]["public_key"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        vless_admin["tls_settings"]["short_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let anytls_admin = nodes_arr.iter().find(|n| n["id"].as_u64() == Some(anytls_id)).unwrap();
    assert!(anytls_admin["padding_scheme"].is_string());

    // 15. Security: user/server/fetch MUST NOT leak private_key / ech_key / protocol_settings
    let user_nodes = app
        .get("/api/v1/user/server/fetch")
        .header("Authorization", &user_jwt)
        .await;
    user_nodes.assert_ok();
    let user_nodes_text = user_nodes.text();
    assert!(!user_nodes_text.contains("private_key"));
    assert!(!user_nodes_text.contains("ech_key"));
    assert!(!user_nodes_text.contains("protocol_settings"));
    assert!(
        !user_nodes_text.contains("VLESS-REALITY"),
        "hidden show=0 node should not appear in user list"
    );

    // 16. Hidden node (show=0) MUST still authenticate with UniProxy
    let vless_cfg = app
        .get(format!(
            "/api/v1/server/UniProxy/config?node_id={vless_id}&node_type=vless&token=node-parity-token"
        ))
        .await;
    vless_cfg.assert_ok();
    assert!(vless_cfg.json().get("encryption_settings").is_some());
    let tuic_id = tuic.json()["id"].as_u64().unwrap();
    for (kind, id, keys) in [
        (
            "tuic",
            tuic_id,
            vec![
                "base_config",
                "congestion_control",
                "host",
                "server_name",
                "server_port",
                "zero_rtt_handshake",
            ],
        ),
        (
            "shadowsocks",
            ss_id,
            vec![
                "base_config",
                "cipher",
                "obfs",
                "obfs_settings",
                "server_key",
                "server_port",
            ],
        ),
        (
            "vmess",
            vmess_id,
            vec![
                "base_config",
                "host",
                "network",
                "networkSettings",
                "server_port",
                "tls",
            ],
        ),
    ] {
        let config = app
            .get(format!(
                "/api/v1/server/UniProxy/config?node_id={id}&node_type={kind}&token=node-parity-token"
            ))
            .await;
        config.assert_ok();
        let body = config.json();
        let mut actual: Vec<_> = body.as_object().unwrap().keys().map(String::as_str).collect();
        actual.sort_unstable();
        assert_eq!(actual, keys, "{kind}");
    }

    let hy2_cfg = app
        .get(format!(
            "/api/v1/server/UniProxy/config?node_id={hy2_id}&node_type=hysteria&token=node-parity-token"
        ))
        .await;
    hy2_cfg.assert_ok();
    let hy2_json = hy2_cfg.json();
    assert!(hy2_json.get("obfs-password").is_some());
    assert!(hy2_json.get("ignore_client_bandwidth").is_some());

    let anytls_cfg = app
        .get(format!(
            "/api/v1/server/UniProxy/config?node_id={anytls_id}&node_type=anytls&token=node-parity-token"
        ))
        .await;
    anytls_cfg.assert_ok();
    assert!(anytls_cfg.json()["padding_scheme"].is_array());

    // 17. V2node /api/v2/server/config
    let v2n_cfg = app
        .get(format!(
            "/api/v2/server/config?node_id={v2node_id}&node_type=v2node&token=node-parity-token"
        ))
        .await;
    v2n_cfg.assert_ok();
    assert_eq!(v2n_cfg.json()["protocol"].as_str(), Some("vless"));

    let endpoint = "/api/v2/server/config";
    for (input, message) in [
        (json!({}), "token is null"),
        (json!({"token":"bad"}), "token is error"),
        (
            json!({"token":"node-parity-token","node_id":vmess_id}),
            "server is not exist",
        ),
    ] {
        let response = app.post(endpoint).json(input).await;
        response.assert_ok();
        assert_eq!(response.json(), json!({"status":"fail","message":message}));
    }
    settings::set("server_push_interval", "1").await?;
    settings::set("server_pull_interval", "2").await?;
    let config = app
        .post(endpoint)
        .json(json!({"token":"node-parity-token","node_id":v2node_id}))
        .await;
    config.assert_ok();
    assert_eq!(config.json()["base_config"]["push_interval"], 10);
    assert_eq!(config.json()["base_config"]["pull_interval"], 5);
    assert!(config.json().get("routes").is_none());
    let tag = config.header("etag").unwrap();
    assert_eq!(tag.len(), 42);
    app.get(format!("{endpoint}?node_id={v2node_id}&token=node-parity-token"))
        .header("If-None-Match", tag.trim_matches('"'))
        .await
        .assert_status(304);
    settings::set("server_push_interval", "0").await?;
    settings::set("server_pull_interval", "-3").await?;
    let input = json!({"token":"node-parity-token","node_type":"v2ray","node_id":vmess_id});
    let config = app.post("/api/v1/server/uniProxy/config").json(input.clone()).await;
    config.assert_ok();
    assert_eq!(config.json()["base_config"]["push_interval"], 60);
    assert_eq!(config.json()["base_config"]["pull_interval"], 60);

    let path = "/api/v1/server/UniProxy/user";
    let users = app.post(path).json(input.clone()).await;
    users.assert_ok();
    let packed = app
        .post(path)
        .header("X-Response-Format", "msgpack")
        .json(input.clone())
        .await;
    packed.assert_ok();
    assert_eq!(packed.header("content-type"), Some("application/x-msgpack"));
    let decoded: serde_json::Value = rmp_serde::from_slice(packed.bytes()).unwrap();
    assert_eq!(decoded, users.json());
    // One list, in whatever form: V2bX keeps its ETag when it is sent changes.
    assert_eq!(users.header("etag"), packed.header("etag"));
    app.post(path)
        .header("X-Response-Format", "msgpack")
        .header("If-None-Match", packed.header("etag").unwrap())
        .json(input)
        .await
        .assert_status(304);

    let trojan_id = trojan.json()["id"].as_u64().unwrap();
    let vmess_config = app
        .get(format!(
            "/api/v1/server/Deepbwork/config?node_id={vmess_id}&local_port=10245&token=node-parity-token"
        ))
        .await;
    vmess_config.assert_ok();
    let inbound = &vmess_config.json()["inbounds"];
    assert_eq!(inbound[1]["port"], 10245);
    assert_eq!(inbound[0]["streamSettings"]["wsSettings"]["path"], "/ws");
    assert_eq!(inbound[0]["streamSettings"]["security"], "tls");
    let trojan_config = app
        .post("/api/v1/server/trojanTidalab/config")
        .json(json!({"node_id":trojan_id,"token":"node-parity-token","local_port":"1234"}))
        .await;
    trojan_config.assert_ok();
    assert_eq!(trojan_config.json()["ssl"]["sni"], "cdn.example.org");
    assert_eq!(trojan_config.json()["api"]["api_port"], 1234);
    for (class, id) in [
        ("deepbwork", vmess_id),
        ("TrojanTidalab", trojan_id),
        ("ShadowsocksTidalab", ss_id),
    ] {
        let base = format!("/api/v1/server/{class}");
        let params = format!("node_id={id}&token=node-parity-token");
        let response = app.get(format!("{base}/user?{params}")).await;
        response.assert_ok();
        let entry = &response.json()["data"][0];
        assert_eq!(entry["id"], user.id);
        assert!(entry.get("uuid").is_none());
        let uuid = &decoded["users"][0]["uuid"];
        assert!(uuid.is_string());
        match class {
            "deepbwork" => assert_eq!(&entry["v2ray_user"]["uuid"], uuid),
            "TrojanTidalab" => assert_eq!(&entry["trojan_user"]["password"], uuid),
            _ => assert_eq!(&entry["secret"], uuid),
        }
        let submit = app
            .post(format!("{base}/submit?{params}"))
            .json(json!([{"user_id":user.id,"u":32,"d":64}]))
            .await;
        submit.assert_ok();
        assert_eq!(submit.json(), json!({"ret":1,"msg":"ok"}));
    }
    let sub = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    assert_eq!(sub.used_bytes, 3 * 96);
    app.get(format!(
        "/api/v1/server/TrojanTidalab/user?node_id={vmess_id}&token=node-parity-token"
    ))
    .await
    .assert_status(500);

    // Unmanaged Mihomo overlay returns 501 node_unmanaged on UniProxy/config
    let unmanaged = app
        .get(format!(
            "/api/v1/server/UniProxy/config?node_id={ts_id}&node_type=tailscale&token=node-parity-token"
        ))
        .await;
    unmanaged.assert_status(501);
    assert_eq!(unmanaged.json()["code"], "node_unmanaged");

    // 18. Subscription URIs include SS-2022, Hysteria v2 obfs-password, MDNS, and TrustTunnel TLV
    let sub_raw = app
        .get(format!("/api/v1/client/subscribe?token={}", user_key.token))
        .await;
    sub_raw.assert_ok();
    let decoded = String::from_utf8(
        BASE64_STANDARD
            .decode(sub_raw.text().trim())
            .expect("valid base64 subscription"),
    )
    .unwrap();
    assert!(decoded.contains("tt://?"), "expected TrustTunnel binary TLV URI");
    assert!(decoded.contains("mdns://"), "expected MDNS URI");
    assert!(decoded.contains("obfs-password="), "expected Hysteria2 obfs-password");
    assert!(decoded.contains("ss://"), "expected SS-2022 URI");
    assert!(ss_id > 0);

    // Prevent deleting parent/group still referenced
    app.post("/api/v1/admin/server/group/drop")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": gid }))
        .await
        .assert_status(422);

    // Verify ServerGroup still exists
    assert!(ServerGroup::find(gid).await?.is_some());
    assert!(Node::find(vless_id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn umi_admin_and_user_wire_compatibility_endpoints(app: Application) -> laravel::Result<()> {
    let (admin, admin_jwt, _ak) = make_user("WireAdmin", "wire-admin@example.com", true).await?;
    let (user, user_jwt, _uk) = make_user("WireUser", "wire-user@example.com", false).await?;
    // The public key of the Stripe payment the app names, and of no other payment.
    let stripe = create!(Payment {
        uuid: "stripe-of-the-test",
        payment: "StripeCredit",
        name: "Stripe",
        icon: None::<String>,
        config_json: json!({ "stripe_pk_live": "pk_live_parity_test", "stripe_sk_live": "secret" }).to_string(),
        notify_domain: None::<String>,
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
        enable: true,
        sort: 1_i32,
    })
    .await?;

    // Monitor stats & Stripe PK POST
    app.get("/monitor/api/stats").await.assert_ok();
    app.post("/api/v1/user/comm/getStripePublicKey")
        .header("Authorization", &user_jwt)
        .json(json!({ "id": stripe.id + 1 }))
        .await
        .assert_not_found();
    let pk_post = app
        .post("/api/v1/user/comm/getStripePublicKey")
        .header("Authorization", &user_jwt)
        .json(json!({ "id": stripe.id }))
        .await;
    pk_post.assert_ok();
    assert_eq!(pk_post.json()["data"].as_str(), Some("pk_live_parity_test"));

    // Plan save with Persian name & USD price, then user/plan/fetch?id=N
    let plan_save = app
        .post("/api/v1/admin/plan/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "اشتراک ویژه یک‌ماهه بین‌المللی نامحدود سرعت بالا برای تست کامل",
            "transfer_enable": 80,
            "month_price": 200000,
            "month_price_usd": 3.0,
            "show": 1,
        }))
        .await;
    plan_save.assert_ok();
    let plan_id = plan_save.json()["data"].as_u64().unwrap();

    let plan_single = app
        .get(format!("/api/v1/user/plan/fetch?id={plan_id}"))
        .header("Authorization", &user_jwt)
        .await;
    plan_single.assert_ok();
    assert_eq!(plan_single.json()["data"]["id"].as_u64(), Some(plan_id));

    // Tailored pricing envelope (plan/custom/fetch)
    let custom_env = app
        .get("/api/v1/admin/plan/custom/fetch")
        .header("Authorization", &admin_jwt)
        .await;
    custom_env.assert_ok();
    let env_data = &custom_env.json()["data"];
    assert_eq!(env_data["capable"].as_bool(), Some(true));
    assert_eq!(env_data["settings_revision"].as_str().unwrap_or("").len(), 64);
    assert_eq!(env_data["source_revision"].as_str().unwrap_or("").len(), 64);
    assert_eq!(env_data["configuration"]["enabled"], false);
    assert_eq!(env_data["preview"], json!({ "enabled": false }));
    let candidate = &env_data["candidates"][0];
    assert_eq!(candidate["plan_id"].as_u64(), Some(plan_id));
    assert_eq!(candidate["periods"][0]["price_usd"], 3.0);
    assert_eq!(candidate["periods"][0]["price_source"], "usd");

    // Coupon generate with string value via form-urlencoded
    let coupon = app
        .post("/api/v1/admin/coupon/generate")
        .header("Authorization", &admin_jwt)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body("name=FormCoupon&type=2&value=35&started_at=1700000000&ended_at=1900000000")
        .await;
    coupon.assert_ok();
    assert_eq!(coupon.json()["data"], true);
    let coupons = app
        .get("/api/v1/admin/coupon/fetch?current=1&pageSize=10")
        .header("Authorization", &admin_jwt)
        .await;
    coupons.assert_ok();
    let coupon = &coupons.json()["data"][0];
    assert_eq!((&coupon["name"], &coupon["value"]), (&json!("FormCoupon"), &json!(35)));

    // Server route fetch returns match array
    let route_save = app
        .post("/api/v1/admin/server/route/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "remarks": "BlockAds", "action": "block", "match": ["ads.example.com"] }))
        .await;
    route_save.assert_ok();
    let routes = app
        .get("/api/v1/admin/server/route/fetch")
        .header("Authorization", &admin_jwt)
        .await;
    routes.assert_ok();
    assert!(routes.json()["data"][0]["match"].is_array());

    // User order assign + admin order/fetch (int status) + order/detail (flat fields)
    let assigned = app
        .post("/api/v1/admin/order/assign")
        .header("Authorization", &admin_jwt)
        .json(json!({ "email": user.email, "plan_id": plan_id, "period": "month_price", "mark_paid": true }))
        .await;
    assigned.assert_ok();
    let trade_no = assigned.json()["data"].as_str().unwrap().to_owned();

    let ord_list = app
        .get("/api/v1/admin/order/fetch?status=3")
        .header("Authorization", &admin_jwt)
        .await;
    ord_list.assert_ok();
    assert_eq!(ord_list.json()["data"][0]["status"].as_i64(), Some(3));

    let ord_detail = app
        .post("/api/v1/admin/order/detail")
        .header("Authorization", &admin_jwt)
        .json(json!({ "trade_no": trade_no }))
        .await;
    ord_detail.assert_ok();
    assert_eq!(ord_detail.json()["data"]["trade_no"].as_str(), Some(trade_no.as_str()));
    assert_eq!(
        ord_detail.json()["data"]["extra"]["trade_no"].as_str(),
        Some(trade_no.as_str())
    );

    // Ticket fetch returns is_me & Unix timestamps
    let t = create!(Ticket {
        user_id: user.id,
        subject: "تست تیکت",
        level: 1_i32,
        closed: false,
    })
    .await?;
    create!(TicketMessage {
        ticket_id: t.id,
        user_id: user.id,
        message: "سلام",
    })
    .await?;
    create!(TicketMessage {
        ticket_id: t.id,
        user_id: admin.id,
        message: "پاسخ مدیر",
    })
    .await?;
    let t_detail = app
        .get(format!("/api/v1/admin/ticket/fetch?id={}", t.id))
        .header("Authorization", &admin_jwt)
        .await;
    t_detail.assert_ok();
    let td = &t_detail.json()["data"];
    assert!(td["created_at"].is_i64());
    assert_eq!(td["reply_status"].as_i64(), Some(1));
    assert_eq!(td["message"][1]["is_me"].as_bool(), Some(true));

    // Knowledge article tutorial fetch
    create!(KnowledgeArticle {
        language: "fa-IR",
        category: "آموزش",
        title: "اتصال آیفون",
        body: "متن راهنما",
        sort: 1_i32,
        show: true,
    })
    .await?;
    let tut = app
        .get("/api/v1/user/tutorial/fetch?language=fa-IR")
        .header("Authorization", &user_jwt)
        .await;
    tut.assert_ok();
    assert!(tut.json()["data"]["tutorials"].is_array());

    // Stat order series returns type/date/value rows, as soon as a day has been counted
    app::services::statistics::count_days().await?;
    let st_ord = app
        .get("/api/v1/admin/stat/getOrder")
        .header("Authorization", &admin_jwt)
        .await;
    st_ord.assert_ok();
    let first_pt = &st_ord.json()["data"][0];
    assert!(first_pt["type"].is_string());
    assert!(first_pt["date"].is_string());
    assert!(first_pt["value"].is_number());

    // Card payment list (Laravel paginator) & receipt (JSON base64 image + mime)
    let png_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let receipt_path = "receipts/parity-test.png";
    storage::put(receipt_path, png_bytes.as_slice()).await?;
    let expires_at = laravel::now().timestamp().as_second() + 3600;
    let cp = create!(CardPayment {
        order_id: 1_i64,
        user_id: user.id,
        trade_no: &trade_no,
        expected_amount: 200_000_i64,
        paid_amount: None::<i64>,
        card_number: "6037991111111111",
        card_holder: "Test Holder",
        tracking_number: Some("123456"),
        tracking_fingerprint: None::<String>,
        amount_fingerprint: None::<String>,
        receipt_path: Some(receipt_path),
        receipt_file_id: None::<String>,
        status: "claimed",
        duplicate_warning: false,
        reject_reason: None::<String>,
        claimed_at: None::<i64>,
        verified_at: None::<i64>,
        verified_by: None::<i64>,
        expires_at,
        telegram_message_id: None::<i64>,
        telegram_chat_id: None::<String>,
    })
    .await?;
    let cp_list = app
        .get("/api/v1/admin/card-payment/list?page=1&per_page=10")
        .header("Authorization", &admin_jwt)
        .await;
    cp_list.assert_ok();
    assert!(cp_list.json()["data"]["data"].is_array());
    assert_eq!(cp_list.json()["data"]["current_page"].as_i64(), Some(1));

    let cp_receipt = app
        .get(format!("/api/v1/admin/card-payment/receipt?id={}", cp.id))
        .header("Authorization", &admin_jwt)
        .await;
    cp_receipt.assert_ok();
    assert_eq!(cp_receipt.json()["data"]["mime"].as_str(), Some("image/png"));
    assert_eq!(
        cp_receipt.json()["data"]["image"].as_str(),
        Some(BASE64_STANDARD.encode(png_bytes).as_str())
    );

    // Music fetch includes storage.max_file
    let music = app
        .get("/api/v1/admin/music/fetch")
        .header("Authorization", &admin_jwt)
        .await;
    music.assert_ok();
    assert!(music.json()["data"]["storage"]["max_file"].as_i64().unwrap_or(0) > 0);

    // Agent fetch includes settings/counts/waiting
    let agent = app
        .get("/api/v1/admin/agent/fetch?kind=music")
        .header("Authorization", &admin_jwt)
        .await;
    agent.assert_ok();
    assert!(agent.json()["data"]["settings"].is_object());
    assert!(agent.json()["data"]["counts"].is_object());
    assert!(agent.json()["data"]["waiting"].is_number());

    // Device identity lookup ?q= returns { accounts }
    let dev_lookup = app
        .get("/api/v1/admin/device-identity/lookup?q=nonexistent-hash")
        .header("Authorization", &admin_jwt)
        .await;
    dev_lookup.assert_ok();
    assert!(dev_lookup.json()["data"]["accounts"].is_array());

    // Bulk user ban with filter[] skips admin
    let ban_res = app
        .post("/api/v1/admin/user/ban")
        .header("Authorization", &admin_jwt)
        .json(json!({ "filter": [{ "key": "email", "condition": "=", "value": user.email }] }))
        .await;
    ban_res.assert_ok();
    assert_eq!(ban_res.json()["count"].as_u64(), Some(1));

    // User lookup for admin still not banned
    let adm_info = app
        .get(format!("/api/v1/admin/user/getUserInfoById?id={}", admin.id))
        .header("Authorization", &admin_jwt)
        .await;
    adm_info.assert_ok();
    assert_eq!(adm_info.json()["data"]["banned"], 0);

    Ok(())
}
