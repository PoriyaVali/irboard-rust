//! From a node's report to the accounts, the wallets and the statistics: every byte once. The first
//! tests are those of `tests/Feature/TrafficLedgerTest.php` in PHP Irboard.

use app::{
    models::{
        NodeExtra, Plan, Posting, ServerGroup, StatServer, Subscription, TrafficLog, TrafficReport, User, UserGroup,
        UserGroupUsage,
    },
    services::{auth_api, billing, calendar, protocols, settings},
};
use laravel::{
    model::{create, update},
    testing::{TestResponse, prelude::*},
    time::ToSpan,
};
use serde_json::Value;
use std::collections::BTreeMap;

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

/// A group, for sale by the gigabyte when it has a price.
async fn group(name: &str, price: i64) -> laravel::Result<u64> {
    let group = create!(ServerGroup {
        name,
        addon_enabled: price > 0,
        price_per_gb: price,
        addon_note: "",
    })
    .await?;
    Ok(group.id)
}

async fn node(kind: &str, groups: &[u64], more: Value) -> laravel::Result<u64> {
    let mut settings = json!({"name": "node", "host": "a.example.org", "port": 443, "group_id": groups});
    settings
        .as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    Ok(protocols::save_node(kind, &settings).await?.node.id)
}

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
        expires: 0_i64,
        quota_bytes: 100 * GIB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    auth_api::ensure_access_key(user.id).await?;
    Ok(user)
}

async fn grant(user: &User, group: u64, is_paid: bool) -> laravel::Result<UserGroup> {
    create!(UserGroup {
        user_id: user.id,
        group_id: group,
        is_paid,
        unbilled_bytes: 0_i64,
    })
    .await
}

async fn top_up(user: &User, amount: i64) -> laravel::Result<()> {
    let reference = format!("test:{}:{amount}", user.id);
    create!(Posting {
        user_id: user.id,
        amount,
        reference: &reference,
    })
    .await?;
    Ok(())
}

async fn subscription(user: &User) -> laravel::Result<Subscription> {
    Subscription::query()
        .filter(Subscription::user_id.eq(user.id))
        .first_or_fail()
        .await
}

/// [upload, download] that counts against the plan.
async fn usage(user: &User) -> laravel::Result<[i64; 2]> {
    let plan = subscription(user).await?;
    Ok([plan.uploaded, plan.used_bytes - plan.uploaded])
}

/// What is left in the wallet, and the bytes of this grant that are not paid for yet.
async fn owed(user: &User, grant: &UserGroup) -> laravel::Result<(i64, i64)> {
    let unbilled = UserGroup::find_or_fail(grant.id).await?.unbilled_bytes;
    Ok((billing::balance(user.id).await?, unbilled))
}

fn path(action: &str, kind: &str, node: u64) -> String {
    format!("/api/v1/server/UniProxy/{action}?node_type={kind}&node_id={node}&token={TOKEN}")
}

async fn push(app: &Application, (kind, node): (&str, u64), name: &str, traffic: Value) -> TestResponse {
    app.post(path("push", kind, node))
        .header("X-Report-Id", name)
        .json(traffic)
        .await
}

/// A report that is taken: its name, and [upload, download] of each account.
async fn report(app: &Application, node: (&str, u64), name: &str, traffic: &[(&User, [i64; 2])]) {
    let traffic: serde_json::Map<String, Value> = traffic
        .iter()
        .map(|(user, bytes)| (user.id.to_string(), json!(bytes)))
        .collect();
    let answer = push(app, node, name, traffic.into()).await;
    answer.assert_ok();
    assert_eq!(answer.json(), json!({"data": true}));
}

/// The days' rows of all accounts, added up by the rate they were counted at.
async fn by_rate() -> laravel::Result<BTreeMap<String, [i64; 2]>> {
    let mut rates: BTreeMap<String, [i64; 2]> = BTreeMap::new();
    for row in TrafficLog::query().get().await? {
        let sum = rates.entry(row.rate).or_default();
        *sum = [sum[0] + row.uploaded, sum[1] + row.downloaded];
    }
    Ok(rates)
}

