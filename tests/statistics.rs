//! The dashboard's numbers and the daily work, by the days of PHP Irboard: they begin at midnight in
//! Shanghai.

use app::{
    models::{
        Administrator, CommissionLog, DailyStat, Node, Order, OrderExtra, Plan, PlanExtra, StatServer, Subscription,
        Ticket, TicketMessage, TrafficLog, User,
    },
    services::{
        auth_api,
        calendar::{self, DAY},
        commerce, platform, settings, statistics,
    },
};
use axum::http::HeaderMap;
use laravel::{
    db,
    hash::PasswordHash,
    model::{create, update},
    testing::prelude::*,
    time::Timestamp,
};
use serde_json::{Value, json};

const GB: i64 = 1 << 30;
/// Nobody signs in with a password here.
const HASHED: &str = "$2y$04$KbQi1Wv2Yb1uYb1uYb1uYOe1yqUe1yqUe1yqUe1yqUe1yqUe1yqUe";

async fn admin() -> laravel::Result<String> {
    let user = account("boss@example.com").await?;
    create!(Administrator { user_id: user.id }).await?;
    Ok(auth_api::issue_session(&user, &HeaderMap::new()).await?.0)
}

async fn account(email: &str) -> laravel::Result<User> {
    let user = create!(User {
        name: "Somebody",
        email,
        password: PasswordHash::from(HASHED),
    })
    .await?;
    auth_api::ensure_profile(user.id).await?;
    Ok(user)
}

async fn get(app: &Application, auth: &str, path: &str) -> Value {
    let answer = app
        .get(format!("/api/v1/admin/{path}"))
        .header("Authorization", auth)
        .await;
    answer.assert_ok();
    answer.json()
}

/// An account that registered at `at`.
async fn user(number: u32, at: i64, invited_by: Option<u64>) -> laravel::Result<User> {
    let user = account(&format!("user{number}@example.com")).await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile {
        invite_user_id: invited_by.map(|id| id as i64),
    })
    .await?;
    let at = Timestamp::from_second(at).unwrap();
    db::query!("UPDATE users SET created_at = {at} WHERE id = {user.id}")
        .update()
        .await?;
    Ok(user)
}

async fn plan() -> laravel::Result<Plan> {
    let plan = create!(Plan {
        name: "Plan",
        quota_gib: 10_i64,
        months: 1_i32,
        price: 1000_i64,
        enabled: true
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        content: "",
        sort: 0_i32,
        renew: true,
        show: true,
        carry_over_days: false,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
    })
    .await?;
    Ok(plan)
}

/// An order made at `made` and, when it was, paid at `paid`.
async fn order(
    user: &User,
    plan: &Plan,
    amount: i64,
    state: &str,
    made: i64,
    paid: Option<i64>,
) -> laravel::Result<u64> {
    let order = create!(Order {
        user_id: user.id,
        plan_id: plan.id,
        name: "Plan",
        amount,
        status: state,
    })
    .await?;
    create!(OrderExtra {
        order_id: order.id,
        trade_no: &format!("T{}", order.id),
        period: "month_price",
        order_type: 1_i32,
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        is_gift: false,
        exchange_rate: 0_i64,
        source: "web",
        commission_status: 0_i32,
        commission_balance: 0_i64,
        paid_at: paid,
    })
    .await?;
    let made = Timestamp::from_second(made).unwrap();
    db::query!("UPDATE orders SET created_at = {made} WHERE id = {order.id}")
        .update()
        .await?;
    Ok(order.id)
}

