use app::{
    models::{
        Administrator, AuditLog, CardPayment, Coupon, Giftcard, MailLog, MusicDownload, MusicLike, MusicSection,
        MusicSectionTrack, MusicTrack, Node, NodeExtra, Order, OrderExtra, Payment, Plan, Posting, ServerGroup, Ticket,
        TicketMessage, TunnelMap, User, UserProfile,
    },
    services::{auth_api, commerce, content, logging, payments::cards, platform, protocols, settings},
};
use axum::http::HeaderMap;
use laravel::{hash, model::create, testing::prelude::*};

async fn make_user(name: &str, email: &str, is_admin: bool, is_staff: bool) -> laravel::Result<(User, String)> {
    let pw = hash::make("SecretPass123!").await?;
    let user = create!(User {
        name,
        email,
        password: &pw,
    })
    .await?;
    let mut prof = auth_api::ensure_profile(user.id).await?;
    if is_staff {
        laravel::model::update!(prof { is_staff: true }).await?;
    }
    if is_admin {
        create!(Administrator { user_id: user.id }).await?;
    }
    auth_api::ensure_access_key(user.id).await?;
    let (jwt, _key, _created) = auth_api::issue_session(&user, &HeaderMap::new()).await?;
    Ok((user, jwt))
}

#[laravel::test]
async fn audit_log_middleware_and_logging_endpoints(app: Application) -> laravel::Result<()> {
    let (_admin, admin_jwt) = make_user("Admin", "audit-admin@example.com", true, false).await?;
    let (_member, member_jwt) = make_user("Member", "audit-member@example.com", false, false).await?;

    // 1. Unauthorized admin hit is logged with channel=security, level=WARN
    app.get("/api/v1/admin/system/getSystemStatus")
        .header("Authorization", &member_jwt)
        .await
        .assert_status(403);

    // 2. Mutating admin call is logged with channel=audit, level=INFO
    app.post("/api/v1/admin/system/clearCache")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();

    // 3. Chunked music upload piece is excluded from audit_logs
    let _ = app
        .post("/api/v1/admin/music/upload/piece")
        .header("Authorization", &admin_jwt)
        .json(json!({ "upload_id": "nonexistent", "index": 0, "data": "" }))
        .await;

    let logs = AuditLog::query().get().await?;
    assert!(
        logs.iter()
            .any(|l| l.channel == "security" && l.level == "WARN" && l.status == 403),
        "expected 403 security warning log"
    );
    assert!(
        logs.iter()
            .any(|l| l.channel == "audit" && l.uri.contains("clearCache")),
        "expected mutating admin audit log"
    );
    assert!(
        !logs.iter().any(|l| l.uri.contains("music/upload/piece")),
        "chunked upload piece must be skipped by AuditLogMiddleware"
    );

    // 4. Add an ERROR log & mail log, then test filtering + PHP FilterScope + clear
    logging::record_log(logging::LogEntry {
        user_id: Some(1),
        level: "ERROR",
        channel: "error",
        title: "BOOM_TEST_TOKEN",
        host: "localhost",
        method: "POST",
        uri: "/api/v1/test?token=supersecret",
        ip: "127.0.0.1",
        status: 500,
        detail: "Simulated failure",
        data: Some(&json!({ "password": "plain-password", "note": "ok" })),
        context: Some(&json!({ "trace": "line1" })),
    })
    .await;

    // Verify redaction
    let err_row = AuditLog::first_where(AuditLog::title.eq("BOOM_TEST_TOKEN"))
        .await?
        .expect("error log row stored");
    assert!(err_row.uri.contains("token=[REDACTED]"));
    assert!(!err_row.uri.contains("supersecret"));
    assert!(err_row.data.contains("[REDACTED]"));
    assert!(!err_row.data.contains("plain-password"));

    create!(MailLog {
        email: "alice@example.com",
        subject: "Welcome",
        template: "welcome",
        error: None::<String>,
    })
    .await?;
    create!(MailLog {
        email: "bob@example.com",
        subject: "Reset",
        template: "verify",
        error: Some("SMTP timeout".to_owned()),
    })
    .await?;

    // FilterScope style query
    let filtered = app
        .get("/api/v1/admin/system/getSystemLog?filter[0][key]=level&filter[0][condition]=in&filter[0][value]=ERROR&search=BOOM_TEST&page_size=10&current=1")
        .header("Authorization", &admin_jwt)
        .await;
    filtered.assert_ok();
    let fjson = filtered.json();
    assert_eq!(fjson["total"].as_u64(), Some(1));
    assert_eq!(fjson["data"][0]["level"], "ERROR");

    // Mail logs filter
    let mlogs = app
        .get("/api/v1/admin/system/getMailLog?status=error&page_size=10")
        .header("Authorization", &admin_jwt)
        .await;
    mlogs.assert_ok();
    assert_eq!(mlogs.json()["total"].as_u64(), Some(1));
    assert_eq!(mlogs.json()["data"][0]["email"], "bob@example.com");

    // Log files endpoint
    let lfiles = app
        .get("/api/v1/admin/system/getLogFiles")
        .header("Authorization", &admin_jwt)
        .await;
    lfiles.assert_ok();
    assert!(lfiles.json()["data"]["files"].is_array());

    // Prune helper
    let prune = logging::prune_old_logs(30, 60).await?;
    assert!(prune.get("audit_logs_deleted").is_some());

    // Clear system logs
    app.post("/api/v1/admin/system/clearSystemLog")
        .header("Authorization", &admin_jwt)
        .json(json!({ "target": "system" }))
        .await
        .assert_ok();
    // AuditLogMiddleware logs clearSystemLog itself, so only that 1 row should remain (or fewer than before)
    let remaining = AuditLog::query().count().await?;
    assert!(remaining <= 1, "expected system logs cleared, remaining={remaining}");

    Ok(())
}

