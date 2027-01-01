use app::{
    models::{Administrator, KnowledgeArticle, Node, Payment, Plan, Subscription, TunnelMap, User, UserProfile},
    services::{auth_api, mail_templates, nodes::devices, platform, protocols, renewals, settings, smtp},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{hash, model::create, testing::prelude::*};
use std::collections::BTreeMap;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn make_user(name: &str, email: &str, is_admin: bool) -> laravel::Result<(User, String)> {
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
    auth_api::ensure_access_key(user.id).await?;
    let (jwt, _key, _created) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
    Ok((user, jwt))
}

#[laravel::test]
async fn umi_user_and_admin_html_entries_and_react_fallback(app: Application) -> laravel::Result<()> {
    let (admin, _admin_jwt) = make_user("UmiAdmin", "umi-admin@example.com", true).await?;
    let (user, _user_jwt) = make_user("UmiUser", "umi-user@example.com", false).await?;

    // Default Umi User at GET /
    let home = app.get("/").await;
    home.assert_ok();
    let home_html = home.text();
    assert!(home_html.contains("window.settings"));
    assert!(home_html.contains("/theme/default/assets/umi.js"));
    assert!(home_html.contains("fa-IR"));

    // X-Inertia header delegates GET / to Inertia (returns 409 + x-inertia-location when version header is omitted)
    let inertia_home = app.get("/").header("X-Inertia", "true").await;
    assert_eq!(inertia_home.status().as_u16(), 409);
    assert!(inertia_home.header("x-inertia-location").is_some());

    // React Inertia entry remains directly accessible at /panel
    let panel = app.get("/panel").await;
    panel.assert_ok();

    // Umi Admin at GET /admin: 200 for guest & admin, 403 for non-admin web user
    let admin_guest = app.get("/admin").await;
    admin_guest.assert_ok();
    let admin_html = admin_guest.text();
    assert!(admin_html.contains("/assets/admin/umi.js"));
    assert!(admin_html.contains(r#""secure_path":"admin""#));

    app.get("/admin").acting_as(&admin).await.assert_ok();
    app.get("/admin").acting_as(&user).await.assert_status(403);

    // Custom secure_path: /admin -> 404, /secretpanel -> 200 with injected secure_path, /secretpanel/react works
    settings::set("secure_path", "secretpanel").await?;
    app.get("/admin").acting_as(&admin).await.assert_status(404);

    let custom_admin = app.get("/secretpanel").acting_as(&admin).await;
    custom_admin.assert_ok();
    let custom_html = custom_admin.text();
    assert!(custom_html.contains("/assets/admin/umi.js"));
    assert!(custom_html.contains(r#""secure_path":"secretpanel""#));

    app.get("/secretpanel/react").acting_as(&admin).await.assert_ok();
    app.get("/secretpanel/react").acting_as(&user).await.assert_status(403);

    // Switching frontend_theme to "irboard" renders React Inertia at / and /secretpanel
    settings::set("frontend_theme", "irboard").await?;
    let irboard_home = app.get("/").await;
    irboard_home.assert_ok();
    assert!(irboard_home.text().contains("Welcome"));
    assert!(!irboard_home.text().contains("/theme/default/assets/umi.js"));

    let irboard_admin = app.get("/secretpanel").acting_as(&admin).await;
    irboard_admin.assert_ok();
    assert!(!irboard_admin.text().contains("/assets/admin/umi.js"));

    // Restore defaults
    settings::set("frontend_theme", "default").await?;
    settings::set("secure_path", "admin").await?;
    Ok(())
}

#[laravel::test]
async fn umi_static_assets_and_alias_are_served(app: Application) -> laravel::Result<()> {
    let umi_js = app.get("/assets/admin/umi.js").await;
    umi_js.assert_ok();
    let umi_fa = app.get("/assets/admin/umi-fa.js").await;
    umi_fa.assert_ok();
    assert_eq!(umi_js.bytes().len(), umi_fa.bytes().len());
    assert!(
        umi_fa.header("content-type").unwrap_or("").contains("javascript"),
        "expected JS content-type for umi-fa.js"
    );

    app.get("/theme/default/assets/umi.js").await.assert_ok();
    app.get("/fonts/Sans.ttf").await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn api_compat_middleware_handles_umi_wire_format(app: Application) -> laravel::Result<()> {
    let (_admin, admin_jwt) = make_user("CompatAdmin", "compat-admin@example.com", true).await?;
    let (member, _member_jwt) = make_user("CompatMember", "compat-member@example.com", false).await?;
    let (doomed, _doomed_jwt) = make_user("Doomed", "doomed-umi@example.com", false).await?;

    // 1. Unauthenticated /api/* call without Accept header returns JSON with "message"
    let unauth = app.get("/api/v1/admin/user/fetch").await;
    unauth.assert_status(403);
    assert!(unauth.header("content-type").unwrap_or("").contains("application/json"));
    assert!(unauth.json()["message"].as_str().is_some());

    // 2. application/x-www-form-urlencoded login without Accept header
    let login = app
        .post("/api/v1/passport/auth/login")
        .header("content-type", "application/x-www-form-urlencoded")
        .body("email=compat-member%40example.com&password=SecretPass123!")
        .await;
    login.assert_ok();
    assert!(login.json()["data"]["auth_data"].as_str().is_some());

    // 3. Boolean 1/0 coercion on user/update via form-urlencoded
    let ban = app
        .post("/api/v1/admin/user/update")
        .header("Authorization", &admin_jwt)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("id={}&banned=1", member.id))
        .await;
    ban.assert_ok();
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(member.id))
            .await?
            .unwrap()
            .banned
    );

    let unban = app
        .post("/api/v1/admin/user/update")
        .header("Authorization", &admin_jwt)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(format!("id={}&banned=0", member.id))
        .await;
    unban.assert_ok();
    assert!(
        !UserProfile::first_where(UserProfile::user_id.eq(member.id))
            .await?
            .unwrap()
            .banned
    );

    // 4. PHP bracket array query filter on user/fetch
    let fetch = app
        .get("/api/v1/admin/user/fetch?filter[0][key]=email&filter[0][condition]=%3D&filter[0][value]=doomed-umi%40example.com")
        .header("Authorization", &admin_jwt)
        .await;
    fetch.assert_ok();
    let rows = fetch.json()["data"].as_array().cloned().unwrap_or_default();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["email"].as_str(), Some("doomed-umi@example.com"));

    // 5. PHP bracket array form body on user/allDel
    let del = app
        .post("/api/v1/admin/user/allDel")
        .header("Authorization", &admin_jwt)
        .header("content-type", "application/x-www-form-urlencoded")
        .body("filter[0][key]=email&filter[0][condition]=%3D&filter[0][value]=doomed-umi%40example.com")
        .await;
    del.assert_ok();
    assert!(User::find(doomed.id).await?.is_none());

    // 6. Empty-body POST on system/clearCache succeeds as {}
    let clear = app
        .post("/api/v1/admin/system/clearCache")
        .header("Authorization", &admin_jwt)
        .await;
    clear.assert_ok();
    assert_eq!(clear.json()["data"].as_bool(), Some(true));

    Ok(())
}

#[laravel::test]
async fn new_umi_backend_endpoints_work(app: Application) -> laravel::Result<()> {
    let (_admin, admin_jwt) = make_user("EndAdmin", "end-admin@example.com", true).await?;
    let (_user, user_jwt) = make_user("EndUser", "end-user@example.com", false).await?;

    // 1. server-config/status & apply literally under /api/v1/admin/server-config/* even with custom secure_path
    settings::set("secure_path", "ops-hidden").await?;
    app.get("/api/v1/admin/server-config/status")
        .header("Authorization", &user_jwt)
        .await
        .assert_status(403);

    let sc_status = app
        .get("/api/v1/admin/server-config/status")
        .header("Authorization", &admin_jwt)
        .await;
    sc_status.assert_ok();
    assert!(sc_status.json()["data"]["items"]["force_https"].is_object());

    let sc_apply = app
        .post("/api/v1/admin/server-config/apply")
        .header("Authorization", &admin_jwt)
        .json(json!({ "target": "force_https" }))
        .await;
    sc_apply.assert_ok();
    assert_eq!(
        sc_apply.json()["data"]["results"]["force_https"].as_str(),
        Some("applied")
    );
    assert_eq!(settings::get_or("force_https", "1").await?, "0");

    settings::set("secure_path", "admin").await?;

    // 2. theme/getThemes returns default and irboard, active defaults to "default"
    let themes = app
        .get("/api/v1/admin/theme/getThemes")
        .header("Authorization", &admin_jwt)
        .await;
    themes.assert_ok();
    assert_eq!(themes.json()["data"]["active"].as_str(), Some("default"));
    let tmap = themes.json()["data"]["themes"].as_object().cloned().unwrap_or_default();
    assert!(tmap.contains_key("default"));
    assert!(tmap.contains_key("irboard"));

    // 3. user/comm/getStripePublicKey & user/tutorial/fetch
    let stripe = create!(Payment {
        uuid: "stripe-of-the-test",
        payment: "StripeCredit",
        name: "Stripe",
        icon: None::<String>,
        config_json: r#"{"stripe_pk_live":"pk_test_umi_123"}"#,
        notify_domain: None::<String>,
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
        enable: true,
        sort: 1_i32,
    })
    .await?;
    let pk = app
        .get(format!("/api/v1/user/comm/getStripePublicKey?id={}", stripe.id))
        .header("Authorization", &user_jwt)
        .await;
    pk.assert_ok();
    assert_eq!(pk.json()["data"].as_str(), Some("pk_test_umi_123"));

    create!(KnowledgeArticle {
        category: "Android",
        language: "fa-IR",
        title: "راهنمای اتصال",
        body: "متن آموزش",
        sort: 1_i32,
        show: true,
    })
    .await?;
    let tut = app
        .get("/api/v1/user/tutorial/fetch?language=fa-IR")
        .header("Authorization", &user_jwt)
        .await;
    tut.assert_ok();
    let tut_rows = tut.json()["data"]["tutorials"].as_array().cloned().unwrap_or_default();
    assert!(tut_rows.iter().any(|r| r["title"].as_str() == Some("راهنمای اتصال")));

    // 4. POST /api/v1/admin/tunnel/save alias
    let plan = create!(Plan {
        name: "UmiTunnelPlan",
        quota_gib: 10_i64,
        months: 1_i32,
        price: 10_000_i64,
        enabled: true,
    })
    .await?;
    let node = create!(Node {
        plan_id: plan.id,
        name: "UmiTunnelNode",
        protocol: "vless",
        host: "edge.example.com",
        port: 443_i32,
        secret_hash: "umi-node-hash",
        enabled: true,
        seen: 0_i64,
    })
    .await?;
    let tsave = app
        .post("/api/v1/admin/tunnel/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "id": node.id,
            "direct_host": "edge.example.com",
            "tunnel_ip": "203.0.113.10"
        }))
        .await;
    tsave.assert_ok();
    assert!(TunnelMap::first_where(TunnelMap::node_id.eq(node.id)).await?.is_some());

    // 5. POST /api/v1/admin/appstore/upload-app rejects invalid non-APK payload cleanly
    let boundary = "----IrboardTestBoundary";
    let mut mp = Vec::new();
    mp.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"bad.apk\"\r\nContent-Type: application/octet-stream\r\n\r\nnot-a-real-apk\r\n--{boundary}--\r\n"
        )
        .as_bytes(),
    );
    let bad_up = app
        .post("/api/v1/admin/appstore/upload-app")
        .header("Authorization", &admin_jwt)
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(mp)
        .await;
    bad_up.assert_status(422);
    assert!(bad_up.json()["message"].as_str().is_some());

    Ok(())
}

