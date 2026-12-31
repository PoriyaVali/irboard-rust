use app::{
    models::{Administrator, InviteCode, OrderExtra, Plan, Posting, Subscription, User},
    services::{auth_api, commerce, settings},
};
use axum::http::HeaderMap;
use laravel::{
    model::{create, update},
    testing::prelude::*,
};

#[laravel::test]
async fn registration_checks_only_count_success_and_consume_invites_once(app: Application) -> laravel::Result<()> {
    let sponsor = User::factory().create().await?;
    create!(InviteCode {
        user_id: sponsor.id,
        code: "ONE",
        status: 0_i32,
        pv: 0_i64
    })
    .await?;
    for (k, v) in [
        ("register_limit_by_ip_enable", "1"),
        ("register_limit_count", "2"),
        ("email_gmail_limit_enable", "1"),
        ("invite_force", "1"),
    ] {
        settings::set(k, v).await?;
    }
    let url = "/api/v1/passport/auth/register";
    let input = |email: &str| json!({"email":email,"password":"Example-Pass1234","invite_code":"ONE"});
    app.post(url)
        .json(input("alias+tag@example.org"))
        .await
        .assert_status(422);
    settings::set("recaptcha_enable", "1").await?;
    app.post(url).json(input("first@example.org")).await.assert_status(422);
    settings::set("recaptcha_enable", "0").await?;
    app.post(url).json(input("first@example.org")).await.assert_ok();
    app.post(url).json(input("second@example.org")).await.assert_status(422);
    settings::set("invite_force", "0").await?;
    app.post(url).json(input("second@example.org")).await.assert_ok();
    app.post(url).json(input("third@example.org")).await.assert_status(429);
    assert!(User::first_where(User::email.eq("third@example.org")).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn catalogue_capacity_visibility_and_price_contract(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let token = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;
    let other = User::factory().create().await?;
    let customer = auth_api::issue_session(&other, &HeaderMap::new()).await?.0;
    let mut id = 0;
    for (name, price, sort) in [("Cheap", 100, 2), ("First", 200, 1)] {
        let r=app.post("/api/v1/admin/plan/save").header("Authorization",&token)
            .json(json!({"name":name,"month_price":price,"month_price_usd":2.5,"sort":sort,"capacity_limit":1,"renew":true})).await;
        r.assert_ok();
        id = r.json()["data"].as_u64().unwrap();
    }
    create!(Subscription {
        user_id: admin.id,
        plan_id: id,
        expires: laravel::now().timestamp().as_second() + 86400,
        quota_bytes: 1_073_741_824_i64,
        used_bytes: 0_i64,
        uploaded: 0_i64
    })
    .await?;
    let path = "/api/v1/user/plan/fetch";
    let result = app.get(path).header("Authorization", &customer).await;
    result.assert_ok();
    let data = result.json();
    assert_eq!(data["gift_purchase_enabled"], true);
    assert_eq!(data["data"][0]["id"], id);
    assert_eq!(data["data"][0]["capacity_limit"], 0);
    assert_eq!(data["data"][0]["month_price_usd"], 2.5);
    assert!(
        commerce::create_api_order(other.id, id, "month_price", None, None, false, "api")
            .await
            .is_err()
    );
    app.post("/api/v1/admin/plan/update")
        .header("Authorization", &token)
        .json(json!({"id":id,"show":false}))
        .await
        .assert_ok();
    let detail = format!("{path}?id={id}");
    app.get(&detail)
        .header("Authorization", &customer)
        .await
        .assert_not_found();
    app.get(&detail).header("Authorization", &token).await.assert_ok();
    assert!(
        commerce::create_api_order(admin.id, id, "month_price", None, None, true, "api")
            .await
            .is_err()
    );
    commerce::create_api_order(admin.id, id, "month_price", None, None, false, "api").await?;
    Ok(())
}

#[laravel::test]
async fn fixed_gift_survives_price_and_quota_edits(app: Application) -> laravel::Result<()> {
    let buyer = User::factory().create().await?;
    let recipient = User::factory().create().await?;
    let mut plan = create!(Plan {
        name: "Original",
        quota_gib: 12_i64,
        months: 1_i32,
        price: 100_i64,
        enabled: true
    })
    .await?;
    create!(Posting {
        user_id: buyer.id,
        amount: 100_i64,
        reference: "gift-seed"
    })
    .await?;
    let (order, extra) = commerce::create_api_order(buyer.id, plan.id, "month_price", None, None, true, "api").await?;
    update!(plan {
        quota_gib: 1_i64,
        price: 500_i64
    })
    .await?;
    commerce::open_order(order.id, None, true).await?;
    commerce::open_order(order.id, None, true).await?;
    let code = OrderExtra::find_or_fail(extra.id).await?.gift_code.unwrap();
    let token = auth_api::issue_session(&buyer, &HeaderMap::new()).await?.0;
    let list = app
        .get("/api/v1/user/order/fetch")
        .header("Authorization", &token)
        .await
        .json();
    assert_eq!(list["data"][0]["gift_status"], "available");
    assert_eq!(list["data"][0]["gift_code_type"], "coupon");
    commerce::redeem_giftcard(recipient.id, &code).await?;
    let detail = app
        .get(format!("/api/v1/user/order/detail?trade_no={}", extra.trade_no))
        .header("Authorization", &token)
        .await
        .json();
    assert_eq!(detail["data"]["gift_status"], "redeemed");
    assert!(commerce::redeem_giftcard(recipient.id, &code).await.is_err());
    let sub = Subscription::first_where(Subscription::user_id.eq(recipient.id))
        .await?
        .unwrap();
    assert_eq!(sub.quota_bytes, 12 * 1_073_741_824_i64);
    assert_ne!(sub.plan_id, plan.id);
    assert!(!Plan::find_or_fail(sub.plan_id).await?.enabled);
    assert!(
        Subscription::first_where(Subscription::user_id.eq(buyer.id))
            .await?
            .is_none()
    );
    Ok(())
}

#[laravel::test]
async fn subscription_tokens_client_templates_and_legacy_versions(app: Application) -> laravel::Result<()> {
    use app::services::subscription_links;
    let user = User::factory().create().await?;
    let key = auth_api::ensure_access_key(user.id).await?;
    settings::set("windows_version", "4.2").await?;
    settings::set("macos_version", "5.0").await?;
    let url = format!("/api/v1/client/app/getVersion?token={}", key.token);
    app.get("/api/v1/client/app/getVersion").await.assert_forbidden();
    for (ua, version) in [("tidalab/4.0.0 Win64", "4.2"), ("tunnelab/4.0.0", "5.0")] {
        let res = app.get(&url).header("User-Agent", ua).await;
        res.assert_ok();
        assert_eq!(res.json()["data"]["version"], version);
    }
    let res = app
        .get(format!("/api/v1/client/app/getConfig?token={}", key.token))
        .await;
    res.assert_ok();
    let yaml: serde_json::Value = serde_yaml_ng::from_str(&res.text()).unwrap();
    assert_eq!(yaml["proxies"], json!([]));
    assert!(yaml["proxy-groups"].is_array());
    settings::set("subscribe_url", " , https://links.example.org/ , ").await?;
    settings::set("subscribe_path", "/my/feed").await?;
    settings::set("show_subscribe_method", "1").await?;
    let link = subscription_links::url(&key).await?;
    assert_eq!(link, subscription_links::url(&key).await?);
    let token = link.strip_prefix("https://links.example.org/my/feed?token=").unwrap();
    assert_ne!(token, key.token);
    assert_eq!(subscription_links::resolve(token).await?, key.token);
    assert!(subscription_links::resolve(token).await.is_err());
    settings::set("show_subscribe_method", "2").await?;
    let link = subscription_links::url(&key).await?;
    let token = link.split_once("token=").unwrap().1;
    assert_eq!(subscription_links::resolve(token).await?, key.token);
    assert!(subscription_links::resolve(&key.token).await.is_err());
    app.get("/my/feed?token=invalid").await.assert_forbidden();
    app.get("/api/v1/client/subscribe?token=invalid")
        .await
        .assert_not_found();
    Ok(())
}

#[laravel::test]
async fn wallet_is_reserved_once_and_deposits_require_external_payment(app: Application) -> laravel::Result<()> {
    use app::{models::Order, services::billing};
    let user = User::factory().create().await?;
    let token = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
    let plan = create!(Plan {
        name: "Wallet",
        quota_gib: 5_i64,
        months: 1_i32,
        price: 5000_i64,
        enabled: true
    })
    .await?;
    create!(Posting {
        user_id: user.id,
        amount: 3000_i64,
        reference: "wallet-seed"
    })
    .await?;
    let saved = app
        .post("/api/v1/user/order/save")
        .header("Authorization", &token)
        .json(json!({"plan_id":plan.id,"period":"month_price"}))
        .await;
    saved.assert_ok();
    let trade = saved.json()["data"].as_str().unwrap().to_owned();
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade)).await?.unwrap();
    assert_eq!(extra.balance_amount, 3000);
    assert_eq!(Order::find_or_fail(extra.order_id).await?.amount, 2000);
    assert_eq!(billing::balance(user.id).await?, 0);
    app.post("/api/v1/user/order/cancel")
        .header("Authorization", &token)
        .json(json!({"trade_no":trade}))
        .await
        .assert_ok();
    assert_eq!(billing::balance(user.id).await?, 3000);
    let (deposit, _) = commerce::create_api_order(user.id, 0, "deposit", None, Some(2000), false, "api").await?;
    assert!(commerce::open_order(deposit.id, None, true).await.is_err());
    assert_eq!(billing::balance(user.id).await?, 3000);
    assert_eq!(Order::find_or_fail(deposit.id).await?.status, "pending");
    Ok(())
}