fn rates<const N: usize>(rates: [(&str, [i64; 2]); N]) -> BTreeMap<String, [i64; 2]> {
    rates.map(|(rate, bytes)| (rate.to_owned(), bytes)).into()
}

/// Node, upload, download and day in the statistics of the nodes.
async fn of_nodes() -> laravel::Result<Vec<(u64, i64, i64, i64)>> {
    Ok(StatServer::query()
        .order_by(StatServer::node_id.asc())
        .order_by(StatServer::day.asc())
        .get()
        .await?
        .into_iter()
        .map(|row| (row.node_id, row.uploaded, row.downloaded, row.day))
        .collect())
}

#[laravel::test]
async fn reports_of_all_nodes_become_one_row_each(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("group", 0).await?);
    let first = ("vless", node("vless", &[group], json!({"rate": "1.5"})).await?);
    let second = ("vless", node("vless", &[group], json!({"rate": "1"})).await?);
    let trojan = ("trojan", node("trojan", &[group], json!({"rate": "1.5"})).await?);
    let (one, two) = (customer(&plan, group).await?, customer(&plan, group).await?);
    let mut before = subscription(&one).await?;
    update!(before {
        uploaded: 7_i64,
        used_bytes: 7_i64
    })
    .await?;
    for name in ["report-00000001", "report-00000001"] {
        report(&app, first, name, &[(&one, [100, 200]), (&two, [10, 20])]).await;
    }
    report(&app, first, "report-00000002", &[(&one, [1, 3])]).await;
    // Another node may call its report the same.
    report(&app, second, "report-00000001", &[(&one, [1000, 0])]).await;
    report(&app, trojan, "report-00000001", &[(&one, [5, 5])]).await;
    // Two reports without a name are two reports.
    for name in ["", ""] {
        report(&app, first, name, &[(&two, [1, 1])]).await;
    }
    assert_eq!(usage(&one).await?, [7 + 150 + 1 + 1000 + 7, 300 + 4 + 7]);
    assert_eq!(usage(&two).await?, [15 + 1 + 1, 30 + 1 + 1]);
    assert_eq!(by_rate().await?, rates([("1.00", [1000, 0]), ("1.50", [118, 230])]));
    assert_eq!(TrafficLog::query().count().await?, 4);
    let today = calendar::today();
    assert_eq!(
        of_nodes().await?,
        [
            (first.1, 113, 225, today),
            (second.1, 1000, 0, today),
            (trojan.1, 5, 5, today)
        ]
    );

    // The next minute adds to the same rows, a late retry to nothing, and a new rate counts from now on.
    report(&app, first, "report-00000002", &[(&one, [1, 3])]).await;
    report(&app, trojan, "report-00000002", &[(&one, [1, 1])]).await;
    let mut extra = NodeExtra::query()
        .filter(NodeExtra::node_id.eq(trojan.1))
        .first_or_fail()
        .await?;
    update!(extra { rate: "2" }).await?;
    report(&app, trojan, "report-00000003", &[(&one, [1, 1])]).await;
    assert_eq!(usage(&one).await?, [1165 + 1 + 2, 311 + 1 + 2]);
    assert_eq!(
        by_rate().await?,
        rates([("1.00", [1000, 0]), ("1.50", [119, 231]), ("2.00", [1, 1])])
    );
    assert_eq!(of_nodes().await?[2], (trojan.1, 7, 7, today));

    // More than a counter holds is a full counter, and everything can still be read.
    for name in ["report-00000004", "report-00000005"] {
        report(&app, second, name, &[(&one, [i64::MAX, 0])]).await;
    }
    assert_eq!(subscription(&one).await?.used_bytes, i64::MAX);
    assert_eq!(of_nodes().await?[1].1, i64::MAX);
    Ok(())
}

