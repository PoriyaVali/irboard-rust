//! The API V2bX talks to: who may ask, what a node is told, and what its reports leave behind.

use app::{
    models::{Plan, ServerGroup, StatUserDevice, Subscription, User, UserProfile},
    services::{access, auth_api, calendar, nodes::devices, protocols, settings},
};
use laravel::{
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};
use serde_json::Value;

const TOKEN: &str = "node-api-token";
const GIB: i64 = 1_073_741_824;

async fn plan() -> laravel::Result<Plan> {
    create!(Plan {
        name: "Nodes",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await
}

async fn group(name: &str) -> laravel::Result<u64> {
    let group = create!(ServerGroup {
        name,
        addon_enabled: false,
        price_per_gb: 0_i64,
        addon_note: "",
    })
    .await?;
    Ok(group.id)
}

/// A node of this kind for the customers of these groups.
async fn node(kind: &str, groups: &[u64], more: Value) -> laravel::Result<u64> {
    let mut settings = json!({
        "name": format!("{kind} node"), "host": "node.example.org", "port": 443, "group_id": groups,
    });
    settings
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    Ok(protocols::save_node(kind, &settings).await?.node.id)
}

/// A customer with a month and 100 GiB left, whose accounts are in this group.
async fn customer(plan: &Plan, group: u64) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile {
        group_id: Some(group as i64)
    })
    .await?;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: laravel::now().timestamp().as_second() + 30 * 86_400,
        quota_bytes: 100 * GIB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    access::issue(user.id, false).await?;
    Ok(user)
}

async fn limit_devices(user: &User, devices: i32) -> laravel::Result<()> {
    let mut profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    update!(profile { device_limit: devices }).await
}

fn path(action: &str, kind: &str, id: u64) -> String {
    format!("/api/v1/server/UniProxy/{action}?token={TOKEN}&node_type={kind}&node_id={id}")
}

/// What this node sees now: the addresses of each account.
async fn report(app: &Application, kind: &str, id: u64, seen: &[(&User, &[&str])]) {
    let seen: serde_json::Map<String, Value> = seen
        .iter()
        .map(|(user, addresses)| (user.id.to_string(), json!(addresses)))
        .collect();
    let answer = app.post(path("alive", kind, id)).json(json!(seen)).await;
    answer.assert_ok();
    assert_eq!(answer.json(), json!({"data": true}));
}

async fn online(app: &Application, kind: &str, id: u64) -> Value {
    let answer = app.get(path("alivelist", kind, id)).await;
    answer.assert_ok();
    answer.json()["alive"].clone()
}

#[laravel::test]
async fn all_nodes_together_count_the_devices_of_an_account(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("Everybody").await?);
    let vless = node("vless", &[group], json!({})).await?;
    let trojan = node("trojan", &[group], json!({})).await?;
    let limited = customer(&plan, group).await?;
    limit_devices(&limited, 3).await?;
    let unlimited = customer(&plan, group).await?;
    let (banned, used_up) = (customer(&plan, group).await?, customer(&plan, group).await?);
    for user in [&banned, &used_up] {
        limit_devices(user, 3).await?;
    }
    let mut profile = UserProfile::first_where(UserProfile::user_id.eq(banned.id))
        .await?
        .unwrap();
    update!(profile { banned: true }).await?;
    let mut sub = Subscription::first_where(Subscription::user_id.eq(used_up.id))
        .await?
        .unwrap();
    update!(sub { used_bytes: 100 * GIB }).await?;
    let deleted = customer(&plan, group).await?;
    app::services::user_removal::delete_user(0, deleted.id).await?;

    // Nodes need the numbers only of those they hold to a limit and who may connect.
    report(
        &app,
        "vless",
        vless,
        &[
            (&limited, &["192.0.2.1_a", "192.0.2.2_a"]),
            (&unlimited, &["192.0.2.5_a"]),
            (&banned, &["192.0.2.6_a"]),
            (&used_up, &["192.0.2.7_a"]),
            (&deleted, &["192.0.2.8_a"]),
        ],
    )
    .await;
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    let id = limited.id.to_string();
    assert_eq!(online(&app, "trojan", trojan).await, json!({(id.as_str()): 3}));
    // An address seen by two nodes is one device when the administrator says so.
    settings::set("device_limit_mode", "1").await?;
    assert_eq!(online(&app, "vless", vless).await, json!({(id.as_str()): 2}));
    let (devices, addresses) = devices::of_user(limited.id).await?;
    assert_eq!(devices, 2);
    assert_eq!(
        addresses,
        [format!("192.0.2.1_vless{vless}"), format!("192.0.2.2_vless{vless}")]
    );
    settings::set("device_limit_mode", "0").await?;
    assert_eq!(devices::of_user(limited.id).await?.0, 3);

    // The day's peak and average, under the panel's day.
    assert_eq!(devices::sample().await?, 4);
    report(&app, "vless", vless, &[(&limited, &["192.0.2.1_a"])]).await;
    app.command("device:sample").await.assert_successful();
    let day = StatUserDevice::first_where(StatUserDevice::user_id.eq(limited.id))
        .await?
        .unwrap();
    assert_eq!(day.day, calendar::today());
    assert_eq!((day.peak, day.samples, day.total_count), (3, 2, 5));

    // A node that stopped reporting counts until its next report is overdue.
    app.travel(90.seconds());
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    assert_eq!(online(&app, "trojan", trojan).await[&id], 2);
    app.travel(20.seconds());
    report(&app, "trojan", trojan, &[(&limited, &["192.0.2.1_b"])]).await;
    assert_eq!(online(&app, "trojan", trojan).await[&id], 1);
    app.travel(119.seconds());
    assert_eq!(online(&app, "trojan", trojan).await[&id], 1);
    app.travel(1.seconds());
    assert_eq!(online(&app, "trojan", trojan).await, json!({}));
    assert_eq!(devices::of_user(limited.id).await?, (0, Vec::new()));
    Ok(())
}
