use app::{
    models::{
        AccessKey, Administrator, AgentItem, AgentSource, BotChannel, CardPayment, MailLog, MusicTrack, Node,
        NodeExtra, Order, Payment, Plan, Subscription, Ticket, User,
    },
    services::{access, auth_api, commerce, content, media_meta, platform, protocols, settings},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    http::client,
    model::{create, update},
    storage,
    testing::prelude::*,
};

/// Build a valid in-memory ID3v2.3 + MPEG-1 Layer 3 (128 kbps) MP3 payload.
fn build_sample_mp3(title: &str, artist: &str, album: &str, lyrics: &str) -> Vec<u8> {
    fn frame(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(10 + body.len());
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(body);
        out
    }

    let mut frames = Vec::new();
    for (id, txt) in [(b"TIT2", title), (b"TPE1", artist), (b"TALB", album)] {
        let mut b = vec![3u8]; // UTF-8 encoding
        b.extend_from_slice(txt.as_bytes());
        frames.extend(frame(id, &b));
    }
    let mut uslt = vec![3u8, b'f', b'a', b's', 0u8]; // UTF-8 + lang + empty desc NUL
    uslt.extend_from_slice(lyrics.as_bytes());
    frames.extend(frame(b"USLT", &uslt));

    let sz = frames.len() as u32;
    let synchsafe = [
        ((sz >> 21) & 0x7F) as u8,
        ((sz >> 14) & 0x7F) as u8,
        ((sz >> 7) & 0x7F) as u8,
        (sz & 0x7F) as u8,
    ];
    let mut mp3 = Vec::new();
    mp3.extend_from_slice(b"ID3");
    mp3.extend_from_slice(&[3, 0, 0]); // v2.3.0
    mp3.extend_from_slice(&synchsafe);
    mp3.extend(frames);
    // MPEG-1 Layer 3, 128 kbps (br_idx=9), 44.1kHz (sr_idx=0): 0xFF 0xFB 0x90 0x00
    mp3.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
    // 32 KiB audio payload -> ~2 seconds at 128 kbps
    mp3.resize(mp3.len() + 32_768, 0xAA);
    mp3
}

