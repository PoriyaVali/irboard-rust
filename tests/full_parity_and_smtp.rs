use app::{
    models::{
        Administrator, CardPayment, CommissionLog, DailyStat, LoyaltyLog, MailLog, MusicSection, MusicSectionTrack,
        MusicTrack, Notice, Order, OrderExtra, Plan, Subscription, User, UserProfile,
    },
    services::{auth_api, billing, commerce, payments, platform, protocols, settings, smtp},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{cache, hash, model::create, testing::prelude::*, time::ToSpan};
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
    let (jwt, _key, _admin) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
    Ok((user, jwt))
}

#[laravel::test]
async fn remaining_ten_admin_api_routes_work(app: Application) -> laravel::Result<()> {
    let (admin, admin_jwt) = make_user("Admin", "parity-admin@example.com", true).await?;
    let (alice, _alice_jwt) = make_user("Alice", "alice@example.com", false).await?;
    let (bob, _bob_jwt) = make_user("Bob", "bob@example.com", false).await?;

    // 1. POST /v1/admin/music/track/probe (SSRF blocks loopback)
    let probe_bad = app
        .post("/api/v1/admin/music/track/probe")
        .header("Authorization", &admin_jwt)
        .json(json!({ "url": "http://127.0.0.1:9999/test.mp3" }))
        .await;
    assert_eq!(probe_bad.status().as_u16(), 422);

    // 2. POST /v1/admin/music/track/change
    let section = create!(MusicSection {
        name: "Featured",
        icon: "music",
        image: None::<String>,
        color: None::<String>,
        show: true,
        sort: 0_i32,
    })
    .await?;
    let track = create!(MusicTrack {
        title: "Song",
        artist: "Artist",
        album: "Album",
        hash: "parity-hash-1",
        format: "mp3",
        size: 1024_i64,
        duration: 120_i32,
        cover: None::<String>,
        color: None::<String>,
        lyrics: None::<String>,
        stream_url: None::<String>,
        show: true,
        play_count: 0_i64,
        like_count: 0_i64,
        download_count: 0_i64,
    })
    .await?;
    let ch = app
        .post("/api/v1/admin/music/track/change")
        .header("Authorization", &admin_jwt)
        .json(json!({ "ids": [track.id], "show": false, "add_section": section.id }))
        .await;
    ch.assert_ok();
    assert_eq!(ch.json()["data"]["updated"].as_u64(), Some(1));
    assert!(!MusicTrack::find(track.id).await?.unwrap().show);
    assert!(
        MusicSectionTrack::query()
            .filter(MusicSectionTrack::section_id.eq(section.id) & MusicSectionTrack::track_id.eq(track.id))
            .first()
            .await?
            .is_some()
    );
    let ch_rm = app
        .post("/api/v1/admin/music/track/change")
        .header("Authorization", &admin_jwt)
        .json(json!({ "ids": [track.id], "remove_section": section.id }))
        .await;
    ch_rm.assert_ok();
    assert!(
        MusicSectionTrack::query()
            .filter(MusicSectionTrack::section_id.eq(section.id) & MusicSectionTrack::track_id.eq(track.id))
            .first()
            .await?
            .is_none()
    );

    // 3. POST /v1/admin/notice/update
    let notice = create!(Notice {
        title: "Old Title",
        content: "Old Body",
        show: true,
        img_url: None::<String>,
        tags: "[]",
    })
    .await?;
    let n_upd = app
        .post("/api/v1/admin/notice/update")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": notice.id, "title": "New Title", "content": "New Body", "show": true }))
        .await;
    n_upd.assert_ok();
    assert_eq!(Notice::find(notice.id).await?.unwrap().title, "New Title");

    // 4 & 5. GET /v1/admin/stat/getRanking & getStatRecord
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    create!(DailyStat {
        day: today,
        order_count: 4_i64,
        order_total: 400_000_i64,
        commission_count: 1_i64,
        commission_total: 40_000_i64,
        paid_count: 3_i64,
        paid_total: 300_000_i64,
        register_count: 5_i64,
        invite_count: 2_i64,
        transfer_used_total: 10_000_i64,
    })
    .await?;
    app.get("/api/v1/admin/stat/getRanking?type=server")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();
    app.get("/api/v1/admin/stat/getRanking?type=user")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();
    let rec = app
        .get("/api/v1/admin/stat/getStatRecord?type=paid_total")
        .header("Authorization", &admin_jwt)
        .await;
    rec.assert_ok();
    assert_eq!(rec.json()["data"][0]["value"].as_i64(), Some(300_000));

    // 6, 7 & 8. Theme routes (object and base64 config)
    let themes = app
        .get("/api/v1/admin/theme/getThemes")
        .header("Authorization", &admin_jwt)
        .await;
    themes.assert_ok();
    assert!(themes.json()["data"]["themes"]["irboard"].is_object());
    assert!(themes.json()["data"]["themes"]["v2board"].is_object());

    let save_obj = app
        .post("/api/v1/admin/theme/saveThemeConfig")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "irboard", "config": { "theme_color": "blue" } }))
        .await;
    save_obj.assert_ok();
    let got_cfg = app
        .post("/api/v1/admin/theme/getThemeConfig")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "irboard" }))
        .await;
    got_cfg.assert_ok();
    assert_eq!(got_cfg.json()["data"]["theme_color"].as_str(), Some("blue"));

    let b64 = BASE64_STANDARD.encode(r#"{"theme_sidebar":"dark"}"#);
    let save_b64 = app
        .post("/api/v1/admin/theme/saveThemeConfig")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "v2board", "config": b64 }))
        .await;
    save_b64.assert_ok();
    let got_b64 = app
        .post("/api/v1/admin/theme/getThemeConfig")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "v2board" }))
        .await;
    got_b64.assert_ok();
    assert_eq!(got_b64.json()["data"]["theme_sidebar"].as_str(), Some("dark"));

    // 9. POST /v1/admin/user/setInviteUser (forbids self-invite)
    let self_inv = app
        .post("/api/v1/admin/user/setInviteUser")
        .header("Authorization", &admin_jwt)
        .json(json!({ "user_id": alice.id, "invite_user_id": alice.id }))
        .await;
    assert_eq!(self_inv.status().as_u16(), 422);

    let ok_inv = app
        .post("/api/v1/admin/user/setInviteUser")
        .header("Authorization", &admin_jwt)
        .json(json!({ "user_id": bob.id, "invite_email": "alice@example.com" }))
        .await;
    ok_inv.assert_ok();
    assert_eq!(
        UserProfile::first_where(UserProfile::user_id.eq(bob.id))
            .await?
            .unwrap()
            .invite_user_id,
        Some(alice.id as i64)
    );

    // 10. POST /v1/admin/user/allDel (requires non-empty filter, never deletes admins)
    let empty_del = app
        .post("/api/v1/admin/user/allDel")
        .header("Authorization", &admin_jwt)
        .json(json!({ "filter": [] }))
        .await;
    assert_eq!(empty_del.status().as_u16(), 422);

    let del_admin_try = app
        .post("/api/v1/admin/user/allDel")
        .header("Authorization", &admin_jwt)
        .json(json!({ "filter": [{ "key": "id", "condition": "=", "value": admin.id }] }))
        .await;
    del_admin_try.assert_ok();
    assert_eq!(del_admin_try.json()["data"].as_u64(), Some(0));
    assert!(User::find(admin.id).await?.is_some());

    let del_bob = app
        .post("/api/v1/admin/user/allDel")
        .header("Authorization", &admin_jwt)
        .json(json!({ "filter": [{ "key": "email", "condition": "=", "value": "bob@example.com" }] }))
        .await;
    del_bob.assert_ok();
    assert_eq!(del_bob.json()["data"].as_u64(), Some(1));
    assert!(User::find(bob.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn native_smtp_delivers_utf8_mail_and_logs_mail_log(_app: Application) -> laravel::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server = tokio::spawn(async move {
        let mut received = Vec::new();
        for _ in 0..2 {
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
                        reader.get_mut().write_all(b"250 2.0.0 Ok: queued\r\n").await.unwrap();
                    } else {
                        raw.push_str(&line);
                    }
                    continue;
                }
                let upper = line.to_ascii_uppercase();
                raw.push_str(&line);
                if upper.starts_with("EHLO ") {
                    reader
                        .get_mut()
                        .write_all(b"250-mock.local\r\n250 AUTH PLAIN LOGIN\r\n")
                        .await
                        .unwrap();
                } else if upper.starts_with("AUTH PLAIN ") {
                    reader
                        .get_mut()
                        .write_all(b"235 2.7.0 Authentication successful\r\n")
                        .await
                        .unwrap();
                } else if upper.starts_with("MAIL FROM:") || upper.starts_with("RCPT TO:") {
                    reader.get_mut().write_all(b"250 2.1.0 Ok\r\n").await.unwrap();
                } else if upper.starts_with("DATA") {
                    in_data = true;
                    reader
                        .get_mut()
                        .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                        .await
                        .unwrap();
                } else if upper.starts_with("QUIT") {
                    reader.get_mut().write_all(b"221 2.0.0 Bye\r\n").await.unwrap();
                    break;
                } else {
                    reader.get_mut().write_all(b"250 Ok\r\n").await.unwrap();
                }
            }
            received.push(raw);
        }
        received
    });

    // Direct smtp::send_mail with Persian UTF-8 subject and body
    let cfg = smtp::SmtpConfig {
        host: "127.0.0.1".to_owned(),
        port,
        username: "mailer@example.com".to_owned(),
        password: "secret-password".to_owned(),
        encryption: "none".to_owned(),
        from_address: "noreply@example.com".to_owned(),
        from_name: "ایربورد".to_owned(),
    };
    smtp::send_mail(&cfg, "user@example.com", "سلام آزمون", "متن فارسی پیام")
        .await
        .expect("direct smtp send");

    // Reject header injection
    let inj = smtp::send_mail(&cfg, "user@example.com", "bad\r\nBcc: evil@example.com", "body").await;
    assert!(inj.is_err());

    // Via auth_api::send_plain_mail reading settings
    settings::set("email_host", "127.0.0.1").await?;
    settings::set("email_port", port.to_string()).await?;
    settings::set("email_username", "mailer@example.com").await?;
    settings::set("email_password", "secret-password").await?;
    settings::set("email_encryption", "none").await?;
    settings::set("email_from_address", "noreply@example.com").await?;
    settings::set("app_name", "Irboard").await?;

    auth_api::send_plain_mail("logged@example.com", "کد تأیید", "کد شما: 123456", "verify").await?;

    let transcripts = server.await.unwrap();
    assert_eq!(transcripts.len(), 2);
    let expected_auth = BASE64_STANDARD.encode(b"\0mailer@example.com\0secret-password");
    let expected_subject = format!("=?UTF-8?B?{}?=", BASE64_STANDARD.encode("سلام آزمون".as_bytes()));
    assert!(transcripts[0].contains(&format!("AUTH PLAIN {expected_auth}")));
    assert!(transcripts[0].contains(&expected_subject));
    assert!(transcripts[0].contains("Content-Transfer-Encoding: base64"));
    assert!(transcripts[0].contains(&BASE64_STANDARD.encode("متن فارسی پیام".as_bytes())));
    assert!(transcripts[1].contains("RCPT TO:<logged@example.com>"));

    let row = MailLog::first_where(MailLog::email.eq("logged@example.com"))
        .await?
        .expect("mail log created");
    assert!(row.error.is_none());
    assert_eq!(row.template, "verify");

    Ok(())
}

