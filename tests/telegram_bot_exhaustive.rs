use app::{
    models::{
        Administrator, BotChannel, BotText, CardPayment, Coupon, Giftcard, InviteCode, Node, Order, OrderExtra,
        Payment, Plan, PlanExtra, Posting, Subscription, TelegramBotState, TelegramLinkCode, Ticket, TicketMessage,
        User, UserProfile,
    },
    services::{access, auth_api, billing, commerce, platform, protocols, settings},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{http::client, model::create, storage, testing::prelude::*};
use serde_json::Value;

const BOT_TOKEN: &str = "123456:EXHAUSTIVE-TELEGRAM-TOKEN";
const SAMPLE_PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

fn msg_update(chat_id: i64, text: &str) -> Value {
    json!({
        "message": {
            "message_id": 101,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": chat_id },
            "text": text
        }
    })
}

fn photo_update(chat_id: i64, file_id: &str, caption: Option<&str>) -> Value {
    let mut msg = json!({
        "message_id": 102,
        "chat": { "id": chat_id, "type": "private" },
        "from": { "id": chat_id },
        "photo": [
            { "file_id": "small_fid", "width": 90, "height": 90 },
            { "file_id": file_id, "width": 1280, "height": 720 }
        ]
    });
    if let Some(c) = caption {
        msg["caption"] = json!(c);
    }
    json!({ "message": msg })
}

fn cb_update(chat_id: i64, cb_id: &str, msg_id: i64, data: &str) -> Value {
    json!({
        "callback_query": {
            "id": cb_id,
            "from": { "id": chat_id },
            "message": { "message_id": msg_id, "chat": { "id": chat_id, "type": "private" } },
            "data": data
        }
    })
}

async fn setup_bot() -> laravel::Result<()> {
    settings::set("telegram_bot_enable", "1").await?;
    settings::set("telegram_bot_token", BOT_TOKEN).await?;
    settings::set("app_url", "https://panel.example.org").await?;
    Ok(())
}

#[laravel::test]
async fn telegram_webhook_setup_auth_guards_and_join_requests(app: Application) -> laravel::Result<()> {
    setup_bot().await?;
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let active_user = User::factory().create().await?;
    let banned_user = User::factory().create().await?;
    let expired_user = User::factory().create().await?;

    let mut active_prof = auth_api::ensure_profile(active_user.id).await?;
    laravel::model::update!(active_prof {
        telegram_id: Some(71001_i64)
    })
    .await?;
    let mut banned_prof = auth_api::ensure_profile(banned_user.id).await?;
    laravel::model::update!(banned_prof {
        telegram_id: Some(71002_i64),
        banned: true,
    })
    .await?;
    let mut expired_prof = auth_api::ensure_profile(expired_user.id).await?;
    laravel::model::update!(expired_prof {
        telegram_id: Some(71003_i64)
    })
    .await?;

    let plan = create!(Plan {
        name: "JoinPlan",
        quota_gib: 10_i64,
        months: 1_i32,
        price: 50_000_i64,
        enabled: true,
    })
    .await?;
    let now = laravel::now().timestamp().as_second();
    create!(Subscription {
        user_id: active_user.id,
        plan_id: plan.id,
        quota_bytes: 10 * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires: now + 86_400,
    })
    .await?;
    create!(Subscription {
        user_id: expired_user.id,
        plan_id: plan.id,
        quota_bytes: 10 * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires: now - 3600,
    })
    .await?;

    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;
    let fake = client::fake()
        .with(
            "api.telegram.org/*/getMe*",
            json!({ "ok": true, "result": { "id": 999, "is_bot": true, "username": "IrboardExhaustiveBot" } }),
        )
        .with(
            "api.telegram.org/*/setMyCommands*",
            json!({ "ok": true, "result": true }),
        )
        .with("api.telegram.org/*/setWebhook*", json!({ "ok": true, "result": true }))
        .with(
            "api.telegram.org/*/approveChatJoinRequest*",
            json!({ "ok": true, "result": true }),
        )
        .with(
            "api.telegram.org/*/declineChatJoinRequest*",
            json!({ "ok": true, "result": true }),
        )
        .with(
            "api.telegram.org/*",
            json!({ "ok": true, "result": { "message_id": 10 } }),
        );

    // 1. Admin setTelegramWebhook calls getMe + setMyCommands + setWebhook (with secret_token & access_token)
    let setup_resp = app
        .post("/api/v1/admin/config/setTelegramWebhook")
        .header("Authorization", &admin_jwt)
        .json(json!({ "telegram_bot_token": BOT_TOKEN }))
        .await;
    setup_resp.assert_ok();
    assert_eq!(setup_resp.json()["data"], true);
    assert_eq!(setup_resp.json()["username"], "IrboardExhaustiveBot");
    assert_eq!(
        settings::get_or("telegram_bot_username", "").await?,
        "IrboardExhaustiveBot"
    );
    let expected_sha = access::hash(BOT_TOKEN);
    fake.assert_sent(|r| r.url().contains("/getMe"));
    fake.assert_sent(|r| r.url().contains("/setMyCommands"));
    fake.assert_sent(|r| {
        r.url().contains("/setWebhook")
            && r.data()["secret_token"] == expected_sha
            && r.data()["url"]
                .as_str()
                .is_some_and(|u| u.contains(&format!("access_token={expected_sha}")))
    });

    // 2. Webhook rejects missing/wrong secret (403)
    app.post("/api/v1/guest/telegram/webhook")
        .json(msg_update(71001, "/menu"))
        .await
        .assert_status(403);
    app.post("/api/v1/guest/telegram/webhook?access_token=bad-token")
        .json(msg_update(71001, "/menu"))
        .await
        .assert_status(403);

    // 3. Accepts query access_token (sha) and header secret
    app.post(format!("/api/v1/guest/telegram/webhook?access_token={expected_sha}"))
        .json(msg_update(71001, "/menu"))
        .await
        .assert_ok();
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(msg_update(71001, "/traffic"))
        .await
        .assert_ok();

    // 4. Ignores group chats
    let grp = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(json!({
            "message": {
                "chat": { "id": -100999, "type": "supergroup" },
                "from": { "id": 71001 },
                "text": "/menu"
            }
        }))
        .await;
    grp.assert_ok();
    assert_eq!(grp.json()["ignored"], true);

    // 5. Blocks banned users on both message and callback
    let ban_msg = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(msg_update(71002, "/buy"))
        .await;
    ban_msg.assert_ok();
    assert_eq!(ban_msg.json()["banned"], true);
    let ban_cb = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(cb_update(71002, "cb-ban", 1, "tg_buy"))
        .await;
    ban_cb.assert_ok();
    assert_eq!(ban_cb.json()["banned"], true);
    fake.assert_sent(|r| r.url().contains("/answerCallbackQuery") && r.data()["callback_query_id"] == "cb-ban");

    // 6. chat_join_request: approves active subscriber, declines expired/unbound
    let jr_ok = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(json!({
            "chat_join_request": { "chat": { "id": -100555 }, "from": { "id": 71001 } }
        }))
        .await;
    jr_ok.assert_ok();
    assert_eq!(jr_ok.json()["join_request"], "approved");

    let jr_exp = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(json!({
            "chat_join_request": { "chat": { "id": -100555 }, "from": { "id": 71003 } }
        }))
        .await;
    jr_exp.assert_ok();
    assert_eq!(jr_exp.json()["join_request"], "declined");

    let jr_unk = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT_TOKEN)
        .json(json!({
            "chat_join_request": { "chat": { "id": -100555 }, "from": { "id": 79999 } }
        }))
        .await;
    jr_unk.assert_ok();
    assert_eq!(jr_unk.json()["join_request"], "declined");

    fake.assert_sent(|r| r.url().contains("/approveChatJoinRequest") && r.data()["user_id"] == 71001);
    fake.assert_sent(|r| r.url().contains("/declineChatJoinRequest") && r.data()["user_id"] == 71003);
    fake.assert_sent(|r| r.url().contains("/declineChatJoinRequest") && r.data()["user_id"] == 79999);

    // 7. setWebhook reports failure when Telegram returns {"ok": false}
    let _fail_fake = client::fake().with(
        "api.telegram.org/*/setWebhook*",
        json!({ "ok": false, "description": "Bad webhook URL" }),
    );
    let fail_resp = platform::setup_telegram_webhook(BOT_TOKEN).await?;
    assert_eq!(fail_resp["ok"], false);
    assert_eq!(fail_resp["description"], "Bad webhook URL");

    Ok(())
}