#[laravel::test]
async fn a_day_of_the_dashboard_begins_at_midnight_in_shanghai(app: Application) -> laravel::Result<()> {
    let auth = admin().await?;
    let today = calendar::today();
    let month = calendar::month_start(today);
    let plan = plan().await?;
    let inviter = user(1, month - 40 * DAY, None).await?;
    // A second before midnight belongs to yesterday.
    let customer = user(2, today - 1, Some(inviter.id)).await?;
    let newcomer = user(3, today, None).await?;

    order(&customer, &plan, 100, "completed", today - 1, Some(today + 5)).await?;
    order(&customer, &plan, 30, "completed", today, Some(today)).await?;
    order(&customer, &plan, 7, "processing", today + 1, Some(today + 1)).await?;
    order(&customer, &plan, 1000, "pending", today + 1, None).await?;
    order(&newcomer, &plan, 2000, "cancelled", today + 1, None).await?;
    let waits = order(&newcomer, &plan, 50, "completed", today + 2, Some(today + 2)).await?;
    db::query!(
        "UPDATE order_extras SET commission_status = 0, commission_balance = 5, invite_user_id = {inviter.id} \
         WHERE order_id = {waits}"
    )
    .update()
    .await?;
    for (amount, at) in [(9_i64, today - 1), (4, today)] {
        let log = create!(CommissionLog {
            invite_user_id: inviter.id,
            user_id: customer.id,
            trade_no: &format!("C{amount}"),
            order_amount: 90_i64,
            get_amount: amount,
            level: 1_i32,
        })
        .await?;
        let at = Timestamp::from_second(at).unwrap();
        db::query!("UPDATE commission_logs SET created_at = {at} WHERE id = {log.id}")
            .update()
            .await?;
    }

    let data = get(&app, &auth, "stat/getOverride").await["data"].clone();
    assert_eq!(data["day_income"], 87);
    // The first of the month is also the first day yesterday is not part of it.
    let earlier = if month == today { 0 } else { 100 };
    assert_eq!(data["month_income"], 87 + earlier);
    assert_eq!(data["last_month_income"], 100 - earlier);
    // The newcomer, and the administrator who registered just now.
    assert_eq!(data["day_register_total"], 2);
    assert_eq!(data["month_register_total"], if month == today { 2 } else { 3 });
    // How many, not how much.
    assert_eq!(data["commission_pending_total"], 1);
    let both =
        data["commission_month_payout"].as_i64().unwrap() + data["commission_last_month_payout"].as_i64().unwrap();
    assert_eq!(both, 13);

    let yesterday = statistics::count_day(today - DAY).await?;
    assert_eq!((yesterday.order_count, yesterday.order_total), (1, 100));
    // It was ordered yesterday and paid today.
    assert_eq!((yesterday.paid_count, yesterday.paid_total), (0, 0));
    assert_eq!((yesterday.commission_count, yesterday.commission_total), (1, 9));
    assert_eq!((yesterday.register_count, yesterday.invite_count), (1, 1));
    let day = statistics::count_day(today).await?;
    assert_eq!((day.order_count, day.order_total), (5, 3087));
    assert_eq!((day.paid_count, day.paid_total), (4, 187));
    // Counting again changes the row and adds none.
    statistics::count_day(today).await?;
    assert_eq!(DailyStat::query().count().await?, 2);
    Ok(())
}

#[laravel::test]
async fn the_chart_has_every_day_since_the_panel_was_last_on(app: Application) -> laravel::Result<()> {
    let auth = admin().await?;
    let today = calendar::today();
    user(1, today - 5 * DAY, None).await?;
    assert_eq!(get(&app, &auth, "stat/getOrder").await["data"], json!([]));

    let yesterday = statistics::count_days().await?;
    assert_eq!(yesterday.day, today - DAY);
    statistics::count_days().await?;
    let points = get(&app, &auth, "stat/getOrder").await["data"]
        .as_array()
        .unwrap()
        .clone();
    // PHP's page draws the days in the order they come, five lines a day.
    assert_eq!(points.len() % 5, 0);
    assert!(points.is_sorted_by_key(|point| point["record_at"].as_i64()));
    assert_eq!(points.last().unwrap()["record_at"], today - DAY);
    assert_eq!(points.last().unwrap()["type"], "تعداد ثبت‌نام");
    let registered: Vec<i64> = points
        .iter()
        .filter(|point| point["key"] == "register_count" && point["value"] == 1)
        .map(|point| point["record_at"].as_i64().unwrap())
        .collect();
    assert_eq!(registered, [today - 5 * DAY]);
    Ok(())
}

#[laravel::test]
async fn yesterdays_ranking_leaves_today_out(app: Application) -> laravel::Result<()> {
    let auth = admin().await?;
    let today = calendar::today();
    let plan = plan().await?;
    let mut nodes = Vec::new();
    for number in 0..17_u32 {
        nodes.push(
            create!(Node {
                plan_id: plan.id,
                protocol: "vless",
                name: &format!("Node {number}"),
                host: "node.example.com",
                port: 443_i32,
                secret_hash: &format!("h{number}"),
                enabled: true,
                seen: 0_i64,
            })
            .await?,
        );
    }
    let user = user(1, today, None).await?;
    for (number, node) in nodes.iter().enumerate() {
        let used = GB * (number as i64 + 1);
        for (day, used) in [(today - DAY, used), (today, GB)] {
            create!(StatServer {
                node_id: node.id,
                protocol: "vless",
                day: day,
                uploaded: 0_i64,
                downloaded: used
            })
            .await?;
            create!(TrafficLog {
                node_id: node.id,
                user_id: user.id,
                day: day,
                uploaded: used,
                downloaded: 0_i64
            })
            .await?;
        }
    }

    let rows = get(&app, &auth, "stat/getServerLastRank").await["data"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 15);
    assert_eq!(rows[0]["server_name"], "Node 16");
    assert_eq!(rows[0]["server_type"], "vless");
    assert_eq!(rows[0]["total"], 17.0);
    let rows = get(&app, &auth, "stat/getServerTodayRank").await["data"].clone();
    assert!(rows.as_array().unwrap().iter().all(|row| row["total"] == 1.0));

    let rows = get(&app, &auth, "stat/getUserLastRank").await["data"].clone();
    assert_eq!(
        (rows[0]["email"].as_str(), rows[0]["total"].as_f64()),
        (Some("user1@example.com"), Some(153.0))
    );
    let rows = get(&app, &auth, "stat/getUserTodayRank").await["data"].clone();
    assert_eq!(rows[0]["total"], 17.0);

    // One row per day for the account, whatever it was connected to.
    let page = get(
        &app,
        &auth,
        &format!("stat/getStatUser?user_id={}&pageSize=10&current=1", user.id),
    )
    .await;
    assert_eq!(page["total"], 2);
    assert_eq!(page["data"][0]["record_at"], today);
    assert_eq!(page["data"][0]["u"], 17 * GB);
    assert_eq!(page["data"][1]["u"], 153 * GB);
    app.get("/api/v1/admin/stat/getStatUser")
        .header("Authorization", &auth)
        .await
        .assert_status(422);
    Ok(())
}