#[laravel::test]
async fn staff_idor_protection_and_own_subuser_access(app: Application) -> laravel::Result<()> {
    let (admin, _admin_jwt) = make_user("RootAdmin", "idor-admin@example.com", true, false).await?;
    let (staff_a, staff_a_jwt) = make_user("StaffA", "staff-a@example.com", false, true).await?;
    let (staff_b, _staff_b_jwt) = make_user("StaffB", "staff-b@example.com", false, true).await?;
    let (outsider, _outsider_jwt) = make_user("Outsider", "outsider@example.com", false, false).await?;
    let (owned, _owned_jwt) = make_user("Owned", "owned@example.com", false, false).await?;

    let mut owned_prof = auth_api::ensure_profile(owned.id).await?;
    laravel::model::update!(owned_prof {
        invite_user_id: Some(staff_a.id as i64)
    })
    .await?;

    let outsider_ticket = create!(Ticket {
        user_id: outsider.id,
        subject: "Outsider secret",
        level: 1_i32,
        closed: false,
    })
    .await?;
    let owned_ticket = create!(Ticket {
        user_id: owned.id,
        subject: "Owned help",
        level: 1_i32,
        closed: false,
    })
    .await?;

    // Staff A MUST be blocked (403) from admin, other staff, and outsider
    for (target_id, target_email) in [
        (admin.id, admin.email.as_str()),
        (staff_b.id, staff_b.email.as_str()),
        (outsider.id, outsider.email.as_str()),
    ] {
        app.get(format!("/api/v1/staff/user/getUserInfoById?id={target_id}"))
            .header("Authorization", &staff_a_jwt)
            .await
            .assert_status(403);
        app.post("/api/v1/staff/user/ban")
            .header("Authorization", &staff_a_jwt)
            .json(json!({ "id": target_id }))
            .await
            .assert_status(403);
        app.post("/api/v1/staff/user/update")
            .header("Authorization", &staff_a_jwt)
            .json(json!({ "id": target_id, "remarks": "hacked" }))
            .await
            .assert_status(403);
        app.post("/api/v1/staff/user/sendMail")
            .header("Authorization", &staff_a_jwt)
            .json(json!({ "email": target_email, "subject": "spam", "content": "x" }))
            .await
            .assert_status(403);
    }

    // Staff A cannot read/reply/close outsider ticket
    app.get(format!("/api/v1/staff/ticket/fetch?id={}", outsider_ticket.id))
        .header("Authorization", &staff_a_jwt)
        .await
        .assert_status(403);
    app.post("/api/v1/staff/ticket/reply")
        .header("Authorization", &staff_a_jwt)
        .json(json!({ "id": outsider_ticket.id, "message": "nope" }))
        .await
        .assert_status(403);
    app.post("/api/v1/staff/ticket/close")
        .header("Authorization", &staff_a_jwt)
        .json(json!({ "id": outsider_ticket.id }))
        .await
        .assert_status(403);

    // Staff A CAN inspect, mail, and manage their own invited sub-user and ticket
    app.get(format!("/api/v1/staff/user/getUserInfoById?id={}", owned.id))
        .header("Authorization", &staff_a_jwt)
        .await
        .assert_ok();
    app.post("/api/v1/staff/user/sendMail")
        .header("Authorization", &staff_a_jwt)
        .json(json!({ "email": owned.email, "subject": "Hi", "content": "Welcome!" }))
        .await
        .assert_ok();
    app.get(format!("/api/v1/staff/ticket/fetch?id={}", owned_ticket.id))
        .header("Authorization", &staff_a_jwt)
        .await
        .assert_ok();
    app.post("/api/v1/staff/ticket/reply")
        .header("Authorization", &staff_a_jwt)
        .json(json!({ "id": owned_ticket.id, "message": "Got it!" }))
        .await
        .assert_ok();
    app.post("/api/v1/staff/ticket/close")
        .header("Authorization", &staff_a_jwt)
        .json(json!({ "id": owned_ticket.id }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn unified_secure_path_and_csrf_exempt_payment_notify(app: Application) -> laravel::Result<()> {
    let (admin, admin_jwt) = make_user("SecAdmin", "sec-admin@example.com", true, false).await?;

    // Set custom secure_path (should immediately invalidate cache)
    settings::set("secure_path", "secret-panel-99").await?;

    // Old /admin and /api/v1/admin/* return 404
    app.get("/api/v1/admin/system/getSystemStatus")
        .header("Authorization", &admin_jwt)
        .await
        .assert_status(404);
    app.get("/admin").acting_as(&admin).await.assert_status(404);

    // Custom /api/v1/secret-panel-99/* and /secret-panel-99 work
    app.get("/api/v1/secret-panel-99/system/getSystemStatus")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();
    app.get("/secret-panel-99").acting_as(&admin).await.assert_ok();

    // Reset back to admin & verify cache invalidated immediately
    settings::set("secure_path", "admin").await?;
    app.get("/api/v1/admin/system/getSystemStatus")
        .header("Authorization", &admin_jwt)
        .await
        .assert_ok();

    // Payment gateway notify POST on legacy web route is CSRF-exempt
    let gw = create!(Payment {
        uuid: "test-gw-uuid-123",
        payment: "zibal",
        name: "Test Zibal",
        icon: None::<String>,
        config_json: "{}",
        notify_domain: None::<String>,
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
        enable: true,
        sort: 0_i32,
    })
    .await?;
    let resp = app
        .post(format!("/payment/notify/{}/{}", gw.payment, gw.uuid))
        .json(json!({ "trackId": "999999" }))
        .await;
    assert_ne!(resp.status(), 419, "legacy payment notify must be CSRF-exempt");

    Ok(())
}

#[laravel::test]
async fn cascade_deletes_and_card_verify_different_tx(app: Application) -> laravel::Result<()> {
    let (admin, _admin_jwt) = make_user("CascAdmin", "casc-admin@example.com", true, false).await?;
    let (buyer, _buyer_jwt) = make_user("Buyer", "buyer@example.com", false, false).await?;

    let plan = create!(Plan {
        name: "CascadePlan",
        quota_gib: 50_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    let grp = create!(ServerGroup {
        name: "CascadeGrp",
        addon_enabled: false,
        price_per_gb: 0_i64,
        addon_note: "",
    })
    .await?;
    let node = protocols::save_node(
        "vless",
        &json!({
            "name": "CascNode",
            "host": "n.example.com",
            "port": 443,
            "plan_id": plan.id,
            "group_ids": [grp.id],
        }),
    )
    .await?;
    protocols::register_tunnel(node.node.id, "n.example.com", "1.2.3.4").await?;

    protocols::drop_node(node.node.id).await?;
    assert!(Node::find(node.node.id).await?.is_none());
    assert!(
        NodeExtra::first_where(NodeExtra::node_id.eq(node.node.id))
            .await?
            .is_none()
    );
    assert!(
        TunnelMap::first_where(TunnelMap::node_id.eq(node.node.id))
            .await?
            .is_none()
    );

    protocols::drop_server_group(grp.id).await?;
    assert!(ServerGroup::find(grp.id).await?.is_none());

    let now = laravel::now().timestamp().as_second();
    let coupon = create!(Coupon {
        code: "CASC10",
        name: "Casc",
        coupon_type: 2_i32,
        value: 10_i64,
        show: true,
        limit_use: Some(10_i32),
        limit_use_with_user: Some(1_i32),
        limit_plan_ids: "[]",
        limit_period: "[]",
        owner_user_id: None::<i64>,
        is_gift: false,
        gift_plan_id: None::<i64>,
        gift_period: None::<String>,
        gift_custom_snapshot: None::<String>,
        used_count: 0_i32,
        started_at: now - 10,
        ended_at: now + 3600,
    })
    .await?;
    commerce::drop_coupon(coupon.id).await?;
    assert!(Coupon::find(coupon.id).await?.is_none());

    let gc = create!(Giftcard {
        code: "GC-CASC",
        name: "CascGC",
        card_type: 1_i32,
        value: 10_000_i64,
        plan_id: None::<i64>,
        limit_use: 1_i32,
        used_count: 0_i32,
        started_at: now - 10,
        ended_at: now + 3600,
    })
    .await?;
    commerce::drop_giftcard(gc.id).await?;
    assert!(Giftcard::find(gc.id).await?.is_none());

    let sec = create!(MusicSection {
        name: "CascSec",
        icon: "",
        image: None::<String>,
        color: None::<String>,
        show: true,
        sort: 0_i32,
    })
    .await?;
    let track = create!(MusicTrack {
        title: "Track1",
        artist: "A",
        album: "",
        hash: "abc123casc",
        format: "mp3",
        size: 0_i64,
        duration: 10_i32,
        cover: None::<String>,
        color: None::<String>,
        lyrics: None::<String>,
        stream_url: Some("https://cdn.example.com/1.mp3".to_owned()),
        show: true,
        play_count: 0_i64,
        like_count: 0_i64,
        download_count: 0_i64,
    })
    .await?;
    create!(MusicSectionTrack {
        section_id: sec.id,
        track_id: track.id,
        sort: 0_i32,
    })
    .await?;
    create!(MusicDownload {
        user_id: buyer.id,
        track_id: track.id,
        day: now - now % 86400,
    })
    .await?;
    create!(MusicLike {
        user_id: buyer.id,
        track_id: track.id,
    })
    .await?;
    content::drop_music_track(track.id).await?;
    assert!(MusicTrack::find(track.id).await?.is_none());
    assert!(
        MusicSectionTrack::query()
            .filter(MusicSectionTrack::track_id.eq(track.id))
            .count()
            .await?
            == 0
    );

    // Transactional card_verify_different: pays 120k for 100k order -> credits 20k surplus to wallet
    let order = create!(Order {
        user_id: buyer.id,
        plan_id: plan.id,
        name: &plan.name,
        amount: 100_000_i64,
        status: "pending",
    })
    .await?;
    create!(OrderExtra {
        order_id: order.id,
        trade_no: "CARD-TX-1",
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
        exchange_rate: 600_000_i64,
        source: "web",
        paid_at: None::<i64>,
        commission_status: 0_i32,
        commission_balance: 0_i64,
        invite_user_id: None::<i64>,
    })
    .await?;
    let cp = create!(CardPayment {
        order_id: order.id as i64,
        user_id: buyer.id,
        trade_no: "CARD-TX-1",
        expected_amount: 100_000_i64,
        paid_amount: None::<i64>,
        card_number: "6037991122334455",
        card_holder: "Test",
        tracking_number: Some("123456".to_owned()),
        tracking_fingerprint: None::<String>,
        amount_fingerprint: None::<String>,
        receipt_path: None::<String>,
        receipt_file_id: None::<String>,
        status: "claimed",
        duplicate_warning: false,
        reject_reason: None::<String>,
        claimed_at: Some(now),
        verified_at: None::<i64>,
        verified_by: None::<i64>,
        expires_at: now + 3600,
    })
    .await?;
    cards::verify_amount(admin.id, cp.id, 120_000_i64).await?;
    assert_eq!(CardPayment::find(cp.id).await?.unwrap().status, "verified_excess");
    assert_eq!(Order::find(order.id).await?.unwrap().status, "paid");
    let postings = Posting::query().filter(Posting::user_id.eq(buyer.id)).get().await?;
    let bal: i64 = postings.iter().map(|p| p.amount).sum();
    assert_eq!(bal, 20_000_i64, "surplus should be credited to wallet");

    // Admin banner XSS check via Web Admin
    let xss = app
        .post("/admin/banners")
        .acting_as(&admin)
        .json(json!({
            "title": "Bad",
            "image_url": "javascript:alert(1)",
            "link_url": "javascript:alert(2)"
        }))
        .await;
    assert!(xss.status().as_u16() >= 400, "javascript: URL must be rejected");

    // Drop user cascades cleanly
    let t = create!(Ticket {
        user_id: buyer.id,
        subject: "Bye",
        level: 1_i32,
        closed: false,
    })
    .await?;
    create!(TicketMessage {
        user_id: buyer.id,
        ticket_id: t.id,
        message: "msg",
    })
    .await?;
    platform::drop_user(admin.id, buyer.id).await?;
    assert!(User::find(buyer.id).await?.is_none());
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(buyer.id))
            .await?
            .is_none()
    );
    assert!(Ticket::find(t.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn admin_api_and_web_coherence_actions(app: Application) -> laravel::Result<()> {
    let (admin, admin_jwt) = make_user("FullAdmin", "full-admin@example.com", true, false).await?;
    let (user, _user_jwt) = make_user("Regular", "regular@example.com", false, false).await?;

    // 1. botSetting fetch/save
    app.post("/api/v1/admin/botSetting/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "bot_enabled": "1", "telegram_bot_username": "IrboardTestBot" }))
        .await
        .assert_ok();
    let bs = app
        .get("/api/v1/admin/botSetting/fetch")
        .header("Authorization", &admin_jwt)
        .await;
    bs.assert_ok();
    assert_eq!(bs.json()["data"]["bot_enabled"], "1");
    assert_eq!(bs.json()["data"]["telegram_bot_username"], "IrboardTestBot");

    // 2. group-pricing save without `name`
    let grp = create!(ServerGroup {
        name: "AddonGrp",
        addon_enabled: false,
        price_per_gb: 0_i64,
        addon_note: "",
    })
    .await?;
    app.post("/api/v1/admin/group-pricing/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "group_id": grp.id, "addon_enabled": true, "price_per_gb": 5000 }))
        .await
        .assert_ok();
    assert_eq!(ServerGroup::find(grp.id).await?.unwrap().price_per_gb, 5000);

    // 3. staff/tree
    let st = app
        .get("/api/v1/admin/staff/tree")
        .header("Authorization", &admin_jwt)
        .await;
    st.assert_ok();
    assert!(st.json()["data"]["admins"].is_array());
    assert!(st.json()["data"]["orphan_staff"].is_array());

    // 4. order/assign & order/detail
    let plan = create!(Plan {
        name: "AssignPlan",
        quota_gib: 20_i64,
        months: 1_i32,
        price: 50_000_i64,
        enabled: true,
    })
    .await?;
    let assigned = app
        .post("/api/v1/admin/order/assign")
        .header("Authorization", &admin_jwt)
        .json(json!({ "email": user.email, "plan_id": plan.id, "period": "month_price", "mark_paid": true }))
        .await;
    assigned.assert_ok();
    let trade_no = assigned.json()["data"].as_str().unwrap().to_owned();
    let detail = app
        .post("/api/v1/admin/order/detail")
        .header("Authorization", &admin_jwt)
        .json(json!({ "trade_no": trade_no }))
        .await;
    detail.assert_ok();
    assert_eq!(detail.json()["data"]["extra"]["trade_no"], trade_no);

    // 5. getSystemStatus & getQueueStats
    let sys = app
        .get("/api/v1/admin/system/getSystemStatus")
        .header("Authorization", &admin_jwt)
        .await;
    sys.assert_ok();
    assert_eq!(sys.json()["data"]["engine"], "laravel-rust");
    let qs = app
        .get("/api/v1/admin/system/getQueueStats")
        .header("Authorization", &admin_jwt)
        .await;
    qs.assert_ok();
    assert!(qs.json()["data"]["queue_depths"].is_object());

    // 6. SendMailJob queue dispatch (sync in test env)
    auth_api::queue_plain_mail("queued@example.com", "Queued Subject", "Body", "test").await?;
    assert!(
        MailLog::first_where(MailLog::email.eq("queued@example.com"))
            .await?
            .is_some()
    );

    // 7. Web Admin actions: bulk settings, plan save/toggle, logs clear, CSV export
    app.post("/admin/settings/bulk")
        .acting_as(&admin)
        .json(json!({ "app_name": "Irboard Pro", "currency_symbol": "تومان" }))
        .await
        .assert_redirect();
    assert_eq!(settings::get_or("app_name", "").await?, "Irboard Pro");

    app.post("/admin/plans")
        .acting_as(&admin)
        .json(json!({ "name": "WebPlan", "quota_gib": 30, "months": 1, "month_price": 75000 }))
        .await
        .assert_redirect();
    let web_plan = Plan::first_where(Plan::name.eq("WebPlan"))
        .await?
        .expect("web plan created");
    app.post(format!("/admin/plans/{}/toggle", web_plan.id))
        .acting_as(&admin)
        .await
        .assert_redirect();
    assert!(!Plan::find(web_plan.id).await?.unwrap().enabled);

    app.post("/admin/logs/clear")
        .acting_as(&admin)
        .json(json!({ "target": "mail" }))
        .await
        .assert_redirect();

    let csv_resp = app.get("/admin/users/export.csv").acting_as(&admin).await;
    csv_resp.assert_ok();
    assert!(csv_resp.text().contains("full-admin@example.com"));

    // 8. User POST /invites/custom-order
    settings::set("custom_plan_enable", "1").await?;
    settings::set("custom_plan_base_usd", "2").await?;
    settings::set("custom_plan_min_gb", "10").await?;
    settings::set("custom_plan_max_gb", "500").await?;
    settings::set("custom_plan_min_days", "7").await?;
    settings::set("custom_plan_max_days", "365").await?;
    app.post("/invites/custom-order")
        .acting_as(&user)
        .json(json!({ "volume_gb": 50, "days": 30 }))
        .await
        .assert_redirect();
    let custom_orders = Order::query().filter(Order::user_id.eq(user.id)).get().await?;
    assert!(custom_orders.len() >= 2, "expected assigned + custom order");

    Ok(())
}