#[laravel::test]
async fn traffic_counts_for_the_day_its_report_arrived_on(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("group", 0).await?);
    let node = ("vless", node("vless", &[group], json!({})).await?);
    let user = customer(&plan, group).await?;
    let midnight = calendar::today() + calendar::DAY;
    let left = midnight - laravel::now().timestamp().as_second();
    app.travel((left - 1).seconds());
    report(&app, node, "before-midnight", &[(&user, [10, 20])]).await;
    app.travel(2.seconds());
    report(&app, node, "after-midnight", &[(&user, [1, 2])]).await;
    assert_eq!(
        of_nodes().await?,
        [(node.1, 10, 20, midnight - calendar::DAY), (node.1, 1, 2, midnight)]
    );
    assert_eq!(TrafficLog::query().count().await?, 2);
    Ok(())
}

#[laravel::test]
async fn an_account_was_last_online_when_a_node_last_reported_its_traffic(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("group", 0).await?);
    let node = ("vless", node("vless", &[group], json!({})).await?);
    let (one, two) = (customer(&plan, group).await?, customer(&plan, group).await?);
    assert_eq!(subscription(&one).await?.online_at, 0);
    report(&app, node, "report-00000001", &[(&one, [1, 2]), (&two, [3, 4])]).await;
    let first = laravel::now().timestamp().as_second();
    app.travel(60.seconds());
    report(&app, node, "report-00000002", &[(&two, [3, 4])]).await;
    assert_eq!(
        (subscription(&one).await?.online_at, subscription(&two).await?.online_at),
        (first, first + 60)
    );
    Ok(())
}

#[laravel::test]
async fn only_a_bought_group_with_a_price_is_paid_from_the_wallet(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let plan = plan().await?;
    let (base, relay, gift) = (
        group("plans", 0).await?,
        group("relay", 1000).await?,
        group("gift", 0).await?,
    );
    let tunnel = ("vless", node("vless", &[relay], json!({"rate": "1.5"})).await?);
    let shared = ("vless", node("vless", &[relay, base, gift], json!({})).await?);
    let (buyer, guest) = (customer(&plan, base).await?, customer(&plan, base).await?);
    top_up(&buyer, 10_000).await?;
    top_up(&guest, 10_000).await?;
    let (bought, given) = (grant(&buyer, relay, true).await?, grant(&guest, relay, false).await?);

    // A gigabyte counts one and a half times here. Money is taken in whole units, the rest waits.
    for name in ["report-00000001", "report-00000001"] {
        report(&app, tunnel, name, &[(&buyer, [GIB, 1000]), (&guest, [GIB, 1000])]).await;
    }
    assert_eq!(owed(&buyer, &bought).await?, (8_500, 1500));
    assert_eq!(usage(&buyer).await?, [0, 0]);
    assert_eq!(owed(&guest, &given).await?, (10_000, 0));
    assert_eq!(usage(&guest).await?, [GIB / 2 * 3, 1500]);
    // The statistics hold what both used, and both were online.
    assert_eq!(by_rate().await?, rates([("1.50", [2 * GIB, 2000])]));
    assert!(subscription(&buyer).await?.online_at > 0);
    // The plan's group opens this node to the buyer too: nothing to pay there.
    report(&app, shared, "report-00000001", &[(&buyer, [70, 30])]).await;
    assert_eq!(
        (owed(&buyer, &bought).await?, usage(&buyer).await?),
        ((8_500, 1500), [70, 30])
    );

    // One entry of the wallet and one of the usage a day, however often the nodes report.
    report(&app, tunnel, "report-00000002", &[(&buyer, [GIB, 0])]).await;
    assert_eq!(owed(&buyer, &bought).await?, (7_000, 1500));
    let today = calendar::today();
    let date = calendar::date(today).unwrap();
    let paid = Posting::query()
        .filter(Posting::user_id.eq(buyer.id) & Posting::amount.lt(0_i64))
        .get()
        .await?;
    assert_eq!(paid.len(), 1);
    assert_eq!(
        (paid[0].amount, &paid[0].reference),
        (-3_000, &format!("addon:{relay}:{}:{date}", buyer.id))
    );
    let used = UserGroupUsage::query().get().await?;
    assert_eq!(used.len(), 1);
    assert_eq!(
        (used[0].user_id, used[0].group_id, used[0].day),
        (buyer.id, relay, today)
    );
    assert_eq!((used[0].bytes, used[0].charged), (3 * GIB + 1500, 3_000));

    // A wallet pays what it holds and no more. What it has no money for waits until it has some.
    report(&app, tunnel, "report-00000003", &[(&buyer, [10 * GIB, 0])]).await;
    assert_eq!(owed(&buyer, &bought).await?, (0, 8 * GIB + 1500));
    top_up(&buyer, 20_000).await?;
    report(&app, tunnel, "report-00000004", &[(&buyer, [2, 2])]).await;
    assert_eq!(owed(&buyer, &bought).await?, (12_000, 1506));

    // No longer for sale, or run out: the traffic counts like everybody else's.
    let mut tier = ServerGroup::find_or_fail(relay).await?;
    update!(tier { addon_enabled: false }).await?;
    report(&app, tunnel, "report-00000005", &[(&buyer, [GIB, 0])]).await;
    assert_eq!(usage(&buyer).await?, [70 + GIB / 2 * 3, 30]);
    update!(tier { addon_enabled: true }).await?;
    let mut ended = UserGroup::find_or_fail(bought.id).await?;
    update!(ended {
        expired_at: Some(laravel::now().timestamp().as_second())
    })
    .await?;
    report(&app, tunnel, "report-00000006", &[(&buyer, [0, GIB])]).await;
    assert_eq!(usage(&buyer).await?, [70 + GIB / 2 * 3, 30 + GIB / 2 * 3]);
    assert_eq!(owed(&buyer, &bought).await?, (12_000, 1506));
    Ok(())
}

