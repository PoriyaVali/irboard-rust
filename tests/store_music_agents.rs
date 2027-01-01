use app::{
    models::{Administrator, Posting, Product, User},
    services::auth_api,
};
use axum::http::HeaderMap;
use laravel::{http::client, model::create, testing::prelude::*};

#[laravel::test]
async fn digital_products_appstore_music_ai_agents_and_content(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let user = User::factory().create().await?;
    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let user_jwt = auth_api::issue_session(&user, &empty).await?.0;
    create!(Posting {
        user_id: user.id,
        amount: 1_000_000_i64,
        reference: "store-seed",
    })
    .await?;

    // 1. Digital Products: stock mode + encrypted bulk import + purchase + decrypted delivery
    app.post("/api/v1/admin/product/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "name": "ChatGPT Plus",
            "category": "AI",
            "description": "Shared account",
            "price": 250_000,
            "delivery": "stock",
            "fields": [
                {"key": "email", "label": "Email", "type": "text", "secret": false},
                {"key": "pass", "label": "Pass", "type": "secret", "secret": true}
            ],
            "show": true,
        }))
        .await
        .assert_ok();
    let prod = Product::first_where(Product::name.eq("ChatGPT Plus")).await?.unwrap();

    // Bulk import stock items
    app.post("/api/v1/admin/product/import")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "product_id": prod.id,
            "text": "acc1@example.com|Secret#1\nacc2@example.com|Secret#2",
        }))
        .await
        .assert_ok();

    // User orders & checks out from wallet -> instant sealed delivery!
    let p_ord = app
        .post("/api/v1/user/product/order")
        .header("Authorization", &user_jwt)
        .json(json!({ "product_id": prod.id }))
        .await;
    p_ord.assert_ok();
    let trade_no = p_ord.json()["data"].as_str().unwrap().to_owned();
    app.post("/api/v1/user/order/checkout")
        .header("Authorization", &user_jwt)
        .json(json!({ "trade_no": trade_no }))
        .await
        .assert_ok();

    let deliv = app
        .get(format!("/api/v1/user/product/delivery?trade_no={trade_no}"))
        .header("Authorization", &user_jwt)
        .await;
    deliv.assert_ok();
    let djson = deliv.json();
    assert_eq!(djson["data"]["status"], 3);
    let delivered = &djson["data"]["delivery"];
    assert_eq!(delivered["status"], "delivered");
    assert_eq!(delivered["fields"][0]["value"], "acc1@example.com");
    assert_eq!(delivered["fields"][1]["value"], "Secret#1");

    // 2. Managed App Store + SSRF protection + live merge into guest appConfig
    app.post("/api/v1/admin/appstore/probe-url")
        .header("Authorization", &admin_jwt)
        .json(json!({ "url": "http://127.0.0.1/secret" }))
        .await
        .assert_status(422);

    let _http = client::fake()
        .with(
            "cdn.example.com/apps/v2ray.apk",
            client::response()
                .status(200)
                .header("content-type", "application/vnd.android.package-archive")
                .header("content-length", "12345678"),
        )
        .with(
            "music.example.com/feed",
            r#"<html><body><a href="https://music.example.com/files/song-one.mp3">Song One</a></body></html>"#,
        );

    let probe = app
        .post("/api/v1/admin/appstore/probe-url")
        .header("Authorization", &admin_jwt)
        .json(json!({ "url": "https://cdn.example.com/apps/v2ray.apk" }))
        .await;
    probe.assert_ok();
    assert_eq!(probe.json()["data"]["size_bytes"], 12_345_678);
    assert_eq!(probe.json()["data"]["size"], "11.8 MB");

    app.post("/api/v1/admin/appstore/save-app")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "category": "vpn",
            "category_title": "VPN Clients",
            "slug": "drmobile-android",
            "name": "DrMobile",
            "download_url": "https://cdn.example.com/apps/v2ray.apk",
            "version": "2.4.0",
            "platforms": ["android"],
            "show": true,
        }))
        .await
        .assert_ok();
    app.post("/api/v1/admin/appstore/save-banner")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "title": "New Release",
            "image_url": "https://cdn.example.com/apps/banner.png",
            "link_url": "https://cdn.example.com/apps/v2ray.apk",
            "show": true,
        }))
        .await
        .assert_ok();

    let app_cfg = app.get("/api/v1/guest/comm/appConfig").await;
    app_cfg.assert_ok();
    assert!(app_cfg.text().contains("DrMobile"));

    // 3. Music Library: zero-disk external stream + 302 redirect + rev sync + daily download limit + like
    app.post("/api/v1/admin/music/settings")
        .header("Authorization", &admin_jwt)
        .json(json!({ "enabled": true, "daily_limit": 1 }))
        .await
        .assert_ok();
    app.post("/api/v1/admin/music/section/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "name": "Featured", "show": true }))
        .await
        .assert_ok();
    let track_resp = app
        .post("/api/v1/admin/music/track/stream")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "title": "Night Drive",
            "artist": "Synthwave",
            "stream_url": "https://music.example.com/files/night.mp3",
            "show": true,
        }))
        .await;
    track_resp.assert_ok();
    let track_val = track_resp.json();
    let track_id = track_val["data"]["id"].as_u64().unwrap();
    let track_hash = track_val["data"]["hash"].as_str().unwrap().to_owned();

    // Zero-disk redirect
    let redir = app.get(format!("/music/t/{track_hash}.mp3")).await;
    redir.assert_status(302);
    assert_eq!(
        redir.header("location"),
        Some("https://music.example.com/files/night.mp3")
    );

    // Rev sync + download quota (daily_limit = 1) + like
    let cat1 = app
        .get("/api/v1/user/music/fetch")
        .header("Authorization", &user_jwt)
        .await;
    cat1.assert_ok();
    let rev = cat1.json()["data"]["rev"].as_str().unwrap().to_owned();
    let cat2 = app
        .get(format!("/api/v1/user/music/fetch?rev={rev}"))
        .header("Authorization", &user_jwt)
        .await;
    cat2.assert_ok();
    assert!(cat2.json()["data"]["tracks"].is_null());

    app.post("/api/v1/user/music/download")
        .header("Authorization", &user_jwt)
        .json(json!({ "id": track_id }))
        .await
        .assert_ok();
    // The same song again is today's already, as in PHP: it costs nothing.
    let again = app
        .post("/api/v1/user/music/download")
        .header("Authorization", &user_jwt)
        .json(json!({ "id": track_id }))
        .await;
    assert_eq!(
        (&again.json()["data"]["granted"], &again.json()["data"]["left"]),
        (&json!(true), &json!(0))
    );
    app.post("/api/v1/user/music/like")
        .header("Authorization", &user_jwt)
        .json(json!({ "id": track_id, "on": true }))
        .await
        .assert_ok();

    // 4. AI Music Agent: save source -> run -> accept -> auto-publishes track!
    let src_resp = app
        .post("/api/v1/admin/agent/source/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "kind": "music",
            "name": "Music Feed",
            "address": "https://music.example.com/feed",
            "enabled": true,
        }))
        .await;
    src_resp.assert_ok();
    let src_id = src_resp.json()["data"]["id"].as_u64().unwrap();

    let run = app
        .post("/api/v1/admin/agent/source/run")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": src_id }))
        .await;
    run.assert_ok();
    assert_eq!(run.json()["data"]["added"], 1);

    let items_val = app
        .get("/api/v1/admin/agent/items?kind=music")
        .header("Authorization", &admin_jwt)
        .await
        .json();
    let item_id = items_val["data"]["items"][0]["id"].as_u64().unwrap();
    app.post("/api/v1/admin/agent/item/accept")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": item_id }))
        .await
        .assert_ok();

    // 5. Notices & Knowledge Base
    app.post("/api/v1/admin/notice/save")
        .header("Authorization", &admin_jwt)
        .json(json!({ "title": "Maintenance", "content": "Tonight at 2 AM", "show": true }))
        .await
        .assert_ok();
    app.post("/api/v1/admin/knowledge/save")
        .header("Authorization", &admin_jwt)
        .json(json!({
            "category": "iOS", "language": "fa-IR", "title": "Setup", "body": "Steps...", "show": true
        }))
        .await
        .assert_ok();
    let notices = app
        .get("/api/v1/user/notice/fetch")
        .header("Authorization", &user_jwt)
        .await;
    notices.assert_ok();
    assert!(notices.text().contains("Maintenance"));

    Ok(())
}
