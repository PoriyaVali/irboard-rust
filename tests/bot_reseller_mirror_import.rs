use app::{
    models::{Administrator, CardPayment, Payment, Plan, Posting, Subscription, Ticket, User, UserProfile},
    services::{auth_api, billing, platform, settings},
};
use axum::http::HeaderMap;
use laravel::{http::client, model::create, testing::prelude::*};

#[laravel::test]
async fn telegram_bot_reseller_mirror_and_legacy_php_import(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let staff = User::factory().create().await?;
    let user = User::factory().create().await?;

    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let user_jwt = auth_api::issue_session(&user, &empty).await?.0;

    // 1. Telegram Bot: link code + private-chat webhook + group-chat ignore + admin ticket reply + card approval + SSO
    let bot_token = "123456:TEST-TELEGRAM-TOKEN";
    settings::set("telegram_bot_enable", "1").await?;
    settings::set("telegram_bot_token", bot_token).await?;
    let _tg_http = client::fake().with("api.telegram.org/*", json!({ "ok": true, "result": {} }));

    // Link regular user via link code
    let link_resp = app
        .post("/api/v1/user/telegram/link")
        .header("Authorization", &user_jwt)
        .await;
    link_resp.assert_ok();
    let link_code = link_resp.json()["data"]["code"].as_str().unwrap().to_owned();

    // Group chat message must be ignored (no binding happens)
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": -10012345, "type": "supergroup" },
                "from": { "id": 70001 },
                "text": format!("/bind {link_code}")
            }
        }))
        .await
        .assert_ok();
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .and_then(|p| p.telegram_id)
            .is_none()
    );

    // Private chat binds user
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": 70001, "type": "private" },
                "from": { "id": 70001 },
                "text": format!("/bind {link_code}")
            }
        }))
        .await
        .assert_ok();
    assert_eq!(
        UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .and_then(|p| p.telegram_id),
        Some(70001)
    );

    // Telegram HMAC SSO login for bound user
    let exp = laravel::now().timestamp().as_second() + 300;
    let sig = platform::create_telegram_sso_signature(user.id, exp);
    let sso = app
        .get(format!(
            "/api/v1/guest/telegram/auth?uid={}&exp={exp}&sig={sig}",
            user.id
        ))
        .await;
    sso.assert_ok();
    assert!(sso.json()["data"]["auth_data"].is_string());

    // Bind admin telegram_id & test admin reply-to-message ticket reply + card-to-card callback approval
    let mut admin_prof = auth_api::ensure_profile(admin.id).await?;
    laravel::model::update!(admin_prof {
        telegram_id: Some(90001_i64),
    })
    .await?;
    let ticket = create!(Ticket {
        user_id: user.id,
        subject: "Help",
        level: 1_i32,
        closed: false,
    })
    .await?;
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": 90001, "type": "private" },
                "from": { "id": 90001 },
                "text": "Admin reply from Telegram",
                "reply_to_message": { "text": format!("New ticket #{}", ticket.id) }
            }
        }))
        .await
        .assert_ok();

    let plan = create!(Plan {
        name: "ResellerPlan",
        quota_gib: 50_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    let card = create!(Payment {
        uuid: "card-method",
        payment: "Card2Card",
        name: "کارت به کارت",
        config_json: r#"{"card_number":"6037991122334455","card_holder":"Irboard"}"#,
        enable: true,
        sort: 0_i32,
    })
    .await?;
    let ord = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &user_jwt)
        .json(json!({ "plan_id": plan.id, "period": "month_price" }))
        .await;
    ord.assert_ok();
    let trade_no = ord.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade_no, "method": card.id }))
        .await
        .assert_ok();
    app.post("/api/v1/user/card-payment/claim")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade_no, "claimed_amount": 100_000, "reference_code": "999888" }))
        .await
        .assert_ok();
    let cp = CardPayment::first_where(CardPayment::trade_no.eq(&trade_no))
        .await?
        .unwrap();

    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "callback_query": {
                "id": "cb-1",
                "from": { "id": 90001 },
                "message": { "chat": { "id": 90001, "type": "private" } },
                "data": format!("card_verify_full_{}", cp.id)
            }
        }))
        .await
        .assert_ok();
    assert_eq!(CardPayment::find_or_fail(cp.id).await?.status, "verified_full");

    // 2. Reseller / Staff workflow with 20% discount
    let mut staff_prof = auth_api::ensure_profile(staff.id).await?;
    laravel::model::update!(staff_prof {
        is_staff: true,
        discount: 20_i32,
    })
    .await?;
    create!(Posting {
        user_id: staff.id,
        amount: 100_000_i64,
        reference: "reseller-deposit",
    })
    .await?;
    let staff_jwt = auth_api::issue_session(&staff, &empty).await?.0;

    let sub_user_resp = app
        .post("/api/v1/staff/reseller/create-user")
        .header("Authorization", &staff_jwt)
        .json(json!({
            "name": "Customer One",
            "email": "cust1@example.com",
            "password": "CustomerPassword123",
        }))
        .await;
    sub_user_resp.assert_ok();
    let cust_id = sub_user_resp.json()["data"]["id"].as_u64().unwrap();

    // Assign 100,000 plan -> 20% discount -> charges 80,000 -> leaves 20,000!
    app.post("/api/v1/staff/reseller/assign-plan")
        .header("Authorization", &staff_jwt)
        .json(json!({ "user_id": cust_id, "plan_id": plan.id, "period": "month_price" }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(staff.id).await?, 20_000);
    assert!(
        Subscription::first_where(Subscription::user_id.eq(cust_id))
            .await?
            .is_some()
    );

    let rdash = app
        .get("/api/v1/staff/reseller/dashboard")
        .header("Authorization", &staff_jwt)
        .await;
    rdash.assert_ok();
    assert_eq!(rdash.json()["data"]["total_users"], 1);

    // 3. Iran Mirror Relay: snapshot build + cursor export + music/apps lists
    settings::set("mirror_secret", "mirror-secret-42").await?;
    let built = platform::build_mirror_snapshots().await?;
    assert!(built >= 1);

    app.get("/api/v1/mirror/export").await.assert_status(403);
    let m_exp = app
        .get("/api/v1/mirror/export?cursor=0&size=50")
        .header("X-Mirror-Secret", "mirror-secret-42")
        .await;
    m_exp.assert_ok();
    assert!(!m_exp.json()["users"].as_array().unwrap().is_empty());

    app.get("/api/v1/mirror/music")
        .header("X-Mirror-Secret", "mirror-secret-42")
        .await
        .assert_ok();
    app.get("/api/v1/mirror/apps")
        .header("X-Mirror-Secret", "mirror-secret-42")
        .await
        .assert_ok();

    // Admin overview & system status
    let stat = app
        .get("/api/v1/admin/stat/getOverride")
        .header("Authorization", &admin_jwt)
        .await;
    stat.assert_ok();
    assert!(stat.json()["data"]["total_users"].as_u64().unwrap() >= 4);

    // 4. Legacy PHP Irboard JSON -> SQLite importer preserving real PHP $2y$ bcrypt hashes!
    let legacy_bcrypt = laravel::hash::make("LegacySecret#2026")
        .await?
        .as_str()
        .replacen("$2b$", "$2y$", 1);
    let dump = json!({
        "settings": { "app_name": "Imported Irboard" },
        "plans": [{ "name": "Legacy Plan", "transfer_enable": 80, "month_price": 90000, "show": true }],
        "users": [{
            "name": "Legacy User",
            "email": "legacy@irboard.ir",
            "password": legacy_bcrypt,
            "balance": 75000,
            "is_admin": false,
            "is_staff": false,
        }],
        "notices": [{ "title": "Migrated", "content": "Welcome to Rust", "show": true }]
    });
    let report = platform::import_legacy_json(&dump, false).await?;
    assert_eq!(report["users"], 1);
    assert_eq!(report["plans"], 1);

    // Imported user can log in immediately using their legacy PHP $2y$ password!
    app.post("/api/v1/passport/auth/login")
        .json(json!({
            "email": "legacy@irboard.ir",
            "password": "LegacySecret#2026",
        }))
        .await
        .assert_ok();
    let imported_u = User::first_where(User::email.eq("legacy@irboard.ir")).await?.unwrap();
    assert_eq!(billing::balance(imported_u.id).await?, 75_000);

    Ok(())
}