#[laravel::test]
async fn a_mihomo_node_serves_and_bills_the_customers_of_its_relays(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let plan = plan().await?;
    let (own, free, hidden, priced) = (
        group("own", 0).await?,
        group("relay", 0).await?,
        group("hidden", 0).await?,
        group("tunnel", 1000).await?,
    );
    let managed = |more: Value| {
        let mut settings = json!({"managed": 1, "username": "{{uuid}}", "password": "{{uuid}}"});
        settings
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        settings
    };
    let root = node("socks5", &[own], managed(json!({}))).await?;
    let below = async |parent: u64, group: u64, show: bool| {
        node(
            "socks5",
            &[group],
            managed(json!({"parent_id": parent, "show": show, "host": format!("{group}.example.org")})),
        )
        .await
    };
    let middle = below(root, hidden, false).await?;
    below(root, free, true).await?;
    // Published, though the relay it hangs on is not.
    below(middle, priced, true).await?;
    // Relays of the other kinds have customers of their own.
    let vless = node("vless", &[own], json!({})).await?;
    node("vless", &[free], json!({"parent_id": vless, "host": "b.example.org"})).await?;

    let of_own = customer(&plan, own).await?;
    let of_relay = customer(&plan, free).await?;
    let of_hidden = customer(&plan, hidden).await?;
    let buyer = customer(&plan, hidden).await?;
    top_up(&buyer, 5_000).await?;
    let bought = grant(&buyer, priced, true).await?;
    let served = async |kind: &str, node: u64| {
        let answer = app.get(path("user", kind, node)).await.json();
        let users = answer["users"].as_array().unwrap().iter();
        users.filter_map(|user| user["id"].as_u64()).collect::<Vec<_>>()
    };
    assert_eq!(served("socks5", root).await, [of_own.id, of_relay.id, buyer.id]);
    assert_eq!(served("vless", vless).await, [of_own.id]);

    let used: &[(&User, [i64; 2])] = &[(&of_relay, [GIB, 0]), (&of_hidden, [GIB, 0]), (&buyer, [GIB, 0])];
    report(&app, ("socks5", root), "report-00000001", used).await;
    assert_eq!(
        (owed(&buyer, &bought).await?, usage(&buyer).await?),
        ((4_000, 0), [0, 0])
    );
    // Every account of a report is counted, also one the node should not have let in.
    for user in [&of_relay, &of_hidden] {
        assert_eq!(usage(user).await?, [GIB, 0]);
    }
    Ok(())
}