#[laravel::test]
async fn telegram_binding_sso_force_join_trial_and_smartbot(app: Application) -> laravel::Result<()> {
    setup_bot().await?;
    settings::set("telegram_bot_username", "IrboardTestBot").await?;
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let mut admin_prof = auth_api::ensure_profile(admin.id).await?;
    laravel::model::update!(admin_prof {
        telegram_id: Some(72000_i64)
    })
    .await?;

    let u1 = User::factory().create().await?;
    let u2 = User::factory().create().await?;
    let u1_jwt = auth_api::issue_session(&u1, &HeaderMap::new()).await?.0;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    // Trial plan
    let trial_plan = create!(Plan {
        name: "Trial1G",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: true,
    })
    .await?;
    settings::set("try_out_plan_id", trial_plan.id.to_string()).await?;
    settings::set("try_out_hour", "24").await?;
    settings::set("test_limit", "1").await?;

    // SmartBot BotText guide
    create!(BotText {
        platform: "android",
        title: "راهنمای اندروید",
        body: "برنامه v2rayNG را نصب کنید.",
        image_url: Some("https://cdn.example.org/android.png".to_owned()),
        file_id: None::<String>,
        download_url: Some("https://cdn.example.org/app.apk".to_owned()),
    })
    .await?;

    // 1. Force-join channel blocks non-member, allows member, bypasses admin
    let fake_left = client::fake()
        .with(
            "api.telegram.org/*/getChatMember*",
            json!({ "ok": true, "result": { "status": "left" } }),
        )
        .with(
            "api.telegram.org/*",
            json!({ "ok": true, "result": { "message_id": 1 } }),
        );

    let ch_resp = app
        .post("/api/v1/admin/botChannel/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "chat_id": "@irboard_channel",
            "title": "کانال ایربورد",
            "invite_link": "https://t.me/irboard_channel",
            "enabled": true,
        }))
        .await;
    ch_resp.assert_ok();
    let ch_id = ch_resp.json()["data"]["id"].as_u64().unwrap();

    // Non-member blocked on /buy
    let blocked = platform::handle_telegram_webhook(&msg_update(72001, "/buy")).await?;
    assert_eq!(blocked["force_join"], true);
    // Admin bypasses force-join
    let adm_ok = platform::handle_telegram_webhook(&msg_update(72000, "/admin stats")).await?;
    assert!(adm_ok["reply"].as_str().unwrap().contains("پنل مدیریت"));
    // Bind allowed even before joining channel
    let code1 = platform::issue_telegram_link_code(u1.id).await?;
    let bind_res = platform::handle_telegram_webhook(&msg_update(72001, &format!("/start bind_{code1}"))).await?;
    assert!(bind_res["reply"].as_str().unwrap().contains("متصل"));
    drop(fake_left);

    // Expired link code rejected
    let exp_hash = access::hash("EXPIRED12345");
    create!(TelegramLinkCode {
        user_id: u2.id,
        code_hash: &exp_hash,
        expires_at: laravel::now().timestamp().as_second() - 60,
        used_at: None::<i64>,
    })
    .await?;
    let fake_ok = client::fake()
        .with(
            "api.telegram.org/*/getChatMember*",
            json!({ "ok": true, "result": { "status": "member" } }),
        )
        .with(
            "api.telegram.org/*",
            json!({ "ok": true, "result": { "message_id": 22 } }),
        );
    let exp_res = platform::handle_telegram_webhook(&msg_update(72002, "/bind EXPIRED12345")).await?;
    assert!(exp_res["reply"].as_str().unwrap().contains("منقضی"));
    // Reused code rejected
    let reused = platform::handle_telegram_webhook(&msg_update(72002, &format!("/bind {code1}"))).await?;
    assert!(reused["reply"].as_str().unwrap().contains("نامعتبر"));
    // Conflict binding u2's code onto already-bound telegram_id 72001
    let code2 = platform::issue_telegram_link_code(u2.id).await?;
    let conflict = platform::handle_telegram_webhook(&msg_update(72001, &format!("/bind {code2}"))).await?;
    assert!(conflict["reply"].as_str().unwrap().contains("قبلاً"));
    // Check channels callback succeeds for member
    let check_cb = platform::handle_telegram_webhook(&cb_update(72001, "cb-ch", 5, "tg_check_channels")).await?;
    assert!(check_cb["reply"].as_str().unwrap().contains("تأیید"));

    // Clean channel for rest of test
    BotChannel::query().filter(BotChannel::id.eq(ch_id)).delete().await?;

    // 2. Bot info & SSO URL in /menu + JSON & 302 redirect SSO modes
    let bot_info = app
        .get("/api/v1/user/telegram/getBotInfo")
        .header("Authorization", &u1_jwt)
        .await;
    bot_info.assert_ok();
    assert_eq!(bot_info.json()["data"]["username"], "IrboardTestBot");

    platform::handle_telegram_webhook(&msg_update(72001, "/menu")).await?;
    fake_ok.assert_sent(|r| {
        r.url().contains("/sendMessage")
            && r.data()["reply_markup"]["inline_keyboard"]
                .to_string()
                .contains("/api/v1/guest/telegram/auth?uid=")
    });

    let exp = laravel::now().timestamp().as_second() + 300;
    let sig = platform::create_telegram_sso_signature(u1.id, exp);
    let sso_json = app
        .get(format!("/api/v1/guest/telegram/auth?uid={}&exp={exp}&sig={sig}", u1.id))
        .await;
    sso_json.assert_ok();
    assert!(sso_json.json()["data"]["auth_data"].is_string());

    let sso_redir = app
        .get(format!(
            "/api/v1/guest/telegram/auth?uid={}&exp={exp}&sig={sig}&redirect=dashboard",
            u1.id
        ))
        .await;
    sso_redir.assert_status(302);
    let loc = sso_redir.header("location").unwrap_or("").to_owned();
    assert!(loc.contains("auth_data=") && loc.ends_with("#/dashboard"));

    // Expired/tampered SSO rejected
    app.get(format!(
        "/api/v1/guest/telegram/auth?uid={}&exp={}&sig={sig}",
        u1.id,
        exp - 1000
    ))
    .await
    .assert_status(403);
    app.get(format!("/api/v1/guest/telegram/auth?uid={}&exp={exp}&sig=wrong", u1.id))
        .await
        .assert_status(403);

    // 3. Trial activation (once only; admin rejected)
    let tr1 = platform::handle_telegram_webhook(&cb_update(72001, "cb-tr1", 6, "tg_trial")).await?;
    assert!(tr1["reply"].as_str().unwrap().contains("با موفقیت فعال شد"));
    let tr2 = platform::handle_telegram_webhook(&msg_update(72001, "/trial")).await?;
    assert!(tr2["reply"].as_str().unwrap().contains("جدید"));
    let tr_adm = platform::handle_telegram_webhook(&msg_update(72000, "/trial")).await?;
    assert!(tr_adm["reply"].as_str().unwrap().contains("جدید"));

    // 4. SmartBot /help and tg_help_android (photo sent, credentials shown for user & hidden for admin)
    platform::handle_telegram_webhook(&msg_update(72001, "/help")).await?;
    let help_user = platform::handle_telegram_webhook(&cb_update(72001, "cb-hu", 7, "tg_help_android")).await?;
    assert!(help_user["reply"].as_str().unwrap().contains("v2rayNG"));
    assert!(help_user["reply"].as_str().unwrap().contains("لینک اشتراک"));
    fake_ok
        .assert_sent(|r| r.url().contains("/sendPhoto") && r.data()["photo"] == "https://cdn.example.org/android.png");
    let help_adm = platform::handle_telegram_webhook(&cb_update(72000, "cb-ha", 8, "tg_help_android")).await?;
    assert!(!help_adm["reply"].as_str().unwrap().contains("لینک اشتراک"));

    // 5. /rebind by sub token & /unbind
    let u2_key = auth_api::ensure_access_key(u2.id).await?;
    let reb = platform::handle_telegram_webhook(&msg_update(72002, &format!("/rebind {}", u2_key.token))).await?;
    assert!(reb["reply"].as_str().unwrap().contains("بازمتصل"));
    let unb = platform::handle_telegram_webhook(&msg_update(72002, "/unbind")).await?;
    assert!(unb["reply"].as_str().unwrap().contains("حذف شد"));
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(u2.id))
            .await?
            .and_then(|p| p.telegram_id)
            .is_none()
    );

    Ok(())
}

