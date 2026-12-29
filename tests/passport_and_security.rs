use app::{
    models::{AccessKey, Administrator, User, UserProfile},
    services::{auth_api, settings},
};
use axum::http::HeaderMap;
use laravel::{model::create, testing::prelude::*};

#[laravel::test]
async fn passport_jwt_sessions_recovery_and_app_config(app: Application) -> laravel::Result<()> {
    // 1. Guest config & appConfig with ETag + operator override
    let cfg = app.get("/api/v1/guest/comm/config").await;
    cfg.assert_ok();
    assert!(cfg.json()["data"].is_object());

    let app_cfg = app.get("/api/v1/guest/comm/appConfig?operator=irancell").await;
    app_cfg.assert_ok();
    let etag = app_cfg.header("etag").expect("etag header present").to_owned();
    app.get("/api/v1/guest/comm/appConfig?operator=irancell")
        .header("If-None-Match", &etag)
        .await
        .assert_status(304);

    // 2. Require email verification, send code, and register
    settings::set("email_verify", "1").await?;
    app.post("/api/v1/passport/comm/sendEmailVerify")
        .json(json!({ "email": "alice@example.com" }))
        .await
        .assert_ok();
    let code = auth_api::issue_verification_code("alice@example.com", "register").await?;

    let reg = app
        .post("/api/v1/passport/auth/register")
        .json(json!({
            "email": "alice@example.com",
            "password": "StrongPassword123!",
            "email_code": code,
        }))
        .await;
    reg.assert_ok();
    let reg_json = reg.json();
    let jwt1 = reg_json["data"]["auth_data"].as_str().unwrap().to_owned();
    let token = reg_json["data"]["token"].as_str().unwrap().to_owned();
    assert!(!jwt1.is_empty());
    assert!(!token.is_empty());

    // 3. email-by-token lookup
    let lookup = app
        .post("/api/v1/user/email-by-token")
        .json(json!({ "token": token }))
        .await;
    lookup.assert_ok();
    assert_eq!(lookup.json()["data"]["email"], "alice@example.com");

    let s1 = app
        .get("/api/v1/user/getActiveSession")
        .header("Authorization", &jwt1)
        .await;
    s1.assert_ok();
    let first_guid = s1.json()["data"].as_object().unwrap().keys().next().unwrap().clone();

    // 4. Second login creates second active session; list and revoke first
    let login2 = app
        .post("/api/v1/passport/auth/login")
        .json(json!({
            "email": "alice@example.com",
            "password": "StrongPassword123!",
        }))
        .await;
    login2.assert_ok();
    let jwt2 = login2.json()["data"]["auth_data"].as_str().unwrap().to_owned();

    let sessions = app
        .get("/api/v1/user/getActiveSession")
        .header("Authorization", &jwt2)
        .await;
    sessions.assert_ok();
    let sess_val = sessions.json();
    let sess_obj = sess_val["data"].as_object().unwrap();
    assert!(sess_obj.len() >= 2);
    app.post("/api/v1/user/removeActiveSession")
        .header("Authorization", &jwt2)
        .json(json!({ "session_id": first_guid }))
        .await
        .assert_ok();

    // 5. Quick login URL -> token2Login
    let ql = app
        .post("/api/v1/user/getQuickLoginUrl")
        .header("Authorization", &jwt2)
        .json(json!({ "redirect": "dashboard" }))
        .await;
    ql.assert_ok();
    let ql_url = ql.json()["data"].as_str().unwrap().to_owned();
    let verify_param = ql_url.split("verify=").nth(1).unwrap().split('&').next().unwrap();
    let t2l = app
        .get(format!("/api/v1/passport/auth/token2Login?verify={verify_param}"))
        .await;
    t2l.assert_ok();
    assert!(t2l.json()["data"]["auth_data"].is_string());

    // 6. Forget password recovery flow
    app.post("/api/v1/passport/comm/sendEmailVerify")
        .json(json!({ "email": "alice@example.com", "scope": "forget" }))
        .await
        .assert_ok();
    let reset_code = auth_api::issue_verification_code("alice@example.com", "forget").await?;
    app.post("/api/v1/passport/auth/forget")
        .json(json!({
            "email": "alice@example.com",
            "email_code": reset_code,
            "password": "BrandNewPassword99!",
        }))
        .await
        .assert_ok();

    // Old password rejected, new password succeeds
    app.post("/api/v1/passport/auth/login")
        .json(json!({ "email": "alice@example.com", "password": "StrongPassword123!" }))
        .await
        .assert_status(422);
    app.post("/api/v1/passport/auth/login")
        .json(json!({ "email": "alice@example.com", "password": "BrandNewPassword99!" }))
        .await
        .assert_ok();

    Ok(())
}