#[laravel::test]
async fn html_mail_templates_and_multipart_smtp_work(_app: Application) -> laravel::Result<()> {
    let default_html = mail_templates::render(
        "verify",
        "default",
        "Irboard <App>",
        "https://example.com",
        "کد <script>alert(1)</script>",
        "متن\nخط دوم <b>bold</b>",
    );
    assert!(default_html.contains(r#"dir="rtl""#));
    assert!(default_html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!default_html.contains("<script>"));
    assert!(default_html.contains("خط دوم &lt;b&gt;bold&lt;/b&gt;"));
    assert!(default_html.contains("<br>"));

    let classic_html = mail_templates::render(
        "remind_expire",
        "classic",
        "Irboard",
        "https://example.com",
        "یادآوری",
        "اشتراک شما رو به پایان است.",
    );
    assert!(classic_html.contains(r#"dir="rtl""#));
    assert!(classic_html.contains("max-width:580px"));

    // Local mock SMTP server checking RFC 2046 multipart/alternative
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        reader
            .get_mut()
            .write_all(b"220 mock.local ESMTP Ready\r\n")
            .await
            .unwrap();
        let mut in_data = false;
        let mut raw = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            if in_data {
                if line == ".\r\n" {
                    in_data = false;
                    reader.get_mut().write_all(b"250 2.0.0 Ok\r\n").await.unwrap();
                } else {
                    raw.push_str(&line);
                }
                continue;
            }
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("EHLO ") {
                reader
                    .get_mut()
                    .write_all(b"250-mock.local\r\n250 AUTH PLAIN LOGIN\r\n")
                    .await
                    .unwrap();
            } else if upper.starts_with("AUTH PLAIN ") {
                reader.get_mut().write_all(b"235 Ok\r\n").await.unwrap();
            } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                reader.get_mut().write_all(b"250 Ok\r\n").await.unwrap();
            } else if upper.starts_with("DATA") {
                in_data = true;
                reader.get_mut().write_all(b"354 End data\r\n").await.unwrap();
            } else if upper.starts_with("QUIT") {
                reader.get_mut().write_all(b"221 Bye\r\n").await.unwrap();
                break;
            } else {
                reader.get_mut().write_all(b"250 Ok\r\n").await.unwrap();
            }
        }
        raw
    });

    let cfg = smtp::SmtpConfig {
        host: "127.0.0.1".to_owned(),
        port,
        username: "mailer@example.com".to_owned(),
        password: "secret".to_owned(),
        encryption: "none".to_owned(),
        from_address: "noreply@example.com".to_owned(),
        from_name: "Irboard".to_owned(),
    };
    smtp::send_mail_html(&cfg, "user@example.com", "آزمون HTML", "متن ساده", Some(&default_html))
        .await
        .expect("multipart smtp send");

    let raw = server.await.unwrap();
    assert!(raw.contains("multipart/alternative"));
    assert!(raw.contains("text/plain; charset=UTF-8"));
    assert!(raw.contains("text/html; charset=UTF-8"));
    let raw_unwrapped: String = raw.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    assert!(raw_unwrapped.contains(&BASE64_STANDARD.encode("متن ساده".as_bytes())));
    assert!(raw_unwrapped.contains(&BASE64_STANDARD.encode(default_html.as_bytes())));

    Ok(())
}