#[laravel::test]
async fn a_report_with_a_mistake_is_refused_in_phps_words(app: Application) -> laravel::Result<()> {
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("group", 0).await?);
    let node = ("vless", node("vless", &[group], json!({"rate": "1.5"})).await?);
    let user = customer(&plan, group).await?;
    let (shape, pair) = (
        "Traffic must map user ids to [upload, download] bytes.",
        "Each positive user id needs exactly [upload, download].",
    );
    let (integers, range) = (
        "Byte counts must be non-negative integers.",
        "Traffic counters exceed the supported integer range.",
    );
    for (sent, field, words) in [
        (json!(5), "traffic", shape),
        (json!([[1, 2]]), "traffic", pair),
        (json!({"a": [1, 2], (user.id.to_string()): [1, 2]}), "traffic", pair),
        (json!({"0": [1, 2]}), "traffic", pair),
        (json!({"999": [1]}), "traffic", pair),
        (json!({"999": {"u": 1, "d": 2}}), "traffic", pair),
        (
            json!({"999": ["3", 4], (user.id.to_string()): [1, 2]}),
            "traffic.999",
            integers,
        ),
        (json!({"999": [-1, 0]}), "traffic.999", integers),
        (json!({"999": [i64::MAX / 2, 1]}), "traffic.999", range),
    ] {
        let answer = push(&app, node, "report-00000001", sent).await;
        answer.assert_status(422);
        assert_eq!(
            answer.json(),
            json!({"message": "The given data was invalid.", "errors": {(field): [words]}})
        );
    }
    let unreadable = app
        .post(path("push", node.0, node.1))
        .header("Content-Type", "application/json")
        .body("{")
        .await;
    unreadable.assert_status(400);
    assert_eq!(unreadable.json(), json!({"message": "Invalid traffic JSON"}));
    assert_eq!(usage(&user).await?, [0, 0]);
    // Put right, it arrives under the same name.
    report(&app, node, "report-00000001", &[(&user, [10, 20])]).await;
    assert_eq!(usage(&user).await?, [15, 30]);
    Ok(())
}

#[laravel::test]
async fn names_of_reports_are_kept_for_a_day_and_an_idle_node_leaves_none(app: Application) -> laravel::Result<()> {
    app.freeze_second();
    settings::set("server_token", TOKEN).await?;
    let (plan, group) = (plan().await?, group("group", 0).await?);
    let node = ("vless", node("vless", &[group], json!({})).await?);
    let user = customer(&plan, group).await?;
    let heard = async || {
        let extra = NodeExtra::query()
            .filter(NodeExtra::node_id.eq(node.1))
            .first_or_fail()
            .await?;
        Ok::<_, laravel::Error>((extra.online_count, extra.last_push_at))
    };
    let start = laravel::now().timestamp().as_second();
    report(&app, node, "report-00000001", &[(&user, [1, 2])]).await;
    assert_eq!(heard().await?, (1, start));
    app.travel(60.seconds());
    report(&app, node, "report-00000002", &[]).await;
    assert_eq!(heard().await?, (0, start + 60));
    assert_eq!(TrafficReport::query().count().await?, 1);
    for (hours, kept) in [(23, 1), (2, 0)] {
        app.travel(hours.hours());
        app.command("log:prune").await.assert_successful();
        assert_eq!(TrafficReport::query().count().await?, kept);
    }
    Ok(())
}