#[laravel::test]
async fn device_identity_shared_ban_revert_and_web_rbac(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let u1 = User::factory().create().await?;
    let u2 = User::factory().create().await?;

    let empty = HeaderMap::new();
    let admin_jwt = auth_api::issue_session(&admin, &empty).await?.0;
    let u1_jwt = auth_api::issue_session(&u1, &empty).await?.0;
    let u2_jwt = auth_api::issue_session(&u2, &empty).await?.0;

    let shared_hw = "android:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    // Both users report the same hardware device ID and network telemetry
    app.get("/api/v1/user/info")
        .header("Authorization", &u1_jwt)
        .header("X-Device-Ids", shared_hw)
        .header("X-Network", "irancell|4g|ir")
        .await
        .assert_ok();
    app.get("/api/v1/user/info")
        .header("Authorization", &u2_jwt)
        .header("X-Device-Ids", shared_hw)
        .header("X-Network", "mci|5g|ir")
        .await
        .assert_ok();

    // Admin detects shared device
    let shared = app
        .get("/api/v1/admin/device-identity/shared")
        .header("Authorization", &admin_jwt)
        .await;
    shared.assert_ok();
    let shared_val = shared.json();
    let list = shared_val["data"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    let device_hash = list[0]["hash"].as_str().unwrap().to_owned();

    // Admin bans shared device -> both u1 & u2 banned and sessions revoked
    let ban_resp = app
        .post("/api/v1/admin/device-identity/ban")
        .header("Authorization", &admin_jwt)
        .json(json!({ "hash": device_hash, "reason": "shared abuse" }))
        .await;
    ban_resp.assert_ok();
    let ban_id = ban_resp.json()["data"]["id"].as_u64().unwrap();

    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(u1.id))
            .await?
            .unwrap()
            .banned
    );
    assert!(
        UserProfile::first_where(UserProfile::user_id.eq(u2.id))
            .await?
            .unwrap()
            .banned
    );
    app.get("/api/v1/user/info")
        .header("Authorization", &u1_jwt)
        .await
        .assert_status(403);

    // Admin reverts ban -> both unbanned
    app.post("/api/v1/admin/device-identity/revert")
        .header("Authorization", &admin_jwt)
        .json(json!({ "id": ban_id }))
        .await
        .assert_ok();
    assert!(
        !UserProfile::first_where(UserProfile::user_id.eq(u1.id))
            .await?
            .unwrap()
            .banned
    );
    assert!(
        !UserProfile::first_where(UserProfile::user_id.eq(u2.id))
            .await?
            .unwrap()
            .banned
    );

    // Web Inertia pages render & enforce RBAC
    app.get("/store").acting_as(&u1).await.assert_ok();
    app.get("/invites").acting_as(&u1).await.assert_ok();
    app.get("/account").acting_as(&u1).await.assert_ok();
    app.get("/reseller").acting_as(&u1).await.assert_forbidden();
    app.get("/admin").acting_as(&u1).await.assert_forbidden();
    app.get("/admin").acting_as(&admin).await.assert_ok();
    app.get("/reseller").acting_as(&admin).await.assert_ok();

    // Ensure AccessKey exists after user/getSubscribe
    let fresh_u1_jwt = auth_api::issue_session(&u1, &empty).await?.0;
    app.get("/api/v1/user/getSubscribe")
        .header("Authorization", &fresh_u1_jwt)
        .await
        .assert_ok();
    assert!(AccessKey::first_where(AccessKey::user_id.eq(u1.id)).await?.is_some());

    Ok(())
}