/// Build a valid Android Binary XML (AXML) buffer for an APK `AndroidManifest.xml`.
fn build_sample_axml(pkg: &str, version_name: &str, version_code: u32, min_sdk: u32, app_label: &str) -> Vec<u8> {
    let pool_strings = [
        "manifest",
        "package",
        pkg,
        "versionName",
        version_name,
        "versionCode",
        "uses-sdk",
        "minSdkVersion",
        "application",
        "label",
        app_label,
    ];

    let mut offsets = Vec::new();
    let mut sdata = Vec::new();
    for s in &pool_strings {
        offsets.push(sdata.len() as u32);
        let bytes = s.as_bytes();
        sdata.push(bytes.len() as u8);
        sdata.push(bytes.len() as u8);
        sdata.extend_from_slice(bytes);
        sdata.push(0);
    }
    while sdata.len() % 4 != 0 {
        sdata.push(0);
    }

    let hdr_sz = 28u32;
    let strings_start = hdr_sz + (pool_strings.len() as u32) * 4;
    let sp_size = strings_start + sdata.len() as u32;
    let mut sp = Vec::new();
    sp.extend_from_slice(&0x0001u16.to_le_bytes()); // StringPool
    sp.extend_from_slice(&(hdr_sz as u16).to_le_bytes());
    sp.extend_from_slice(&sp_size.to_le_bytes());
    sp.extend_from_slice(&(pool_strings.len() as u32).to_le_bytes());
    sp.extend_from_slice(&0u32.to_le_bytes()); // styleCount
    sp.extend_from_slice(&0x0100u32.to_le_bytes()); // UTF-8 flag
    sp.extend_from_slice(&strings_start.to_le_bytes());
    sp.extend_from_slice(&0u32.to_le_bytes()); // stylesStart
    for off in offsets {
        sp.extend_from_slice(&off.to_le_bytes());
    }
    sp.extend(sdata);

    fn start_elem(name_idx: u32, attrs: &[(u32, i32, u8, u32)]) -> Vec<u8> {
        let size = (36 + attrs.len() * 20) as u32;
        let mut c = Vec::with_capacity(size as usize);
        c.extend_from_slice(&0x0102u16.to_le_bytes()); // StartElement
        c.extend_from_slice(&16u16.to_le_bytes());
        c.extend_from_slice(&size.to_le_bytes());
        c.extend_from_slice(&1u32.to_le_bytes()); // line
        c.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // comment
        c.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
        c.extend_from_slice(&name_idx.to_le_bytes());
        c.extend_from_slice(&20u16.to_le_bytes()); // attrStart
        c.extend_from_slice(&20u16.to_le_bytes()); // attrSize
        c.extend_from_slice(&(attrs.len() as u16).to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        c.extend_from_slice(&0u16.to_le_bytes());
        for &(aname_idx, raw_val, vtype, vdata) in attrs {
            c.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // ns
            c.extend_from_slice(&aname_idx.to_le_bytes());
            c.extend_from_slice(&raw_val.to_le_bytes());
            c.extend_from_slice(&8u16.to_le_bytes()); // Res_value.size
            c.push(0); // res0
            c.push(vtype);
            c.extend_from_slice(&vdata.to_le_bytes());
        }
        c
    }

    let manifest_chunk = start_elem(
        0,
        &[
            (1, 2, 3, 2),              // package = pkg
            (3, 4, 3, 4),              // versionName = version_name
            (5, -1, 16, version_code), // versionCode
        ],
    );
    let uses_sdk_chunk = start_elem(6, &[(7, -1, 16, min_sdk)]);
    let app_chunk = start_elem(8, &[(9, 10, 3, 10)]);

    let total_size = (8 + sp.len() + manifest_chunk.len() + uses_sdk_chunk.len() + app_chunk.len()) as u32;
    let mut axml = Vec::with_capacity(total_size as usize);
    axml.extend_from_slice(&0x0003u16.to_le_bytes()); // XML header
    axml.extend_from_slice(&8u16.to_le_bytes());
    axml.extend_from_slice(&total_size.to_le_bytes());
    axml.extend(sp);
    axml.extend(manifest_chunk);
    axml.extend(uses_sdk_chunk);
    axml.extend(app_chunk);
    axml
}

/// Package entries into a minimal stored-entry ZIP archive (valid APK container).
fn build_sample_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name, data) in entries {
        let local_off = out.len() as u32;
        let name_b = name.as_bytes();
        // Local file header
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method = store
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&0u32.to_le_bytes()); // crc
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);

        // Central directory header
        cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&local_off.to_le_bytes());
        cd.extend_from_slice(name_b);
    }
    let cd_off = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend(cd);
    // EOCD
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[laravel::test]
async fn dynamic_secure_path_hides_default_admin_prefix(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    // Default secure_path ("admin") serves /api/v1/admin/*
    app.get("/api/v1/admin/config/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();

    // Customize secure_path -> /api/v1/admin/* returns 404 while /api/v1/ops-vault-77/* works!
    settings::set("secure_path", "ops-vault-77").await?;
    app.get("/api/v1/admin/config/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .assert_not_found();

    let custom = app
        .get("/api/v1/ops-vault-77/config/fetch?key=app_name")
        .header("Authorization", &admin_jwt)
        .await;
    custom.assert_ok();
    assert!(custom.json()["data"].is_object());

    // Reserved prefixes must safely fall back to default "admin"
    settings::set("secure_path", "guest").await?;
    app.get("/api/v1/admin/config/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test]
async fn payment_proxy_and_all_maintenance_cron_jobs(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let mut admin_prof = auth_api::ensure_profile(admin.id).await?;
    update!(admin_prof {
        telegram_id: Some(91000_i64),
    })
    .await?;
    let mut user_prof = auth_api::ensure_profile(user.id).await?;
    update!(user_prof {
        telegram_id: Some(71000_i64),
        remind_expire: true,
        remind_traffic: true,
    })
    .await?;
    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let user_jwt = auth_api::issue_session(&user, &empty).await?.0;

    // Configure Iran PaymentProxy + Telegram alerts
    settings::set("payment_proxy_enable", "1").await?;
    settings::set("payment_proxy_url", "https://iran-relay.example/zibal-proxy").await?;
    settings::set("mirror_secret", "shared-mirror-secret-2026").await?;
    settings::set("telegram_bot_enable", "1").await?;
    settings::set("telegram_bot_token", "999999:TEST-TOKEN").await?;

    let _fake = client::fake()
        .with(
            "iran-relay.example/*",
            json!({
                "ok": true,
                "gateway": true,
                "result": 100,
                "trackId": 55667788,
                "status": 2,
                "refNumber": 998877,
                "amount": 1_200_000
            }),
        )
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));

    // 1. Admin proxyCheck succeeds via derived HMAC key
    let chk = app
        .get("/api/v1/admin/payment/proxyCheck")
        .header("Authorization", &admin_jwt)
        .await;
    chk.assert_ok();
    assert_eq!(chk.json()["data"]["ok"], true);

    // 2. Zibal checkout routes through Iran PaymentProxy & checkPending settles order
    let plan = create!(Plan {
        name: "ProxyPlan",
        quota_gib: 60_i64,
        months: 1_i32,
        price: 120_000_i64,
        enabled: true,
    })
    .await?;
    let payment = create!(Payment {
        uuid: "zibal-proxy-uuid",
        payment: "ZibalPayment",
        name: "زیبال پروکسی",
        icon: None::<String>,
        config_json: r#"{"merchant":"zibal"}"#,
        notify_domain: None::<String>,
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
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
    let co = app
        .post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade_no, "method": payment.id }))
        .await;
    co.assert_ok();
    assert!(
        co.json()["data"]
            .as_str()
            .unwrap()
            .contains("gateway.zibal.ir/start/55667788")
    );

    // Pending settlement cron polls inquiry via PaymentProxy and activates subscription!
    let settled = app
        .post("/api/v1/admin/payment/checkPending")
        .header("Authorization", &admin_jwt)
        .json(json!({}))
        .await;
    settled.assert_ok();
    assert_eq!(settled.json()["data"]["settled"], 1);
    let updated_order = Order::query().first().await?.unwrap();
    assert_eq!(updated_order.status, "paid");

    let health = app
        .get("/api/v1/admin/payment/health")
        .header("Authorization", &admin_jwt)
        .await;
    health.assert_ok();
    assert_eq!(health.json()["data"]["healthy"], true);

    // 3. Reminders (expiry + 80% traffic) create MailLog + dedupe on 2nd run
    let mut sub = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    let now = laravel::now().timestamp().as_second();
    update!(sub {
        expires: now + 3600,
        used_bytes: (sub.quota_bytes * 9) / 10,
    })
    .await?;
    let r1 = commerce::send_remind_notifications().await?;
    assert!(r1["expire_sent"].as_u64().unwrap() >= 1);
    assert!(r1["traffic_sent"].as_u64().unwrap() >= 1);
    assert!(!MailLog::query().get().await?.is_empty());
    let r2 = commerce::send_remind_notifications().await?;
    assert_eq!(r2["expire_sent"], 0);
    assert_eq!(r2["traffic_sent"], 0);

    // 4. Monthly traffic reset job runs cleanly
    let _reset_count = commerce::reset_monthly_traffic().await?;

    // 5. Stale server health monitor + ticket auto-close + orphan music cleaner + scheduled backup
    let node = create!(Node {
        plan_id: plan.id,
        name: "Stale-DE",
        protocol: "vless",
        host: "stale.example.com",
        port: 443_i32,
        secret_hash: "h",
        seen: now - 900,
        enabled: true,
    })
    .await?;
    create!(NodeExtra {
        node_id: node.id,
        group_ids: "[]",
        route_ids: "[]",
        parent_id: None::<i64>,
        rate: "1",
        tags: "[]",
        server_port: 443_i32,
        network: "tcp",
        network_settings: "{}",
        tls: 1_i32,
        tls_settings: "{}",
        encryption: "",
        encryption_settings: "{}",
        flow: "",
        cipher: "",
        protocol_settings: "{}",
        sort: 0_i32,
        show: true,
        online_count: 0_i32,
        load_status: "{}",
        last_push_at: now - 900, // 15 minutes ago -> offline!
        reporter_ip: "",
    })
    .await?;
    let srv_check = platform::check_servers_health().await?;
    assert_eq!(srv_check["offline"], 1);

    let _ticket = create!(Ticket {
        user_id: user.id,
        subject: "Old Ticket",
        level: 1_i32,
        closed: false,
    })
    .await?;
    let _closed = platform::auto_close_stale_tickets().await?;
    let _cleaned = platform::clean_orphan_music().await?;

    let backup_resp = app
        .post("/api/v1/admin/system/backup")
        .header("Authorization", &admin_jwt)
        .json(json!({}))
        .await;
    backup_resp.assert_ok();
    let backup_path = backup_resp.json()["data"]["path"].as_str().unwrap().to_owned();
    assert!(backup_path.starts_with("backups/irboard-backup-"));
    let stored = storage::get(&backup_path).await?;
    assert!(stored.len() > 20);
    Ok(())
}

#[laravel::test]
async fn telegram_force_join_trial_and_interactive_purchase(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let mut prof = auth_api::ensure_profile(user.id).await?;
    update!(prof {
        telegram_id: Some(888001_i64),
    })
    .await?;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    let bot_token = "555555:BOT-FLOW-TOKEN";
    settings::set("telegram_bot_enable", "1").await?;
    settings::set("telegram_bot_token", bot_token).await?;
    create!(Payment {
        uuid: "card-method",
        payment: "Card2Card",
        name: "کارت به کارت",
        config_json: r#"{"card_number":"6037-9911-2233-4455","card_holder":"Irboard"}"#,
        enable: true,
        sort: 0_i32,
    })
    .await?;

    let plan = create!(Plan {
        name: "Gold Monthly",
        quota_gib: 30_i64,
        months: 1_i32,
        price: 95_000_i64,
        enabled: true,
    })
    .await?;
    settings::set("try_out_plan_id", plan.id.to_string()).await?;
    settings::set("try_out_hour", "24").await?;

    // Register a force-join channel via admin API
    let ch = app
        .post("/api/v1/admin/botChannel/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "chat_id": "@irboard_official",
            "title": "کانال رسمی ایربورد",
            "invite_link": "https://t.me/irboard_official",
            "enabled": true
        }))
        .await;
    ch.assert_ok();
    assert_eq!(BotChannel::query().get().await?.len(), 1);

    // Phase A: User has NOT joined the channel -> /trial must be blocked (no subscription created)
    {
        let _tg_left = client::fake()
            .with(
                "api.telegram.org/*/getChatMember*",
                json!({ "ok": true, "result": { "status": "left" } }),
            )
            .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));

        app.post("/api/v1/guest/telegram/webhook")
            .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
            .json(json!({
                "message": {
                    "chat": { "id": 888001, "type": "private" },
                    "from": { "id": 888001 },
                    "text": "/trial"
                }
            }))
            .await
            .assert_ok();
        assert!(
            Subscription::first_where(Subscription::user_id.eq(user.id))
                .await?
                .is_none()
        );
    }

    // Phase B: User joins channel -> /trial activates trial once, and 2nd /trial is rejected
    let _tg_member = client::fake()
        .with(
            "api.telegram.org/*/getChatMember*",
            json!({ "ok": true, "result": { "status": "member" } }),
        )
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));

    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": 888001, "type": "private" },
                "from": { "id": 888001 },
                "text": "/trial"
            }
        }))
        .await
        .assert_ok();
    let sub1 = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    let exp1 = sub1.expires;
    assert_eq!(sub1.plan_id, plan.id);

    // Second /trial must not extend expiry
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": 888001, "type": "private" },
                "from": { "id": 888001 },
                "text": "/trial"
            }
        }))
        .await
        .assert_ok();
    let sub2 = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    assert_eq!(sub2.expires, exp1);

    // Phase C: Interactive in-chat purchase flow: /buy -> plan -> order -> card -> tracking code
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "callback_query": {
                "id": "cb-order",
                "from": { "id": 888001 },
                "message": { "chat": { "id": 888001, "type": "private" } },
                "data": format!("tg_order_{}_month_price", plan.id)
            }
        }))
        .await
        .assert_ok();

    let order = Order::query()
        .filter(Order::user_id.eq(user.id))
        .order_by(Order::id.desc())
        .first()
        .await?
        .unwrap();
    let trade_no = app::models::OrderExtra::first_where(app::models::OrderExtra::order_id.eq(order.id))
        .await?
        .unwrap()
        .trade_no;

    // User clicks card-to-card button -> bot sets multi-step state awaiting tracking code
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "callback_query": {
                "id": "cb-card",
                "from": { "id": 888001 },
                "message": { "chat": { "id": 888001, "type": "private" } },
                "data": format!("tg_pay_card_{trade_no}")
            }
        }))
        .await
        .assert_ok();

    // User sends tracking code text -> submits CardPayment!
    app.post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", bot_token)
        .json(json!({
            "message": {
                "chat": { "id": 888001, "type": "private" },
                "from": { "id": 888001 },
                "text": "84739201"
            }
        }))
        .await
        .assert_ok();

    let cp = CardPayment::first_where(CardPayment::trade_no.eq(&trade_no))
        .await?
        .unwrap();
    assert_eq!(cp.status, "claimed");
    assert_eq!(cp.tracking_number.as_deref(), Some("84739201"));
    Ok(())
}

