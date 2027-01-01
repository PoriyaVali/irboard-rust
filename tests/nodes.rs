use app::{
    models::{AccessKey, Node, Plan, Subscription, TrafficLog, User},
    services::access,
};
use laravel::{model::create, testing::prelude::*};

#[laravel::test]
async fn isolated_feed_rotation_and_usage(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let uid = user.id;
    let plan = create!(Plan {
        name: "Base",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: true
    })
    .await?;
    let secret = access::secret();
    let hash = access::hash(&secret);
    let node = create!(Node {
        plan_id: plan.id,
        protocol: "vless",
        name: "Test",
        host: "node.example.org",
        port: 443_i32,
        secret_hash: &hash,
        enabled: true,
        seen: 0_i64
    })
    .await?;
    let expires = laravel::now().timestamp().as_second() + 86400;
    let sub = create!(Subscription {
        user_id: uid,
        plan_id: plan.id,
        quota_bytes: 500_i64,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires
    })
    .await?;
    access::issue(uid, false).await?;
    let key = AccessKey::first_where(AccessKey::user_id.eq(uid)).await?.unwrap();
    let query = format!("node_type=vless&node_id={}", node.id);
    let users = format!("/api/v1/server/UniProxy/user?{query}");
    let push = format!("/api/v1/server/UniProxy/push?{query}");
    let auth = format!("Bearer {secret}");
    let refused = app.get(&users).await;
    refused
        .assert_status(500)
        .assert_json(json!({"message": "token is null"}));
    let response = app.get(&users).header("Authorization", &auth).await;
    response
        .assert_ok()
        .assert_json(json!({"users":[{"id":uid,"uuid":key.uuid}]}));
    assert!(!response.text().contains(&user.email));
    app.get(&users)
        .header("Authorization", &auth)
        .header("If-None-Match", response.header("etag").unwrap())
        .await
        .assert_status(304);
    let feed = format!("/api/v1/client/subscribe?flag=raw&token={}", key.token);
    let text = app.get(&feed).await;
    text.assert_ok();
    assert!(text.text().starts_with(&format!("vless://{}@", key.uuid)));
    app.post("/subscription/rotate")
        .acting_as(&user)
        .await
        .assert_redirect();
    app.get(&feed).await.assert_forbidden().assert_see("token is error");
    let next = AccessKey::find_or_fail(key.id).await?;
    assert_ne!(next.uuid, key.uuid);
    let other_plan = create!(Plan {
        name: "Other",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: true
    })
    .await?;
    let other_hash = access::hash(&access::secret());
    let other = create!(Node {
        plan_id: other_plan.id,
        protocol: "vless",
        name: "Other",
        host: "other.example.org",
        port: 443_i32,
        secret_hash: &other_hash,
        enabled: true,
        seen: 0_i64
    })
    .await?;
    app.get(format!(
        "/api/v1/server/UniProxy/config?node_type=vless&node_id={}",
        other.id
    ))
    .header("Authorization", &auth)
    .await
    .assert_status(500)
    .assert_json(json!({"message": "token is error"}));
    app.get(format!("/api/v1/server/UniProxy/config?{query}"))
        .header("Authorization", &auth)
        .await
        .assert_ok()
        .assert_json(json!({"server_port":443,"network":"tcp"}));
    let outsider = User::factory().create().await?;
    let other_sub = create!(Subscription {
        user_id: outsider.id,
        plan_id: other_plan.id,
        quota_bytes: 500_i64,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires
    })
    .await?;
    app.post(&push)
        .header("Authorization", &auth)
        .json(json!({(outsider.id.to_string()):[55,0]}))
        .await
        .assert_ok();
    // Whoever a node reports has used it: what it counted is booked, as in PHP Irboard.
    assert_eq!(Subscription::find_or_fail(other_sub.id).await?.used_bytes, 55);
    let report = json!({(uid.to_string()):[100,150]});
    for _ in 0..2 {
        app.post(&push)
            .header("Authorization", &auth)
            .header("X-Report-Id", "report-01")
            .json(report.clone())
            .await
            .assert_ok();
    }
    // A name counts once, whatever comes under it later.
    app.post(&push)
        .header("Authorization", &auth)
        .header("X-Report-Id", "report-01")
        .json(json!({(uid.to_string()):[7,7]}))
        .await
        .assert_ok();
    app.post(&push)
        .header("Authorization", &auth)
        .header("X-Report-Id", "report-02")
        .json(json!({(uid.to_string()):[-1,0]}))
        .await
        .assert_status(422);
    assert_eq!(Subscription::find_or_fail(sub.id).await?.used_bytes, 250);
    let link = format!("/api/v1/client/subscribe?token={}", next.token);
    let result = app.get(&link).await;
    result.assert_ok();
    assert!(
        result
            .header("subscription-userinfo")
            .unwrap()
            .starts_with("upload=100; download=150;")
    );
    app.post(&push)
        .header("Authorization", &auth)
        .header("X-Report-Id", "report-02")
        .json(report)
        .await
        .assert_ok();
    app.get(&link).await.assert_forbidden();
    app.get(&users)
        .header("Authorization", auth)
        .await
        .assert_json(json!({"users":[]}));
    let log = TrafficLog::query()
        .filter(TrafficLog::user_id.eq(uid))
        .first_or_fail()
        .await?;
    assert_eq!((log.uploaded, log.downloaded), (200, 300));
    Ok(())
}