#[laravel::test]
async fn telegram_sales_card_receipt_photo_and_admin_decisions(app: Application) -> laravel::Result<()> {
    setup_bot().await?;
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let mut admin_prof = auth_api::ensure_profile(admin.id).await?;
    laravel::model::update!(admin_prof {
        telegram_id: Some(73000_i64)
    })
    .await?;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    let buyer = User::factory().create().await?;
    let mut buyer_prof = auth_api::ensure_profile(buyer.id).await?;
    laravel::model::update!(buyer_prof {
        telegram_id: Some(73001_i64)
    })
    .await?;
    let buyer_jwt = auth_api::issue_session(&buyer, &HeaderMap::new()).await?.0;

    let invited = User::factory().create().await?;
    let mut invited_prof = auth_api::ensure_profile(invited.id).await?;
    laravel::model::update!(invited_prof {
        telegram_id: Some(73002_i64)
    })
    .await?;

    let plan = create!(Plan {
        name: "GoldPlan",
        quota_gib: 50_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id: None::<i64>,
        content: "",
        sort: 1_i32,
        capacity_limit: None::<i32>,
        speed_limit: None::<i32>,
        device_limit: None::<i32>,
        reset_traffic_method: None::<i32>,
        renew: true,
        show: true,
        carry_over_days: false,
        month_price: Some(100_000_i64),
        quarter_price: Some(270_000_i64),
        half_year_price: None::<i64>,
        year_price: None::<i64>,
        two_year_price: None::<i64>,
        three_year_price: None::<i64>,
        onetime_price: None::<i64>,
        reset_price: None::<i64>,
        usd_prices_json: "{}",
        last_exchange_rate: 80_000_i64,
        custom_key: None::<String>,
    })
    .await?;

    let now = laravel::now().timestamp().as_second();
    create!(Coupon {
        code: "HALF50",
        name: "50% Off",
        coupon_type: 2_i32,
        value: 50_i64,
        show: true,
        limit_use: Some(10_i32),
        limit_use_with_user: Some(2_i32),
        limit_plan_ids: "[]",
        limit_period: "[]",
        owner_user_id: None::<i64>,
        is_gift: false,
        gift_plan_id: None::<i64>,
        gift_period: None::<String>,
        gift_custom_snapshot: None::<String>,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 3600,
    })
    .await?;
    create!(Giftcard {
        code: "GIFT-25K",
        name: "25k Bonus",
        card_type: 1_i32,
        value: 25_000_i64,
        plan_id: None::<i64>,
        limit_use: 5_i32,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 3600,
    })
    .await?;
    create!(Payment {
        uuid: "zibal-uuid-1",
        payment: "Zibal",
        name: "زیبال",
        icon: None::<String>,
        config_json: json!({ "merchant": "zibal" }).to_string(),
        notify_domain: None::<String>,
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
        enable: true,
        sort: 1_i32,
    })
    .await?;
    let card = create!(Payment {
        uuid: "card-uuid-1",
        payment: "Card2Card",
        name: "کارت به کارت",
        config_json: json!({ "card_number": "6037991122334455", "card_holder": "Irboard", "min_amount": "10,000" })
            .to_string(),
        enable: true,
        sort: 2_i32,
    })
    .await?;

    let fake = client::fake()
        .with(
            "api.telegram.org/*/getFile*",
            json!({ "ok": true, "result": { "file_id": "receipt-fid-1", "file_path": "photos/receipt_1.png" } }),
        )
        .with(
            "api.telegram.org/file/bot*",
            client::response()
                .status(200)
                .header("content-type", "image/png")
                .body(SAMPLE_PNG.to_vec()),
        )
        .with(
            "gateway.zibal.ir/v1/request*",
            json!({ "result": 100, "trackId": 987654321 }),
        )
        .with(
            "api.telegram.org/*/sendPhoto*",
            json!({ "ok": true, "result": { "message_id": 601 } }),
        )
        .with(
            "api.telegram.org/*/sendMessage*",
            json!({ "ok": true, "result": { "message_id": 701 } }),
        )
        .with("api.telegram.org/*", json!({ "ok": true, "result": true }));

    // 1. Invite code creation + /start invite_<code>
    let inv_cb = platform::handle_telegram_webhook(&cb_update(73001, "cb-inv", 1, "tg_create_invite")).await?;
    assert!(inv_cb["reply"].as_str().unwrap().contains("ساخته شد"));
    let inv_code = InviteCode::first_where(InviteCode::user_id.eq(buyer.id))
        .await?
        .unwrap()
        .code;
    let join_inv = platform::handle_telegram_webhook(&msg_update(73002, &format!("/start invite_{inv_code}"))).await?;
    assert!(join_inv["reply"].as_str().unwrap().contains("ثبت شد"));
    assert_eq!(
        UserProfile::first_where(UserProfile::user_id.eq(invited.id))
            .await?
            .and_then(|p| p.invite_user_id),
        Some(buyer.id as i64)
    );

    // 2. Giftcard redemption & wallet deposit preset
    let gc_res = platform::handle_telegram_webhook(&msg_update(73001, "/giftcard GIFT-25K")).await?;
    let reply = gc_res["reply"].as_str().unwrap();
    assert!(reply.starts_with("✅ گیفت کارت با موفقیت اعمال شد!"), "{reply}");
    assert!(reply.contains("مبلغ 25,000 تومان"), "{reply}");
    assert_eq!(billing::balance(buyer.id).await?, 25_000);

    let dep_res = platform::handle_telegram_webhook(&cb_update(73001, "cb-dep", 2, "tg_charge_50000")).await?;
    assert!(dep_res["reply"].as_str().unwrap().contains("شارژ کیف پول"));
    let dep_ord = Order::query()
        .filter(Order::user_id.eq(buyer.id) & Order::status.eq("pending"))
        .first()
        .await?
        .unwrap();
    let dep_extra = OrderExtra::first_where(OrderExtra::order_id.eq(dep_ord.id))
        .await?
        .unwrap();
    platform::handle_telegram_webhook(&cb_update(
        73001,
        "cb-dep-cancel",
        3,
        &format!("tg_order_cancel_{}", dep_extra.trade_no),
    ))
    .await?;
    assert_eq!(Order::find_or_fail(dep_ord.id).await?.status, "cancelled");

    // 3. Plan order -> the 25k of the wallet go towards it -> coupon (75k -> 25k) -> Zibal link ->
    // Card-to-Card photo receipt!
    platform::handle_telegram_webhook(&cb_update(
        73001,
        "cb-ord",
        4,
        &format!("tg_order_{}_month_price", plan.id),
    ))
    .await?;
    let ord = Order::query()
        .filter(Order::user_id.eq(buyer.id) & Order::status.eq("pending"))
        .first()
        .await?
        .unwrap();
    let extra = OrderExtra::first_where(OrderExtra::order_id.eq(ord.id)).await?.unwrap();
    let trade_no = extra.trade_no.clone();
    assert_eq!((ord.amount, extra.balance_amount), (75_000, 25_000));
    assert_eq!(billing::balance(buyer.id).await?, 0);

    // Apply coupon HALF50
    platform::handle_telegram_webhook(&cb_update(73001, "cb-cpn", 5, &format!("tg_coupon_{trade_no}"))).await?;
    let cpn_res = platform::handle_telegram_webhook(&msg_update(73001, "HALF50")).await?;
    assert!(cpn_res["reply"].as_str().unwrap().contains("50,000"));
    assert_eq!(Order::find_or_fail(ord.id).await?.amount, 25_000);

    // Zibal link
    let zib =
        platform::handle_telegram_webhook(&cb_update(73001, "cb-zib", 6, &format!("tg_pay_zibal_{trade_no}"))).await?;
    assert!(zib["reply"].as_str().unwrap().contains("zibal.ir/start/987654321"));

    // Card-to-card photo receipt
    platform::handle_telegram_webhook(&cb_update(73001, "cb-c2c", 7, &format!("tg_pay_card_{trade_no}"))).await?;
    let photo_res = platform::handle_telegram_webhook(&photo_update(73001, "receipt-fid-1", None)).await?;
    assert!(photo_res["reply"].as_str().unwrap().contains("تصویر رسید"));
    let cp = CardPayment::first_where(CardPayment::trade_no.eq(&trade_no))
        .await?
        .unwrap();
    assert_eq!(cp.status, "claimed");
    assert_eq!(cp.receipt_file_id.as_deref(), Some("receipt-fid-1"));
    assert!(cp.receipt_path.is_some());
    assert_eq!(cp.telegram_message_id, Some(601));
    assert_eq!(cp.telegram_chat_id.as_deref(), Some("73000"));

    // Admin was notified via sendPhoto with inline decision buttons
    fake.assert_sent(|r| r.url().contains("/getFile") && r.data()["file_id"] == "receipt-fid-1");
    fake.assert_sent(|r| {
        r.url().contains("/sendPhoto")
            && r.data()["photo"] == "receipt-fid-1"
            && r.data()["reply_markup"]["inline_keyboard"]
                .to_string()
                .contains(&format!("card_verify_full_{}", cp.id))
            && r.data()["reply_markup"]["inline_keyboard"]
                .to_string()
                .contains(&format!("card_verify_diff_{}", cp.id))
            && r.data()["reply_markup"]["inline_keyboard"]
                .to_string()
                .contains(&format!("card_reject_{}", cp.id))
    });

    // Admin downloads receipt via API
    let dl = app
        .get(format!("/api/v1/admin/card-payment/receipt?id={}", cp.id))
        .header("Authorization", &admin_jwt)
        .await;
    dl.assert_ok();
    assert_eq!(dl.json()["data"]["mime"], "image/png");
    assert_eq!(
        dl.json()["data"]["image"].as_str().unwrap(),
        BASE64_STANDARD.encode(SAMPLE_PNG)
    );

    // Non-admin callback rejected + answerCallbackQuery called
    let denied = platform::handle_telegram_webhook(&cb_update(
        73001,
        "cb-denied",
        601,
        &format!("card_verify_full_{}", cp.id),
    ))
    .await?;
    assert!(denied["reply"].as_str().unwrap().contains("دسترسی ندارید"));
    assert_eq!(CardPayment::find_or_fail(cp.id).await?.status, "claimed");
    fake.assert_sent(|r| r.url().contains("/answerCallbackQuery") && r.data()["callback_query_id"] == "cb-denied");

    // Admin approves card_verify_full -> subscription activated + markup edited + user notified
    platform::handle_telegram_webhook(&cb_update(73000, "cb-ok", 601, &format!("card_verify_full_{}", cp.id))).await?;
    assert_eq!(CardPayment::find_or_fail(cp.id).await?.status, "verified_full");
    assert!(
        Subscription::first_where(Subscription::user_id.eq(buyer.id))
            .await?
            .is_some()
    );
    fake.assert_sent(|r| r.url().contains("/editMessageReplyMarkup") && r.data()["message_id"] == 601);
    fake.assert_sent(|r| {
        r.url().contains("/sendMessage")
            && r.data()["chat_id"] == 73001
            && r.data()["text"].as_str().is_some_and(|t| t.contains("تأیید شد"))
    });

    // 4. Web API card claim -> admin diff amount (excess) + reject flow
    let (ord2, extra2) = commerce::create_api_order(buyer.id, plan.id, "month_price", None, None, false, "web").await?;
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": extra2.trade_no, "method": card.id }))
        .await
        .assert_ok();
    app.post("/api/v1/user/card-payment/claim")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": extra2.trade_no, "tracking_number": "777001" }))
        .await
        .assert_ok();
    let cp2 = CardPayment::first_where(CardPayment::trade_no.eq(&extra2.trade_no))
        .await?
        .unwrap();
    platform::handle_telegram_webhook(&cb_update(
        73000,
        "cb-diff",
        701,
        &format!("card_verify_diff_{}", cp2.id),
    ))
    .await?;
    let diff_res = platform::handle_telegram_webhook(&msg_update(73000, "۱۲۰,۰۰۰")).await?;
    assert!(diff_res["reply"].as_str().unwrap().contains("120,000"));
    assert_eq!(CardPayment::find_or_fail(cp2.id).await?.paid_amount, Some(120_000));
    assert_eq!(Order::find_or_fail(ord2.id).await?.status, "paid");
    // What was over; the 25,000 of the gift card went into the first order.
    assert_eq!(billing::balance(buyer.id).await?, 20_000);

    // Reject via card_confirm_reject_<id>_no_deposit
    let (_ord3, extra3) =
        commerce::create_api_order(buyer.id, plan.id, "month_price", None, None, false, "web").await?;
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": extra3.trade_no, "method": card.id }))
        .await
        .assert_ok();
    app.post("/api/v1/user/card-payment/claim")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": extra3.trade_no, "tracking_number": "888001" }))
        .await
        .assert_ok();
    let cp3 = CardPayment::first_where(CardPayment::trade_no.eq(&extra3.trade_no))
        .await?
        .unwrap();
    platform::handle_telegram_webhook(&cb_update(
        73000,
        "cb-rej",
        701,
        &format!("card_confirm_reject_{}_no_deposit", cp3.id),
    ))
    .await?;
    let cp3_after = CardPayment::find_or_fail(cp3.id).await?;
    assert_eq!(cp3_after.status, "rejected");
    assert_eq!(cp3_after.reject_reason.as_deref(), Some("واریزی مشاهده نشد"));
    fake.assert_sent(|r| {
        r.url().contains("/sendMessage")
            && r.data()["chat_id"] == 73001
            && r.data()["text"]
                .as_str()
                .is_some_and(|t| t.contains("واریزی مشاهده نشد"))
    });

    // Ensure wallet auto-pay works when balance >= price
    create!(Posting {
        user_id: invited.id,
        amount: 150_000_i64,
        reference: "wallet-autopay-seed",
    })
    .await?;
    let wpay = platform::handle_telegram_webhook(&cb_update(
        73002,
        "cb-wpay",
        9,
        &format!("tg_order_{}_month_price", plan.id),
    ))
    .await?;
    assert!(wpay["reply"].as_str().unwrap().contains("از کیف پول پرداخت"));
    assert_eq!(billing::balance(invited.id).await?, 50_000);

    Ok(())
}