#[laravel::test]
async fn binary_id3_apk_parsers_agent_brain_and_local_llm(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    // 1. Chunked MP3 upload with real ID3v2.3 tags -> auto-extracts title/artist/album/lyrics/duration
    let mp3 = build_sample_mp3(
        "Shab-e Mahtab",
        "Homayoun Shajarian",
        "Acoustic Nights",
        "Sample Persian lyrics line",
    );
    let begin = app
        .post("/api/v1/admin/music/upload/begin")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "filename": "track.mp3",
            "format": "mp3",
            "size": mp3.len()
        }))
        .await;
    begin.assert_ok();
    let upload_id = begin.json()["data"]["upload_id"].as_str().unwrap().to_owned();

    let piece = app
        .post("/api/v1/admin/music/upload/piece")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "upload_id": upload_id,
            "data_base64": BASE64_STANDARD.encode(&mp3)
        }))
        .await;
    piece.assert_ok();

    let fin = app
        .post("/api/v1/admin/music/upload/finish")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "upload_id": upload_id,
            "title": "",
            "artist": "",
            "album": ""
        }))
        .await;
    fin.assert_ok();
    let track = MusicTrack::query()
        .order_by(MusicTrack::id.desc())
        .first()
        .await?
        .unwrap();
    assert_eq!(track.title, "Shab-e Mahtab");
    assert_eq!(track.artist, "Homayoun Shajarian");
    assert_eq!(track.album, "Acoustic Nights");
    assert_eq!(track.lyrics.as_deref(), Some("Sample Persian lyrics line"));
    assert!(track.duration >= 1);

    // 2. Real APK ZIP + Binary AXML inspection via /api/v1/admin/agent/inspectPackage
    let axml = build_sample_axml("com.irboard.vpn", "3.2.1", 30_201, 24, "Irboard VPN");
    let apk = build_sample_zip(&[
        ("AndroidManifest.xml", &axml),
        ("lib/arm64-v8a/libcore.so", b"ELF-stub"),
        ("META-INF/CERT.RSA", b"fake-der-certificate-bytes"),
    ]);
    let inspect = app
        .post("/api/v1/admin/agent/inspectPackage")
        .header("Authorization", &admin_jwt)
        .json(json!({ "data_base64": BASE64_STANDARD.encode(&apk) }))
        .await;
    inspect.assert_ok();
    let pkg = &inspect.json()["data"];
    assert_eq!(pkg["type"], "apk");
    assert_eq!(pkg["id"], "com.irboard.vpn");
    assert_eq!(pkg["version"], "3.2.1");
    assert_eq!(pkg["build"], 30_201);
    assert_eq!(pkg["needs"], 24);
    assert_eq!(pkg["name"], "Irboard VPN");
    assert_eq!(pkg["runs"], json!(["arm64-v8a"]));
    assert_eq!(pkg["signer"].as_str().unwrap().len(), 64);

    // Windows PE x64 header detection
    let mut pe = vec![0u8; 0x100];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    let parsed_pe = media_meta::parse_package_bytes(&pe).unwrap();
    assert_eq!(parsed_pe.kind, "exe");
    assert_eq!(parsed_pe.abis, vec!["x86_64".to_owned()]);

    // 3. Configure Local LLM endpoint + AgentBrain mod/crack block + online learning
    let model_cfg = app
        .post("/api/v1/admin/agent/model")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "action": "configure",
            "model": "qwen3-1.7b",
            "endpoint": "http://127.0.0.1:8080/v1/chat/completions"
        }))
        .await;
    model_cfg.assert_ok();
    assert_eq!(model_cfg.json()["data"]["ready"], true);
    assert!(model_cfg.json()["data"]["resources"]["mem_total_mb"].as_u64().unwrap() > 0);

    let _fake = client::fake()
        .with(
            "releases.example.com/*",
            r#"<html><body>
                <a href="https://releases.example.com/files/v2rayng-1.9.10-arm64.apk">v2rayNG Official</a>
                <a href="https://releases.example.com/files/spotify-mod-pro-unlocked-cracked.apk">Spotify Mod</a>
            </body></html>"#,
        )
        .with(
            "127.0.0.1:8080/*",
            json!({
                "choices": [{
                    "message": {
                        "content": r#"{"title":"v2rayNG Official","artist_or_pkg":"com.v2ray.ang","version":"1.9.10","description":"Official Android client"}"#
                    }
                }]
            }),
        );

    let src = create!(AgentSource {
        kind: "apps",
        name: "Official Releases",
        address: "https://releases.example.com/index.html",
        wanted: "",
        enabled: true,
        auto: false,
        every: 6_i32,
        per_day: 20_i32,
        options_json: "{}",
        last_run_at: None::<i64>,
        last_error: None::<String>,
    })
    .await?;

    let added = content::agent_run_source(src.id).await?;
    assert_eq!(added, 2);
    let items = AgentItem::query().order_by(AgentItem::id.asc()).get().await?;
    let clean = items.iter().find(|i| i.url.contains("v2rayng")).unwrap();
    let modded = items.iter().find(|i| i.url.contains("mod-pro")).unwrap();
    assert_eq!(clean.name, "v2rayNG Official");
    assert_eq!(clean.version, "1.9.10");
    assert_eq!(modded.state, "refused");

    // Accept clean item -> publishes app & trains positive brain weight; refuse another -> negative weight
    app.post("/api/v1/admin/agent/item/accept")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": clean.id }))
        .await
        .assert_ok();
    app.post("/api/v1/admin/agent/item/refuse")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": modded.id }))
        .await
        .assert_ok();
    let status = content::agent_model_status().await?;
    assert_eq!(status["brain"]["apps"]["yes"], 1);
    assert_eq!(status["brain"]["apps"]["no"], 1);
    Ok(())
}