#[laravel::test]
async fn only_an_answered_ticket_is_closed_by_itself(app: Application) -> laravel::Result<()> {
    let auth = admin().await?;
    let now = laravel::now().timestamp().as_second();
    let boss = User::query().first().await?.unwrap();
    let mut tickets = Vec::new();
    // Who wrote last, and how many hours ago.
    for (number, (answered, hours)) in [(true, 25), (false, 500), (true, 23)].into_iter().enumerate() {
        let customer = user(number as u32, now, None).await?;
        let ticket = create!(Ticket {
            user_id: customer.id,
            subject: "Help",
            level: 1_i32,
            closed: false
        })
        .await?;
        for (writer, ago) in [(boss.id, hours + 1), (customer.id, hours + 1), (boss.id, hours)] {
            if writer == boss.id && !answered {
                continue;
            }
            let message = create!(TicketMessage {
                ticket_id: ticket.id,
                user_id: writer,
                message: "..."
            })
            .await?;
            let at = Timestamp::from_second(now - ago * 3600).unwrap();
            db::query!("UPDATE ticket_messages SET created_at = {at} WHERE id = {message.id}")
                .update()
                .await?;
        }
        tickets.push(ticket.id);
    }
    assert_eq!(
        get(&app, &auth, "stat/getOverride").await["data"]["ticket_pending_total"],
        1
    );
    assert_eq!(platform::auto_close_stale_tickets().await?, 1);
    let open: Vec<u64> = Ticket::query()
        .filter(Ticket::closed.eq(false))
        .order_by(Ticket::id.asc())
        .pluck(Ticket::id)
        .await?;
    assert_eq!(open, tickets[1..]);
    Ok(())
}

#[laravel::test]
async fn a_new_month_begins_once_and_for_everybody(_app: Application) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let plan = plan().await?;
    // By the day the subscription ends: it is that day of the month today.
    settings::set("reset_traffic_method", "1").await?;
    let same_day = calendar::date(now)
        .unwrap()
        .checked_add(laravel::time::ToSpan::months(2))
        .unwrap();
    let ends = same_day.in_tz(calendar::ZONE).unwrap().timestamp().as_second() + DAY - 60;
    let mut accounts = Vec::new();
    for number in 0..3_u32 {
        let user = user(number, now, None).await?;
        let expires = if number == 2 { now + 3 * DAY } else { ends };
        accounts.push(
            create!(Subscription {
                user_id: user.id,
                plan_id: plan.id,
                expires: expires,
                quota_bytes: 10 * GB,
                used_bytes: 5 * GB,
                uploaded: GB,
            })
            .await?
            .id,
        );
    }
    let used = async || {
        Subscription::query()
            .order_by(Subscription::id.asc())
            .pluck(Subscription::used_bytes)
            .await
    };
    // On the last day of a short month everybody is due whose day it does not have.
    let due = commerce::reset_monthly_traffic().await?;
    assert_eq!((due, used().await?), (2, vec![0, 0, 5 * GB]));
    let first = accounts[0];
    db::query!("UPDATE subscriptions SET used_bytes = 7 WHERE id = {first}")
        .update()
        .await?;
    assert_eq!(commerce::reset_monthly_traffic().await?, 0);
    assert_eq!(used().await?[0], 7);
    // The next day is a new one.
    settings::set("traffic_reset_day", (calendar::today() - DAY).to_string()).await?;
    assert_eq!(commerce::reset_monthly_traffic().await?, 1);
    Ok(())
}
