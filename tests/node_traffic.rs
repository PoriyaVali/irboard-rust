//! From a node's report to the accounts, the wallets and the statistics.

use app::{
    models::{Plan, Subscription, User},
    services::{protocols, settings},
};
use laravel::{model::create, testing::prelude::*, time::ToSpan};

const TOKEN: &str = "ledger-token";
const GIB: i64 = 1_073_741_824;

async fn plan() -> laravel::Result<Plan> {
    create!(Plan {
        name: "Ledger",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await
}

async fn customer(plan: &Plan) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: 0_i64,
        quota_bytes: 100 * GIB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    Ok(user)
}

async fn subscription(user: &User) -> laravel::Result<Subscription> {
    Subscription::query()
        .filter(Subscription::user_id.eq(user.id))
        .first_or_fail()
        .await
}

#[laravel::test]
async fn an_account_was_last_online_when_a_node_last_reported_its_traffic(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let plan = plan().await?;
    let node = json!({"name": "node", "host": "a.example.org", "port": 443, "plan_id": plan.id});
    let node = protocols::save_node("vless", &node).await?.node.id;
    let push = format!("/api/v1/server/UniProxy/push?node_type=vless&node_id={node}&token={TOKEN}");
    let (one, two) = (customer(&plan).await?, customer(&plan).await?);
    assert_eq!(subscription(&one).await?.online_at, 0);
    app.post(&push)
        .json(json!({(one.id.to_string()): [1, 2], (two.id.to_string()): [3, 4]}))
        .await
        .assert_ok();
    let first = laravel::now().timestamp().as_second();
    app.travel(60.seconds());
    app.post(&push)
        .json(json!({(two.id.to_string()): [3, 4]}))
        .await
        .assert_ok();
    assert_eq!(
        (subscription(&one).await?.online_at, subscription(&two).await?.online_at),
        (first, first + 60)
    );
    Ok(())
}
