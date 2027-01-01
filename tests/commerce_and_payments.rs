use app::{
    models::{Administrator, CardPayment, OrderExtra, Payment, Plan, Posting, Subscription, User},
    services::{auth_api, billing, commissions, delivery, payments, settings},
};
use axum::http::HeaderMap;
use laravel::{http::client, model::create, testing::prelude::*};

#[laravel::test]
async fn custom_plan_gift_reserved_coupons_giftcards_invites_and_loyalty(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let referrer = User::factory().create().await?;
    let buyer = User::factory().create().await?;
    let friend = User::factory().create().await?;

    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let ref_jwt = auth_api::issue_session(&referrer, &empty).await?.0;
    let buyer_jwt = auth_api::issue_session(&buyer, &empty).await?.0;
    let friend_jwt = auth_api::issue_session(&friend, &empty).await?.0;

    // Enable loyalty, custom plans, and referral commission
    settings::set("loyalty_enable", "1").await?;
    settings::set("loyalty_toman_per_point", "100").await?;
    settings::set("loyalty_gb_points", "10").await?;
    settings::set("invite_commission", "10").await?;

    // Link buyer under referrer
    let mut buyer_prof = auth_api::ensure_profile(buyer.id).await?;
    laravel::model::update!(buyer_prof {
        invite_user_id: Some(referrer.id as i64),
    })
    .await?;

    // Create invite code for referrer
    app.get("/api/v1/user/invite/save")
        .header("Authorization", &ref_jwt)
        .await
        .assert_ok();

    // Create a plan
    let plan = create!(Plan {
        name: "Gold",
        quota_gib: 50_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;

    // Create 20% coupon
    app.post("/api/v1/admin/coupon/generate")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "OFF20",
            "code": "SAVE20",
            "type": 2,
            "value": 20,
            "limit_use": 10,
            "limit_use_with_user": 5,
            "started_at": 0,
            "ended_at": laravel::now().timestamp().as_second() + 86_400,
        }))
        .await
        .assert_ok();
    // A new one waits until it is switched on.
    let coupon = app::models::Coupon::first_where(app::models::Coupon::code.eq("SAVE20"))
        .await?
        .unwrap();
    assert!(!coupon.show);
    app.post("/api/v1/admin/coupon/show")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": coupon.id }))
        .await
        .assert_ok();

    // Credit buyer wallet generously
    create!(Posting {
        user_id: buyer.id,
        amount: 10_000_000_i64,
        reference: "seed-buyer",
    })
    .await?;

    // 1. Order with coupon -> pays 80,000 at the bank -> activates sub + loyalty points
    let o1 = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &buyer_jwt)
        .json(json!({
            "plan_id": plan.id,
            "period": "month_price",
            "coupon_code": "SAVE20",
            "use_wallet": false,
        }))
        .await;
    o1.assert_ok();
    let trade1 = o1.json()["data"].as_str().unwrap().to_owned();
    let paid = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade1))
        .await?
        .unwrap();
    payments::record_payment(paid.order_id, "bank-1").await?;

    // The referrer's 10% of 80,000 waits for three days, then goes to the wallet
    let earnings = async || {
        let inv = app
            .get("/api/v1/user/invite/fetch")
            .header("Authorization", &ref_jwt)
            .await;
        inv.assert_ok();
        inv.json()["data"]["stat"].take()
    };
    commissions::check().await?;
    assert_eq!(earnings().await, json!([1, 0, 8_000, 10, 0]));
    app.travel(73.hours());
    commissions::check().await?;
    assert_eq!(earnings().await, json!([1, 8_000, 0, 10, 8_000]));
    app.post("/api/v1/user/transfer")
        .header("Authorization", &ref_jwt)
        .json(json!({ "transfer_amount": 8_000 }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(referrer.id).await?, 8_000);

    // 2. Second order of a different plan -> queued as Reserved Plan!
    let plan2 = create!(Plan {
        name: "Diamond",
        quota_gib: 200_i64,
        months: 1_i32,
        price: 200_000_i64,
        enabled: true,
    })
    .await?;
    let o2 = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "plan_id": plan2.id, "period": "month_price" }))
        .await;
    o2.assert_ok();
    let trade2 = o2.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": trade2 }))
        .await
        .assert_ok();

    let reserved = app
        .get("/api/v1/user/reserved")
        .header("Authorization", &buyer_jwt)
        .await;
    reserved.assert_ok();
    assert_eq!(reserved.json()["data"].as_array().unwrap().len(), 1);

    // Expire active sub & run reserved plan activation
    let mut sub = Subscription::first_where(Subscription::user_id.eq(buyer.id))
        .await?
        .unwrap();
    laravel::model::update!(sub {
        expires: laravel::now().timestamp().as_second() - 10,
    })
    .await?;
    assert_eq!(delivery::activate_due().await?, 1);
    let sub_after = Subscription::first_where(Subscription::user_id.eq(buyer.id))
        .await?
        .unwrap();
    assert_eq!(sub_after.plan_id, plan2.id);

    // 3. Custom tailored plan quote -> gift order -> friend redeems gift coupon!
    let priced = app
        .post("/api/v1/admin/plan/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "35 GB",
            "transfer_enable": 35,
            "month_price": 90_000,
            "group_id": 1,
            "reset_traffic_method": 2,
            "show": 1,
        }))
        .await;
    priced.assert_ok();
    let priced = priced.json()["data"].clone();
    let page = app
        .get("/api/v1/admin/plan/custom/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .json()["data"]
        .clone();
    app.post("/api/v1/admin/plan/custom/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "settings_revision": page["settings_revision"],
            "source_revision": page["source_revision"],
            "configuration": {
                "enabled": true,
                "classifications": [{ "plan_id": priced, "quota_type": "finite_total" }],
                "references": [{ "plan_id": priced, "period": "month_price" }],
            },
        }))
        .await
        .assert_ok();
    let chart = app
        .get("/api/v1/user/plan/custom")
        .header("Authorization", &buyer_jwt)
        .await
        .json()["data"]
        .clone();
    let quote = app
        .post("/api/v1/user/plan/custom/quote")
        .header("Authorization", &buyer_jwt)
        .json(json!({
            "volume_gb": 40,
            "duration_days": 30,
            "is_gift": true,
            "pricing_revision": chart["pricing_revision"],
        }))
        .await;
    quote.assert_ok();
    let qtoken = quote.json()["data"]["quote_token"].as_str().unwrap().to_owned();

    let gift_order = app
        .post("/api/v1/user/order/saveCustomGift")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "quote_token": qtoken }))
        .await;
    gift_order.assert_ok();
    let gift_trade = gift_order.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "trade_no": gift_trade }))
        .await
        .assert_ok();
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&gift_trade))
        .await?
        .unwrap();
    let gift_coupon_id = extra.gift_coupon_id.expect("gift coupon issued") as u64;
    let gift_code = app::models::Coupon::find_or_fail(gift_coupon_id).await?.code;

    // Friend redeems gift coupon via redeemgiftcard -> activates 40 GiB subscription!
    app.post("/api/v1/user/redeemgiftcard")
        .header("Authorization", &friend_jwt)
        .json(json!({ "giftcard": gift_code }))
        .await
        .assert_ok();
    let friend_sub = Subscription::first_where(Subscription::user_id.eq(friend.id))
        .await?
        .expect("friend has subscription");
    assert_eq!(friend_sub.quota_bytes, 40 * 1073741824_i64);

    // 4. Loyalty info & redeem 1 GB
    let loy = app
        .get("/api/v1/user/loyalty/info")
        .header("Authorization", &buyer_jwt)
        .await;
    loy.assert_ok();
    assert!(loy.json()["data"]["points"].as_i64().unwrap() >= 10);
    app.post("/api/v1/user/loyalty/redeem")
        .header("Authorization", &buyer_jwt)
        .json(json!({ "type": "gb", "size": 1 }))
        .await
        .assert_ok();

    // 5. Admin Giftcard (type 1 = wallet credit) redeemed by friend
    let gc = app
        .post("/api/v1/admin/giftcard/generate")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "Welcome",
            "type": 1,
            "value": 55_000,
            "limit_use": 1,
            "started_at": 0,
            "ended_at": laravel::now().timestamp().as_second() + 86_400,
        }))
        .await;
    gc.assert_ok();
    let gc_code = app::models::Giftcard::first_where(app::models::Giftcard::name.eq("Welcome"))
        .await?
        .unwrap()
        .code;
    app.post("/api/v1/user/redeemgiftcard")
        .header("Authorization", &friend_jwt)
        .json(json!({ "giftcard": gc_code }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(friend.id).await?, 55_000);

    Ok(())
}

