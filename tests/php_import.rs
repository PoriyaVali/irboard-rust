use app::{
    models::{PlanExtra, Subscription, User, UserProfile},
    services::{
        access, billing, commerce,
        delivery::{self, Lasts, Terms},
        platform, protocols,
    },
};
use laravel::testing::prelude::*;

#[laravel::test]
async fn imported_permanent_subscription_keeps_usage_and_group(_app: Application) -> laravel::Result<()> {
    let dump = json!({
        "groups":[{"id":92,"name":"Test"}],
        "routes":[{"id":77,"remarks":"Example","match":[],"action":"block"}],
        "plans":[{"id":15,"name":"Permanent","group_id":92,"renew":false,"onetime_price":3000,"transfer_enable":5}],
        "users":[{"email":"import@example.org","plan_id":15,"group_id":92,"balance":-90,"device_limit":4,
            "auto_renewal":true,"transfer_enable":5368709120_i64,"expired_at":null,"u":128,"d":256}],
        "nodes":[{"id":777,"name":"Test","host":"example.org","port":443,"type":"vless","plan_id":15,
            "group_id":["92"],"route_id":[77]}]
    });
    platform::import_legacy_json(&dump, true).await?;
    assert!(User::first_where(User::email.eq("import@example.org")).await?.is_none());
    let report = platform::import_legacy_json(&dump, false).await?;
    assert_eq!(report["nodes"], 1);
    let user = User::first_where(User::email.eq("import@example.org")).await?.unwrap();
    let profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    let sub = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id))
        .await?
        .unwrap();
    let node = protocols::load_full_nodes().await?.pop().unwrap();
    assert_eq!(extra.group_id, profile.group_id);
    assert_eq!(node.group_ids(), vec![profile.group_id.unwrap() as u64]);
    assert_ne!(node.group_ids(), vec![92]);
    assert_ne!(node.route_ids(), vec![77]);
    assert_eq!(node.node.plan_id, sub.plan_id);
    assert_eq!(profile.device_limit, 4);
    assert!(profile.auto_renewal);
    assert!(!extra.renew);
    assert_eq!(billing::balance(user.id).await?, -90);
    assert_eq!(sub.used_bytes, 384);
    assert!(access::active(&sub));
    assert!(!delivery::wait_for_plan(&sub));
    let terms = Terms {
        plan_id: sub.plan_id,
        quota_bytes: 1024,
        lasts: Lasts::Forever,
        group_id: profile.group_id,
        device_limit: 4,
        speed_limit: 0,
        carry_over_days: false,
    };
    let next = delivery::apply(user.id, &terms, false, laravel::now().timestamp().as_second()).await?;
    assert_eq!(next.expires, 0);
    assert_eq!(next.quota_bytes, sub.quota_bytes - 384 + 1024);
    assert_eq!(next.used_bytes, 0);
    Ok(())
}

#[test]
fn reset_days_follow_original_calendar() {
    let seconds = |value: &str| value.parse::<laravel::time::Timestamp>().unwrap().as_second();
    let now = seconds("2024-02-27T12:00:00Z");
    let end = seconds("2024-03-31T12:00:00Z");
    assert_eq!(commerce::reset_days(now, end, 0), Some(2));
    assert_eq!(commerce::reset_days(now, end, 1), Some(2));
    assert_eq!(commerce::reset_days(now, end, 2), None);
    assert_eq!(commerce::reset_days(now, 0, 0), None);
}

#[laravel::test]
async fn imported_group_override_matches_feed_node_and_billing(_app: Application) -> laravel::Result<()> {
    let dump = json!({
        "groups":[{"id":92,"name":"Plan group"},{"id":93,"name":"Override"}],
        "plans":[{"id":15,"name":"Base","group_id":92,"month_price":2000,"transfer_enable":5}],
        "users":[{"email":"override@example.org","plan_id":15,"group_id":93,"transfer_enable":1024,"expired_at":null}],
        "nodes":[
            {"name":"Base","host":"base.example.org","port":443,"type":"vmess","plan_id":15,"group_id":[92],"show":true},
            {"name":"Override","host":"other.example.org","port":443,"type":"vmess","plan_id":15,"group_id":[93],"show":true}
        ]
    });
    platform::import_legacy_json(&dump, false).await?;
    let sub = Subscription::query().first_or_fail().await?;
    let feed = protocols::available_nodes_for_user(sub.user_id, &sub).await?;
    assert_eq!(feed.len(), 1);
    assert_eq!(feed[0].node.name, "Override");
    let reports = std::collections::BTreeMap::from([(sub.user_id, [20, 30])]);
    for node in protocols::load_full_nodes().await? {
        let users = protocols::eligible_users_for_node(&node).await?;
        assert_eq!(users.len(), usize::from(node.node.name == "Override"));
        protocols::record_node_push(&node, None, &reports).await?;
    }
    // Both nodes' reports count: a node says who used it, not who may.
    assert_eq!(Subscription::find_or_fail(sub.id).await?.used_bytes, 100);
    Ok(())
}