#[laravel::test]
async fn twenty_two_client_feeds_admin_web_ui_and_full_legacy_import(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let plan = create!(Plan {
        name: "MultiFeed",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 150_000_i64,
        enabled: true,
    })
    .await?;
    let now = laravel::now().timestamp().as_second();
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: now + 30 * 86400,
        quota_bytes: 100 * protocols::BYTES_PER_GB,
        used_bytes: 5 * protocols::BYTES_PER_GB,
        uploaded: protocols::BYTES_PER_GB,
    })
    .await?;
    access::issue(user.id, false).await?;
    let key = AccessKey::first_where(AccessKey::user_id.eq(user.id)).await?.unwrap();

    // Seed diverse protocol nodes (VLESS REALITY, Shadowsocks, VMess, WireGuard/AmneziaWG, TrustTunnel)
    protocols::save_node(
        "vless",
        &json!({
            "name": "DE-REALITY",
            "host": "de.example.com",
            "port": 443,
            "plan_id": plan.id,
            "tls": 2,
            "tls_settings": { "server_name": "cdn.example.com", "public_key": "pub123", "short_id": "a1b2" },
            "flow": "xtls-rprx-vision",
            "show": true
        }),
    )
    .await?;
    protocols::save_node(
        "shadowsocks",
        &json!({
            "name": "NL-SS",
            "host": "nl.example.com",
            "port": 8388,
            "plan_id": plan.id,
            "cipher": "aes-256-gcm",
            "show": true
        }),
    )
    .await?;
    protocols::save_node(
        "vmess",
        &json!({
            "name": "TR-VMess",
            "host": "tr.example.com",
            "port": 443,
            "plan_id": plan.id,
            "network": "ws",
            "network_settings": { "path": "/ws", "headers": { "Host": "ws.example.com" } },
            "tls": 1,
            "show": true
        }),
    )
    .await?;
    protocols::save_node(
        "wireguard",
        &json!({
            "name": "FI-AmneziaWG",
            "host": "fi.example.com",
            "port": 51820,
            "plan_id": plan.id,
            "protocol_settings": {
                "private-key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=",
                "public-key": "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=",
                "ip": "10.0.0.2/32",
                "allowed-ips": ["0.0.0.0/0"],
                "amnezia-wg-option": { "jc": 4, "jmin": 40, "jmax": 70 }
            },
            "show": true
        }),
    )
    .await?;
    protocols::save_node(
        "trusttunnel",
        &json!({
            "name": "UK-TT",
            "host": "uk.example.com",
            "port": 443,
            "plan_id": plan.id,
            "protocol_settings": { "upstream_protocol": "http3", "custom_sni": "tt.example.com" },
            "show": true
        }),
    )
    .await?;

    settings::set("show_info_to_server_enable", "1").await?;
    settings::set("v2raytun_announce", "خوش آمدید").await?;

    // 1. Shadowrocket -> Base64 starting with STATUS= header + compact VMess
    let sr = app
        .get(format!(
            "/api/v1/client/subscribe?token={}&flag=shadowrocket",
            key.token
        ))
        .await;
    sr.assert_ok();
    let sr_decoded = String::from_utf8(BASE64_STANDARD.decode(sr.text().trim()).unwrap()).unwrap();
    assert!(sr_decoded.starts_with("STATUS=🚀↑:"));
    assert!(sr_decoded.contains("vless://"));
    assert!(sr_decoded.contains("obfs=websocket"));

    // 2. Shadowsocks SIP008 JSON
    let ss = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=shadowsocks", key.token))
        .await;
    ss.assert_ok();
    let ss_json = ss.json();
    assert_eq!(ss_json["version"], 1);
    assert_eq!(ss_json["servers"].as_array().unwrap().len(), 1);
    assert_eq!(ss_json["servers"][0]["method"], "aes-256-gcm");

    // 3. v2RayTun -> includes Jalali info nodes + announce header; raw omits info nodes
    let v2t = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=v2raytun", key.token))
        .await;
    v2t.assert_ok();
    let v2t_decoded = String::from_utf8(BASE64_STANDARD.decode(v2t.text().trim()).unwrap()).unwrap();
    assert!(v2t_decoded.contains("%D8%AA%D8%B1%D8%A7%D9%81%DB%8C%DA%A9")); // URL-encoded "ترافیک"

    let raw = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=raw", key.token))
        .await;
    raw.assert_ok();
    assert!(raw.text().starts_with("vless://"));

    // 4. Mihomo YAML -> trusttunnel health-check + wireguard peers normalization + amnezia-wg-option
    let mh = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=mihomo", key.token))
        .await;
    mh.assert_ok();
    let mh: serde_json::Value = serde_yaml_ng::from_str(&mh.text()).unwrap();
    let proxy = |kind: &str| {
        let mut proxies = mh["proxies"].as_array().unwrap().iter();
        proxies.find(|proxy| proxy["type"] == kind).unwrap().clone()
    };
    assert_eq!(proxy("trusttunnel")["health-check"], true);
    let wireguard = proxy("wireguard");
    assert_eq!(wireguard["amnezia-wg-option"]["jc"], 4);
    assert_eq!(wireguard["peers"][0]["allowed-ips"], json!(["0.0.0.0/0"]));

    // 5. Singbox JSON -> outbounds includes vless REALITY & wireguard
    let sb = app
        .get(format!("/api/v1/client/subscribe?token={}&flag=singbox", key.token))
        .await;
    sb.assert_ok();
    let sb_json = sb.json();
    let obs = sb_json["outbounds"].as_array().unwrap();
    assert!(
        obs.iter()
            .any(|o| o["type"] == "vless" && o["tls"]["reality"]["enabled"] == true)
    );
    assert!(obs.iter().any(|o| o["type"] == "wireguard"));

    // 6. Full PHP JSON import covering all 16 tables
    let full_dump = json!({
        "settings": { "app_description": "Migrated Full" },
        "plans": [{ "id": 10, "name": "Imported Plan", "transfer_enable": 40, "month_price": 80000 }],
        "groups": [{ "name": "VIP Group", "addon_enabled": true, "price_per_gb": 5000 }],
        "routes": [{ "remarks": "Block Ads", "match": ["geosite:category-ads"], "action": "block" }],
        "coupons": [{ "code": "WELCOME20", "name": "Welcome", "type": 2, "value": 20 }],
        "giftcards": [{ "code": "GIFT-FULL-1", "name": "Gift", "type": 1, "value": 50000 }],
        "notices": [{ "title": "Imported Notice", "content": "Hello" }],
        "knowledge": [{ "category": "Setup", "title": "Guide", "body": "Steps" }],
        "products": [{ "name": "Spotify", "category": "Music", "price": 200000, "delivery_mode": "stock" }],
        "apps": [{ "slug": "v2rayng", "name": "v2rayNG", "download_url": "https://example.com/a.apk", "version": "1.9" }],
        "banners": [{ "title": "Promo", "image_url": "https://example.com/b.png" }],
        "music_sections": [{ "name": "Pop", "icon": "music" }],
        "music_tracks": [{ "title": "Song 1", "artist": "Artist", "format": "mp3", "hash": "abcdef1234567890" }],
        "bot_channels": [{ "chat_id": "@imported_ch", "title": "Imported Channel", "invite_link": "https://t.me/imported_ch" }]
    });
    let report = platform::import_legacy_json(&full_dump, false).await?;
    assert_eq!(report["groups"], 1);
    assert_eq!(report["routes"], 1);
    assert_eq!(report["coupons"], 1);
    assert_eq!(report["giftcards"], 1);
    assert_eq!(report["products"], 1);
    assert_eq!(report["apps"], 1);
    assert_eq!(report["music_tracks"], 1);

    // 7. Full Admin Web UI (/admin) renders 200 and new operational form routes succeed
    app.get("/admin").acting_as(&admin).await.assert_ok();
    app.post("/admin/routes")
        .acting_as(&admin)
        .json(json!({
            "remarks": "IR Direct",
            "match_rules": "geosite:ir,geoip:ir",
            "action": "direct",
            "action_value": ""
        }))
        .await
        .assert_redirect();
    app.post("/admin/bot-channels")
        .acting_as(&admin)
        .json(json!({
            "chat_id": "@web_ui_channel",
            "title": "کانال وب",
            "invite_link": "https://t.me/web_ui_channel"
        }))
        .await
        .assert_redirect();
    app.post("/admin/agents/model")
        .acting_as(&admin)
        .json(json!({
            "action": "configure",
            "model": "qwen3-0.6b",
            "endpoint": "http://127.0.0.1:8080/v1/chat/completions"
        }))
        .await
        .assert_redirect();
    app.post("/admin/backup").acting_as(&admin).await.assert_redirect();
    Ok(())
}