#[laravel::test]
async fn uniproxy_health_and_report_validation(app: Application) -> laravel::Result<()> {
    use app::services::{protocols, settings};
    settings::set("server_token", "health-test").await?;
    let node = protocols::save_node(
        "vmess",
        &json!({
            "name":"Heartbeat","host":"heartbeat.example.org","port":443,"rate":2
        }),
    )
    .await?;
    let params = format!("token=health-test&node_id={}&node_type=vmess", node.node.id);
    let path = |action: &str| format!("/api/v1/server/UniProxy/{action}?{params}");
    app.post(path("status"))
        .header("User-Agent", "V2bX/v1.12.3")
        .json(json!({
            "cpu":12.56,"mem":{"used":10,"other":4},"node":{"serving":true,"users":-4,"error":" port\n\tbusy "}
        }))
        .await
        .assert_ok();
    app.post(path("status")).json(json!({})).await.assert_ok();
    let saved = protocols::load_full_nodes().await?.pop().unwrap().to_admin_json();
    let load = &saved["load_status"];
    assert_eq!(load["cpu"], 12.6);
    assert_eq!(load["version"], "v1.12.3");
    assert_eq!(load["mem"], json!({"used":10,"total":0}));
    assert_eq!(load["node"], json!({"serving":true,"users":0,"error":"port busy"}));
    app.post(path("status"))
        .header("User-Agent", "V2bX/not a version")
        .json(json!({"cpu":0}))
        .await
        .assert_ok();
    let saved = protocols::load_full_nodes().await?.pop().unwrap().to_admin_json();
    assert!(saved["load_status"]["version"].is_null());
    app.post(path("push")).json(json!([])).await.assert_ok();
    app.post(path("push"))
        .json(json!({"1":[i64::MAX,0]}))
        .await
        .assert_status(422);
    app.post(path("push"))
        .json(json!({"1":["3",4]}))
        .await
        .assert_status(422);
    let user = User::factory().create().await?;
    app.post(path("alive")).json(json!([])).await.assert_ok();
    app.post(path("alive"))
        .json(json!({"bad":"ignore","999999":["192.0.2.3"],(user.id.to_string()):["192.0.2.1"]}))
        .await
        .assert_ok();
    // Nodes are told of accounts with a device limit only, as by PHP Irboard.
    assert_eq!(app.get(path("alivelist")).await.json()["alive"], json!({}));
    assert_eq!(protocols::user_alive_ips(user.id).await?.0, 1);
    Ok(())
}