#[laravel::test]
async fn new_cli_platform_helpers_work(_app: Application) -> laravel::Result<()> {
    let (admin, _) = make_user("CliAdmin", "cli-admin@example.com", true).await?;
    let (stale, _) = make_user("Stale", "stale@example.com", false).await?;
    let (active, _) = make_user("Active", "active@example.com", false).await?;

    let plan = create!(Plan {
        name: "CLI Plan",
        quota_gib: 20_i64,
        months: 1_i32,
        price: 50_000_i64,
        enabled: true,
    })
    .await?;
    let now = laravel::now().timestamp().as_second();

    // Admin has old expiry too — must be skipped by clear_inactive_users
    create!(Subscription {
        user_id: admin.id,
        plan_id: plan.id,
        expires: now - 120 * 86_400,
        quota_bytes: 20 * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    create!(Subscription {
        user_id: stale.id,
        plan_id: plan.id,
        expires: now - 120 * 86_400,
        quota_bytes: 20 * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    create!(Subscription {
        user_id: active.id,
        plan_id: plan.id,
        expires: now + 10 * 86_400,
        quota_bytes: 20 * protocols::BYTES_PER_GB,
        used_bytes: 5 * protocols::BYTES_PER_GB,
        uploaded: 1024_i64,
    })
    .await?;

    let mut active_prof = auth_api::ensure_profile(active.id).await?;
    laravel::model::update!(active_prof {
        auto_renewal: true,
        device_count: 2_i32,
    })
    .await?;

    // 1. clear_inactive_users: dry-run then apply
    let dry = platform::clear_inactive_users(90, false).await?;
    assert_eq!(dry["eligible"].as_u64(), Some(1));
    assert_eq!(dry["deleted"].as_u64(), Some(0));
    assert!(User::find(stale.id).await?.is_some());

    let applied = platform::clear_inactive_users(90, true).await?;
    assert_eq!(applied["deleted"].as_u64(), Some(1));
    assert!(User::find(stale.id).await?.is_none());
    assert!(User::find(admin.id).await?.is_some());
    assert!(User::find(active.id).await?.is_some());

    // 2. reset_user_account: resets traffic and rotates secret
    let old_key = auth_api::ensure_access_key(active.id).await?;
    let reset = platform::reset_user_account("active@example.com", true, true).await?;
    assert_eq!(reset["traffic_reset"].as_bool(), Some(true));
    assert_eq!(reset["secret_reset"].as_bool(), Some(true));
    let sub_after = Subscription::first_where(Subscription::user_id.eq(active.id))
        .await?
        .unwrap();
    assert_eq!(sub_after.used_bytes, 0);
    let new_key = auth_api::ensure_access_key(active.id).await?;
    assert_ne!(old_key.uuid, new_key.uuid);

    // 3. renewals::health
    let health = renewals::health().await?;
    assert!(health["opted_in"].as_u64().unwrap_or(0) >= 1);

    // 4. What the nodes see of the accounts is noted for the day, not how many apps are registered.
    assert_eq!(devices::sample().await?, 0);
    let node = protocols::save_node("vless", &json!({"name": "V", "host": "v.example.org", "port": 443})).await?;
    let seen = BTreeMap::from([(active.id, vec!["192.0.2.1_v".to_owned()])]);
    devices::record(node.node.id, &seen).await?;
    assert_eq!(devices::sample().await?, 1);

    Ok(())
}