#[laravel::test]
async fn telegram_two_way_tickets_and_admin_commands(app: Application) -> laravel::Result<()> {
    setup_bot().await?;
    let admin1 = User::factory().create().await?;
    let admin2 = User::factory().create().await?;
    create!(Administrator { user_id: admin1.id }).await?;
    create!(Administrator { user_id: admin2.id }).await?;
    let mut ap1 = auth_api::ensure_profile(admin1.id).await?;
    laravel::model::update!(ap1 {
        telegram_id: Some(74001_i64)
    })
    .await?;
    let mut ap2 = auth_api::ensure_profile(admin2.id).await?;
    laravel::model::update!(ap2 {
        telegram_id: Some(74002_i64)
    })
    .await?;
    let admin_jwt = auth_api::issue_session(&admin1, &HeaderMap::new()).await?.0;

    let user1 = User::factory().create().await?;
    let user2 = User::factory().create().await?;
    let mut up1 = auth_api::ensure_profile(user1.id).await?;
    laravel::model::update!(up1 {
        telegram_id: Some(74101_i64)
    })
    .await?;
    let user1_jwt = auth_api::issue_session(&user1, &HeaderMap::new()).await?.0;

    // 1. notify_all_admins = 0 -> sends only to first admin
    settings::set("notify_all_admins", "0").await?;
    let fake1 = client::fake().with(
        "api.telegram.org/*",
        json!({ "ok": true, "result": { "message_id": 801 } }),
    );
    let t_res = platform::handle_telegram_webhook(&msg_update(74101, "/ticket اتصال | وصل نمی‌شوم")).await?;
    assert!(t_res["reply"].as_str().unwrap().contains("ثبت شد"));
    let ticket = Ticket::first_where(Ticket::user_id.eq(user1.id)).await?.unwrap();
    fake1.assert_sent(|r| r.url().contains("/sendMessage") && r.data()["chat_id"] == 74001);
    fake1.assert_not_sent(|r| r.url().contains("/sendMessage") && r.data()["chat_id"] == 74002);
    drop(fake1);

    // The customer has to wait for an answer before writing again, as in PHP Irboard.
    app.post("/api/v1/user/ticket/reply")
        .header("Authorization", &user1_jwt)
        .json(json!({ "id": ticket.id, "message": "یک پیام دیگر" }))
        .await
        .assert_status(422);
    app.post("/api/v1/admin/ticket/reply")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": ticket.id, "message": "کدام سرور؟" }))
        .await
        .assert_ok();

    // 2. notify_all_admins = 1 -> sends to both admins on user API reply
    settings::set("notify_all_admins", "1").await?;
    let fake2 = client::fake().with(
        "api.telegram.org/*",
        json!({ "ok": true, "result": { "message_id": 802 } }),
    );
    app.post("/api/v1/user/ticket/reply")
        .header("Authorization", &user1_jwt)
        .json(json!({ "id": ticket.id, "message": "جزئیات بیشتر از وب" }))
        .await
        .assert_ok();
    fake2.assert_sent(|r| r.url().contains("/sendMessage") && r.data()["chat_id"] == 74001);
    fake2.assert_sent(|r| r.url().contains("/sendMessage") && r.data()["chat_id"] == 74002);

    // 3. Admin reply via Telegram reply_to_message notifies user & saves TicketMessage
    let adm_rep = platform::handle_telegram_webhook(&json!({
        "message": {
            "chat": { "id": 74001, "type": "private" },
            "from": { "id": 74001 },
            "text": "بررسی شد، دوباره تست کنید.",
            "reply_to_message": { "text": format!("📮 تیکت جدید #{}", ticket.id) }
        }
    }))
    .await?;
    assert!(adm_rep["reply"].as_str().unwrap().contains("ثبت و به کاربر ارسال شد"));
    fake2.assert_sent(|r| {
        r.url().contains("/sendMessage")
            && r.data()["chat_id"] == 74101
            && r.data()["text"].as_str().is_some_and(|t| t.contains("بررسی شد"))
    });

    // Admin API reply also notifies user
    app.post("/api/v1/admin/ticket/reply")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": ticket.id, "message": "پاسخ از پنل ادمین" }))
        .await
        .assert_ok();
    fake2.assert_sent(|r| {
        r.url().contains("/sendMessage")
            && r.data()["chat_id"] == 74101
            && r.data()["text"]
                .as_str()
                .is_some_and(|t| t.contains("پاسخ از پنل ادمین"))
    });

    // Interactive user ticket view -> reply -> close
    platform::handle_telegram_webhook(&cb_update(74101, "cb-tv", 1, &format!("tg_ticket_view_{}", ticket.id))).await?;
    platform::handle_telegram_webhook(&cb_update(74101, "cb-tr", 2, &format!("tg_ticket_reply_{}", ticket.id))).await?;
    platform::handle_telegram_webhook(&msg_update(74101, "ممنون حل شد")).await?;
    assert!(
        TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(ticket.id) & TicketMessage::message.eq("ممنون حل شد"))
            .first()
            .await?
            .is_some()
    );
    platform::handle_telegram_webhook(&cb_update(74101, "cb-tc", 3, &format!("tg_ticket_close_{}", ticket.id))).await?;
    assert!(Ticket::find_or_fail(ticket.id).await?.closed);

    // An administrator's reply opens a closed ticket again, as in PHP Irboard.
    let late = platform::handle_telegram_webhook(&json!({
        "message": {
            "chat": { "id": 74001, "type": "private" },
            "from": { "id": 74001 },
            "text": "پاسخ دیرهنگام",
            "reply_to_message": { "text": format!("📮 تیکت #{}", ticket.id) }
        }
    }))
    .await?;
    assert!(late["reply"].as_str().unwrap().contains("ثبت و به کاربر ارسال شد"));
    assert!(!Ticket::find_or_fail(ticket.id).await?.closed);

    // 4. Admin /search, /edit filters (telegram, notelegram, admin, user) & bulk balance unique Posting.reference
    let non_adm = platform::handle_telegram_webhook(&msg_update(74101, "/admin stats")).await?;
    assert!(non_adm["reply"].as_str().unwrap().contains("مدیران"));

    let c_tg = platform::handle_telegram_webhook(&msg_update(74001, "/edit count telegram")).await?;
    assert!(c_tg["reply"].as_str().unwrap().contains(": 3"));
    let c_notg = platform::handle_telegram_webhook(&msg_update(74001, "/edit count notelegram")).await?;
    assert!(c_notg["reply"].as_str().unwrap().contains(": 1"));
    let c_adm = platform::handle_telegram_webhook(&msg_update(74001, "/edit count admin")).await?;
    assert!(c_adm["reply"].as_str().unwrap().contains(": 2"));
    let c_usr = platform::handle_telegram_webhook(&msg_update(74001, "/edit count user")).await?;
    assert!(c_usr["reply"].as_str().unwrap().contains(": 2"));

    // Bulk balance credit on BOTH regular users (must NOT collide on Posting.reference!)
    let bulk_bal = platform::handle_telegram_webhook(&msg_update(74001, "/edit balance user 10000")).await?;
    assert!(bulk_bal["reply"].as_str().unwrap().contains("2 کاربر"));
    assert_eq!(billing::balance(user1.id).await?, 10_000);
    assert_eq!(billing::balance(user2.id).await?, 10_000);

    // Search by email
    let sr = platform::handle_telegram_webhook(&msg_update(74001, &format!("/search email {}", user2.email))).await?;
    assert!(sr["reply"].as_str().unwrap().contains(&user2.email));

    // Clear state test via /cancel
    let mut st = TelegramBotState::first_where(TelegramBotState::telegram_id.eq(74101))
        .await?
        .unwrap();
    laravel::model::update!(st { step: "enter_giftcard" }).await?;
    platform::handle_telegram_webhook(&msg_update(74101, "/cancel")).await?;
    assert_eq!(
        TelegramBotState::first_where(TelegramBotState::telegram_id.eq(74101))
            .await?
            .unwrap()
            .step,
        ""
    );

    Ok(())
}