#[laravel::test]
async fn zibal_late_payment_and_card_to_card_flows(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let user_jwt = auth_api::issue_session(&user, &empty).await?.0;

    let plan = create!(Plan {
        name: "Silver",
        quota_gib: 30_i64,
        months: 1_i32,
        price: 150_000_i64,
        enabled: true,
    })
    .await?;

    // Register Zibal gateway
    app.post("/api/v1/admin/payment/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "Zibal",
            "payment": "Zibal",
            "config": { "zibal_merchant": "zibal" },
            "enable": true,
        }))
        .await
        .assert_ok();
    let methods_val = app
        .get("/api/v1/admin/payment/fetch")
        .header("Authorization", &admin_jwt)
        .await
        .json();
    let methods = methods_val["data"].as_array().unwrap();
    let zibal_id = methods[0]["id"].as_u64().unwrap();
    let zibal_uuid = methods[0]["uuid"].as_str().unwrap().to_owned();
    app.post("/api/v1/admin/payment/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "Card",
            "payment": "Card2Card",
            "config": { "card_number": "6037991122334455", "card_holder": "Irboard" },
            "enable": true,
        }))
        .await
        .assert_ok();
    let card_id = Payment::first_where(Payment::payment.eq("Card2Card"))
        .await?
        .unwrap()
        .id;

    // Fake Zibal HTTP endpoints offline: a new link for each checkout
    let _http = client::fake()
        .with(
            "gateway.zibal.ir/v1/request",
            client::sequence()
                .push(json!({ "result": 100, "trackId": 777123 }))
                .push(json!({ "result": 100, "trackId": 777124 })),
        )
        .with("gateway.zibal.ir/v1/verify", |sent: &client::Request| {
            let amount = if sent.data()["trackId"] == 777123 {
                1_500_000
            } else {
                1_400_000
            };
            client::response().json(json!({ "result": 100, "amount": amount, "refNumber": "REF-991" }))
        });

    // 1. Zibal normal checkout & callback
    let o1 = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &user_jwt)
        .json(json!({ "plan_id": plan.id, "period": "month_price" }))
        .await;
    o1.assert_ok();
    let trade1 = o1.json()["data"].as_str().unwrap().to_owned();
    let chk = app
        .post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade1, "method": zibal_id }))
        .await;
    chk.assert_ok();
    assert!(chk.json()["data"].as_str().unwrap().contains("777123"));

    app.get(format!(
        "/api/v1/guest/payment/notify/Zibal/{zibal_uuid}?trackId=777123&orderId={trade1}&success=1"
    ))
    .await
    .assert_ok();
    assert!(
        Subscription::first_where(Subscription::user_id.eq(user.id))
            .await?
            .is_some()
    );

    // 2. A payment that arrives after the customer cancelled: the order had taken 10,000 from the
    // wallet and gave it back, so the payment goes to the wallet as well.
    create!(Posting {
        user_id: user.id,
        amount: 10_000_i64,
        reference: "seed-late",
    })
    .await?;
    let o2 = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &user_jwt)
        .json(json!({ "plan_id": plan.id, "period": "month_price" }))
        .await;
    o2.assert_ok();
    let trade2 = o2.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade2, "method": zibal_id }))
        .await
        .assert_ok();
    app.post("/api/v1/user/order/cancel")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade2 }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(user.id).await?, 10_000);
    // The first order's receipt pays for nothing else; the order's own does, once.
    for (track_id, balance) in [(777123, 10_000), (777124, 150_000), (777124, 150_000)] {
        app.get(format!(
            "/api/v1/guest/payment/notify/Zibal/{zibal_uuid}?trackId={track_id}&orderId={trade2}&success=1"
        ))
        .await
        .assert_ok();
        assert_eq!(billing::balance(user.id).await?, balance, "{track_id}");
    }

    // 3. Card-to-Card: claim -> verify-different (overpaid -> surplus credited to wallet!)
    let o3 = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &user_jwt)
        .json(json!({ "plan_id": plan.id, "period": "month_price", "use_wallet": false }))
        .await;
    o3.assert_ok();
    let trade3 = o3.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade3, "method": card_id }))
        .await
        .assert_ok();
    app.get(format!("/api/v1/user/card-payment/info?trade_no={trade3}"))
        .header("Authorization", &user_jwt)
        .await
        .assert_ok();

    app.post("/api/v1/user/card-payment/claim")
        .header("Authorization", &user_jwt)
        .json(json!({
            "trade_no": trade3,
            "claimed_amount": 170_000,
            "reference_code": "۵۵۴۴۳۳",
            "card_last4": "4321",
        }))
        .await
        .assert_ok();
    let cp = CardPayment::first_where(CardPayment::trade_no.eq(&trade3))
        .await?
        .unwrap();
    assert_eq!(cp.tracking_number.as_deref(), Some("554433"));

    // Admin verifies actual amount 170,000 vs expected 150,000 -> +20,000 added to user's wallet!
    app.post("/api/v1/admin/card-payment/verify-different")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": cp.id, "actual_amount": 170_000 }))
        .await
        .assert_ok();
    assert_eq!(billing::balance(user.id).await?, 170_000);

    Ok(())
}