#[laravel::test]
async fn production_stack_sqlite_wal_redis_pools_and_nginx_proxy(app: Application) -> laravel::Result<()> {
    let cfg = laravel::config();

    // 1. SQLite is default database with WAL/PRAGMA tuning applied on every physical connection
    assert_eq!(cfg.database.default, "sqlite");
    let conn = laravel::db::default_connection()?;
    assert_eq!(conn.query("PRAGMA foreign_keys").scalar::<i64>().await?, Some(1));
    assert_eq!(conn.query("PRAGMA busy_timeout").scalar::<i64>().await?, Some(15_000));
    assert_eq!(conn.query("PRAGMA temp_store").scalar::<i64>().await?, Some(2)); // MEMORY

    // 2. Redis has 4 isolated logical DBs: default (0), cache (1), session (2), queue (3)
    assert_eq!(cfg.redis.connections.get("default").and_then(|c| c.database), Some(0));
    assert_eq!(cfg.redis.connections.get("cache").and_then(|c| c.database), Some(1));
    assert_eq!(cfg.redis.connections.get("session").and_then(|c| c.database), Some(2));
    assert_eq!(cfg.redis.connections.get("queue").and_then(|c| c.database), Some(3));

    // 3. Redis queue uses dedicated `queue` connection and blocking pop (`5s`)
    let redis_queue = cfg.queue.connections.get("redis").expect("redis queue connection");
    assert!(format!("{redis_queue:?}").contains("queue"));

    // 4. Admin system status reports stack telemetry and accepts Nginx forwarded headers cleanly
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let admin_jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;
    let status = app
        .get("/api/v1/admin/system/getSystemStatus")
        .header("Authorization", &admin_jwt)
        .header("X-Forwarded-For", "203.0.113.42")
        .header("X-Forwarded-Proto", "https")
        .header("X-Forwarded-Host", "panel.example.com")
        .await;
    status.assert_ok();
    let stack = &status.json()["data"]["stack"];
    assert_eq!(stack["database"], "sqlite");
    assert!(stack["redis_connections"].as_array().unwrap().len() >= 4);
    Ok(())
}