#[laravel::test]
async fn telegram_database_backup_upload_scheduler_and_alerts(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("local")?;
    setup_bot().await?;
    let admin1 = User::factory().create().await?;
    let admin2 = User::factory().create().await?;
    create!(Administrator { user_id: admin1.id }).await?;
    create!(Administrator { user_id: admin2.id }).await?;
    let mut ap1 = auth_api::ensure_profile(admin1.id).await?;
    laravel::model::update!(ap1 {
        telegram_id: Some(75001_i64)
    })
    .await?;
    let mut ap2 = auth_api::ensure_profile(admin2.id).await?;
    laravel::model::update!(ap2 {
        telegram_id: Some(75002_i64)
    })
    .await?;
    let admin_jwt = auth_api::issue_session(&admin1, &HeaderMap::new()).await?.0;

    let fake = client::fake().with(
        "api.telegram.org/*",
        json!({ "ok": true, "result": { "message_id": 900 } }),
    );

    // 1. /backup status, /backup 60, /backup 0
    let st0 = platform::handle_telegram_webhook(&msg_update(75001, "/backup status")).await?;
    assert!(st0["reply"].as_str().unwrap().contains("بازه"));

    // Disabled -> scheduler skips
    let sk_dis = platform::run_scheduled_backup_if_due().await?;
    assert_eq!(sk_dis["skipped"], true);
    assert_eq!(sk_dis["reason"], "disabled");

    // Enable every 60 minutes -> sets backup_admin_chat + backup_last_run
    platform::handle_telegram_webhook(&msg_update(75001, "/backup 60")).await?;
    assert_eq!(settings::get_or("backup_interval", "0").await?, "60");
    assert_eq!(settings::get_or("backup_admin_chat", "").await?, "75001");

    // Not due yet -> scheduler skips
    let sk_nd = platform::run_scheduled_backup_if_due().await?;
    assert_eq!(sk_nd["skipped"], true);
    assert_eq!(sk_nd["reason"], "not_due");

    // 2. /backup now -> uploads REAL multipart sendDocument to admin1 only (backup_all_admins = 0)
    settings::set("backup_all_admins", "0").await?;
    let b_now = platform::handle_telegram_webhook(&msg_update(75001, "/backup now")).await?;
    assert!(
        b_now["reply"].as_str().unwrap().contains("ارسال به تلگرام: true"),
        "unexpected backup reply: {}",
        b_now["reply"]
    );
    fake.assert_sent(|r| {
        r.url().contains("/sendDocument")
            && r.data()["chat_id"] == "75001"
            && !r.files().is_empty()
            && r.files()[0].name() == "document"
            && !r.files()[0].contents().is_empty()
    });
    fake.assert_not_sent(|r| r.url().contains("/sendDocument") && r.data()["chat_id"] == "75002");

    // 3. Make scheduled backup due + enable backup_all_admins = 1 -> sends sendDocument to BOTH admins
    let stale_ts = laravel::now().timestamp().as_second() - 7200;
    settings::set("backup_last_run", stale_ts.to_string()).await?;
    settings::set("backup_all_admins", "1").await?;
    let due_res = platform::run_scheduled_backup_if_due().await?;
    assert_eq!(due_res["sent"], true);
    assert_eq!(due_res["document_sent"], true);
    assert_eq!(due_res["admins_notified"], 2);
    fake.assert_sent(|r| r.url().contains("/sendDocument") && r.data()["chat_id"] == "75002");

    // 4. POST /api/v1/admin/system/backup + retention pruning (keeps at most 3 .json files)
    for _ in 0..3 {
        let resp = app
            .post("/api/v1/admin/system/backup")
            .header("Authorization", &admin_jwt)
            .await;
        resp.assert_ok();
        assert_eq!(resp.json()["data"]["document_sent"], true);
    }
    let dir = disk.path("backups")?.expect("local test storage");
    let json_count = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .count();
    assert_eq!(json_count, 3, "expected only the last three JSON backups");

    // Disable backup again
    platform::handle_telegram_webhook(&msg_update(75001, "/backup 0")).await?;
    assert_eq!(settings::get_or("backup_interval", "0").await?, "0");

    // 5. Server offline health alert sends Telegram notification
    let plan = create!(Plan {
        name: "AlertPlan",
        quota_gib: 10_i64,
        months: 1_i32,
        price: 10_000_i64,
        enabled: true,
    })
    .await?;
    create!(Node {
        plan_id: plan.id,
        name: "OfflineNode",
        protocol: "vless",
        host: "offline.example.org",
        port: 443_i32,
        secret_hash: "node-secret-hash",
        enabled: true,
        seen: laravel::now().timestamp().as_second() - 1800,
    })
    .await?;
    let health = platform::check_servers_health().await?;
    assert_eq!(health["alerted"], 1);
    fake.assert_sent(|r| {
        r.url().contains("/sendMessage") && r.data()["text"].as_str().is_some_and(|t| t.contains("OfflineNode"))
    });

    Ok(())
}