#[laravel::test]
async fn telegram_admin_commands_and_maintenance_helpers(_app: Application) -> laravel::Result<()> {
    let (admin, _) = make_user("TgAdmin", "tg-admin@example.com", true).await?;
    let (user, _) = make_user("TgUser", "tg-user@example.com", false).await?;
    let user_key = auth_api::ensure_access_key(user.id).await?;
    let admin_key = auth_api::ensure_access_key(admin.id).await?;

    let plan = create!(Plan {
        name: "Pro",
        quota_gib: 50_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    let now = laravel::now().timestamp().as_second();
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: now + 10 * 86_400,
        quota_bytes: 50 * protocols::BYTES_PER_GB,
        used_bytes: 5 * protocols::BYTES_PER_GB,
        uploaded: 1024_i64,
    })
    .await?;

    // parse_time_delta_seconds
    assert_eq!(platform::parse_time_delta_seconds("30"), Some(30 * 86_400));
    assert_eq!(platform::parse_time_delta_seconds("2y"), Some(730 * 86_400));
    assert_eq!(platform::parse_time_delta_seconds("1y6m15d"), Some(560 * 86_400));
    assert_eq!(platform::parse_time_delta_seconds("-30d"), Some(-30 * 86_400));
    assert_eq!(platform::parse_time_delta_seconds("bogus"), None);

    let send = |from: i64, text: &str| {
        json!({
            "message": {
                "chat": { "id": from, "type": "private" },
                "from": { "id": from },
                "text": text
            }
        })
    };

    // /rebind using permanent token
    let r = platform::handle_telegram_webhook(&send(9001, &format!("/rebind {}", admin_key.token))).await?;
    assert!(r["reply"].as_str().unwrap().contains("بازمتصل"));

    // /backup status & set interval
    let b1 = platform::handle_telegram_webhook(&send(9001, "/backup status")).await?;
    assert!(b1["reply"].as_str().unwrap().contains("بازه"));
    let b2 = platform::handle_telegram_webhook(&send(9001, "/backup 60")).await?;
    assert!(b2["reply"].as_str().unwrap().contains("60"));
    assert_eq!(settings::get_or("backup_interval", "0").await?, "60");

    // /search by uuid and token
    let s1 = platform::handle_telegram_webhook(&send(9001, &format!("/search uuid {}", user_key.uuid))).await?;
    assert!(s1["reply"].as_str().unwrap().contains("tg-user@example.com"));
    let s2 = platform::handle_telegram_webhook(&send(9001, &format!("/search token {}", user_key.token))).await?;
    assert!(s2["reply"].as_str().unwrap().contains("tg-user@example.com"));

    // /admin stats, ban/unban, makeadmin/removeadmin, self-protection
    let a_stats = platform::handle_telegram_webhook(&send(9001, "/admin stats")).await?;
    assert!(a_stats["reply"].as_str().unwrap().contains("کل کاربران"));
    let a_self = platform::handle_telegram_webhook(&send(9001, &format!("/admin ban {}", admin.id))).await?;
    assert!(a_self["reply"].as_str().unwrap().contains("امکان مسدود کردن"));
    platform::handle_telegram_webhook(&send(9001, &format!("/admin ban {}", user.id))).await?;
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .unwrap()
            .banned
    );
    platform::handle_telegram_webhook(&send(9001, &format!("/admin unban {}", user.id))).await?;
    assert!(
        !UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .unwrap()
            .banned
    );
    platform::handle_telegram_webhook(&send(9001, &format!("/admin makeadmin {}", user.id))).await?;
    assert!(Administrator::check(user.id).await?);
    platform::handle_telegram_webhook(&send(9001, &format!("/admin removeadmin {}", user.id))).await?;
    assert!(!Administrator::check(user.id).await?);

    // /edit unknown filter returns 0, never touches users
    let e_unk = platform::handle_telegram_webhook(&send(9001, "/edit count totally_unknown_filter")).await?;
    assert!(e_unk["reply"].as_str().unwrap().contains(": 0"));

    // /edit expire, traffic, reset, balance, device, status
    platform::handle_telegram_webhook(&send(9001, &format!("/edit expire {} 30d", user.id))).await?;
    platform::handle_telegram_webhook(&send(9001, &format!("/edit traffic {} +10", user.id))).await?;
    platform::handle_telegram_webhook(&send(9001, &format!("/edit reset {}", user.id))).await?;
    platform::handle_telegram_webhook(&send(9001, &format!("/edit balance {} 50000", user.id))).await?;
    platform::handle_telegram_webhook(&send(9001, &format!("/edit device {} 4", user.id))).await?;

    let sub_after = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    assert!(sub_after.expires >= now + 39 * 86_400);
    assert_eq!(sub_after.quota_bytes, 60 * protocols::BYTES_PER_GB);
    assert_eq!(sub_after.used_bytes, 0);
    assert_eq!(billing::balance(user.id).await?, 50_000);
    assert_eq!(
        UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .unwrap()
            .device_limit,
        4
    );

    // /edit status ban skips admins
    platform::handle_telegram_webhook(&send(9001, "/edit status all ban")).await?;
    assert!(
        !UserProfile::first_where(UserProfile::user_id.eq(admin.id))
            .await?
            .unwrap()
            .banned
    );

    // Maintenance helpers: check_commissions, loyalty_backfill, audit_payments, renewal_daily_report
    let order = create!(Order {
        user_id: user.id,
        plan_id: plan.id,
        name: "Pro",
        amount: 100_000_i64,
        status: "paid",
    })
    .await?;
    create!(OrderExtra {
        order_id: order.id,
        trade_no: "TRD-PARITY-1",
        period: "month_price",
        order_type: 1_i32,
        coupon_id: None::<i64>,
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        payment_id: None::<i64>,
        callback_no: None::<String>,
        is_gift: false,
        gift_coupon_id: None::<i64>,
        gift_code: None::<String>,
        custom_snapshot: None::<String>,
        product_id: None::<i64>,
        product_snapshot: None::<String>,
        exchange_rate: 1_i64,
        source: "web",
        paid_at: Some(now),
        commission_status: 0_i32,
        commission_balance: 100_000_i64,
        invite_user_id: Some(admin.id as i64),
    })
    .await?;
    create!(CardPayment {
        order_id: order.id as i64,
        user_id: user.id,
        trade_no: "TRD-PARITY-1",
        expected_amount: 100_000_i64,
        paid_amount: None::<i64>,
        card_number: "6037991122334455",
        card_holder: "Test Holder",
        tracking_number: None::<String>,
        tracking_fingerprint: None::<String>,
        amount_fingerprint: None::<String>,
        receipt_path: None::<String>,
        receipt_file_id: None::<String>,
        status: "pending",
        duplicate_warning: false,
        reject_reason: None::<String>,
        claimed_at: None::<i64>,
        verified_at: None::<i64>,
        verified_by: None::<i64>,
        expires_at: now - 3600,
        telegram_message_id: None::<i64>,
        telegram_chat_id: None::<String>,
    })
    .await?;

    let comm = commerce::check_commissions().await?;
    assert_eq!(comm["settled"].as_u64(), Some(1));
    assert_eq!(
        CommissionLog::query()
            .filter(CommissionLog::trade_no.eq("TRD-PARITY-1"))
            .get()
            .await?
            .len(),
        1
    );
    // Idempotent second run
    let comm2 = commerce::check_commissions().await?;
    assert_eq!(comm2["settled"].as_u64(), Some(0));

    let dry = commerce::loyalty_backfill(false, Some(user.id)).await?;
    assert_eq!(dry["eligible_orders"].as_u64(), Some(1));
    assert_eq!(dry["awarded_orders"].as_u64(), Some(0));
    let applied = commerce::loyalty_backfill(true, Some(user.id)).await?;
    assert_eq!(applied["awarded_orders"].as_u64(), Some(1));
    assert_eq!(
        LoyaltyLog::query()
            .filter(LoyaltyLog::user_id.eq(user.id))
            .get()
            .await?
            .len(),
        1
    );
    // Idempotent
    let applied2 = commerce::loyalty_backfill(true, Some(user.id)).await?;
    assert_eq!(applied2["awarded_orders"].as_u64(), Some(0));

    let audit = payments::audit::audit(48).await?;
    assert_eq!(audit["paid_checked"].as_u64(), Some(1));
    assert_eq!(audit["stale_card_payments"].as_u64(), Some(1));
    assert!(audit["anomaly_count"].as_u64().unwrap() >= 2);

    // Seed yesterday counter check via cache
    let _ = cache::put("renewal_daily:2020-01-01:count", &0_i64, 1.hours()).await;
    let rep = commerce::renewal_daily_report().await?;
    assert!(rep["day"].as_str().is_some());
    assert!(rep["count"].as_i64().is_some());

    Ok(())
}
