//! What a purchase earns: the inviter's commission and the customer's loyalty points. The cases are
//! those of PHP Irboard's `CheckCommission`, `LoyaltyPointsTest`, `LoyaltyPayAndStreakTest` and
//! `LoyaltyBackfillTest`.

use app::{
    models::{Coupon, LoyaltyLog, Order, OrderExtra, Plan, PlanExtra, Posting, Subscription, User, UserProfile},
    services::{
        auth_api, billing,
        commerce::{self, OrderOptions},
        commissions, delivery, loyalty, payments,
        protocols::BYTES_PER_GB,
        settings,
    },
};
use axum::http::HeaderMap;
use laravel::{
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};

const DAY: i64 = 86_400;

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

async fn plan(price: i64) -> laravel::Result<Plan> {
    let plan = create!(Plan {
        name: "پلن",
        quota_gib: 100_i64,
        months: 1_i32,
        price,
        enabled: true,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        content: "",
        sort: 0_i32,
        carry_over_days: true,
        renew: true,
        show: true,
        month_price: Some(price),
        onetime_price: Some(price),
        reset_price: Some(price),
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
    })
    .await?;
    Ok(plan)
}

async fn account(inviter: Option<&User>) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    if let Some(inviter) = inviter {
        update!(profile {
            invite_user_id: Some(inviter.id as i64)
        })
        .await?;
    }
    Ok(user)
}

async fn profile(user: &User) -> laravel::Result<UserProfile> {
    auth_api::ensure_profile(user.id).await
}

async fn deposit(user: &User, amount: i64) -> laravel::Result<()> {
    create!(Posting {
        user_id: user.id,
        amount,
        reference: &format!("seed:{}:{amount}:{}", user.id, now()),
    })
    .await?;
    Ok(())
}

async fn place(user: &User, plan: &Plan, period: &str) -> laravel::Result<(Order, OrderExtra)> {
    let options = OrderOptions {
        source: "api",
        use_wallet: true,
    };
    commerce::create_order_with_options(user.id, plan.id, period, None, None, false, options).await
}

/// An order paid at the bank, whatever the wallet did not cover.
async fn buy(user: &User, plan: &Plan, period: &str) -> laravel::Result<OrderExtra> {
    let (order, _) = place(user, plan, period).await?;
    payments::record_payment(order.id, "bank").await?;
    OrderExtra::query()
        .filter(OrderExtra::order_id.eq(order.id))
        .first_or_fail()
        .await
}

fn refused<T>(outcome: laravel::Result<T>, why: &str) {
    match outcome {
        Ok(_) => panic!("this was to be refused: {why}"),
        Err(error) => assert!(error.to_string().contains(why), "{error}"),
    }
}

// ── Commissions ────────────────────────────────────────────────────────────

#[laravel::test]
async fn a_commission_is_paid_once_the_order_has_stood_for_three_days(app: Application) -> laravel::Result<()> {
    let plan = plan(100_000).await?;
    let inviter = account(None).await?;
    let buyer = account(Some(&inviter)).await?;
    // 30,000 come from the wallet: they earned their commission when they were put there.
    deposit(&buyer, 30_000).await?;
    let extra = buy(&buyer, &plan, "month_price").await?;
    assert_eq!(extra.commission_balance, 7_000);
    app.travel(71.hours());
    commissions::check().await?;
    assert_eq!(profile(&inviter).await?.commission_balance, 0);
    app.travel(2.hours());
    for _ in 0..2 {
        commissions::check().await?;
        assert_eq!(profile(&inviter).await?.commission_balance, 7_000);
    }
    let extra = OrderExtra::find_or_fail(extra.id).await?;
    assert_eq!(
        (extra.commission_status, extra.actual_commission_balance),
        (2, Some(7_000))
    );

    // By default only the first order of an account earns one.
    assert_eq!(buy(&buyer, &plan, "month_price").await?.commission_balance, 0);
    settings::set("commission_first_time_enable", "0").await?;
    assert_eq!(buy(&buyer, &plan, "month_price").await?.commission_balance, 10_000);
    // The inviter's own kind goes before the panel's: 1 is every order, 2 the first.
    let mut own = profile(&inviter).await?;
    update!(own {
        commission_type: Some(2_i32),
        commission_rate: Some(25_i32),
    })
    .await?;
    assert_eq!(buy(&buyer, &plan, "month_price").await?.commission_balance, 0);
    update!(own {
        commission_type: Some(1_i32)
    })
    .await?;
    assert_eq!(buy(&buyer, &plan, "month_price").await?.commission_balance, 25_000);
    Ok(())
}

#[laravel::test]
async fn an_order_that_was_given_up_earns_nothing(app: Application) -> laravel::Result<()> {
    let plan = plan(100_000).await?;
    let inviter = account(None).await?;
    let buyer = account(Some(&inviter)).await?;
    let (order, extra) = place(&buyer, &plan, "month_price").await?;
    assert_eq!(extra.commission_balance, 10_000);
    commerce::cancel_order_by_id(buyer.id, order.id, false).await?;
    app.travel(100.hours());
    commissions::check().await?;
    assert_eq!(profile(&inviter).await?.commission_balance, 0);

    // One that was paid late went back to the wallet: nothing was sold either.
    deposit(&buyer, 40_000).await?;
    let (order, _) = place(&buyer, &plan, "month_price").await?;
    commerce::cancel_order_by_id(buyer.id, order.id, false).await?;
    payments::record_payment(order.id, "late").await?;
    app.travel(100.hours());
    commissions::check().await?;
    assert_eq!(profile(&inviter).await?.commission_balance, 0);
    Ok(())
}

#[laravel::test]
async fn an_order_given_up_for_another_plan_still_earns(app: Application) -> laravel::Result<()> {
    settings::set("commission_first_time_enable", "0").await?;
    let first = plan(100_000).await?;
    let inviter = account(None).await?;
    let buyer = account(Some(&inviter)).await?;
    let bought = buy(&buyer, &first, "onetime_price").await?;
    let next = plan(150_000).await?;
    let change = buy(&buyer, &next, "month_price").await?;
    assert_eq!((change.surplus_amount, change.commission_balance), (100_000, 5_000));
    assert_eq!(Order::find_or_fail(bought.order_id).await?.status, "discounted");
    app.travel(73.hours());
    commissions::check().await?;
    assert_eq!(profile(&inviter).await?.commission_balance, 15_000);
    Ok(())
}

#[laravel::test]
async fn three_levels_share_a_commission(app: Application) -> laravel::Result<()> {
    for (key, value) in [
        ("commission_distribution_enable", "1"),
        ("commission_distribution_l1", "50"),
        ("commission_distribution_l2", "30"),
        ("commission_distribution_l3", "20"),
        ("withdraw_close_enable", "1"),
    ] {
        settings::set(key, value).await?;
    }
    let plan = plan(100_000).await?;
    let top = account(None).await?;
    let middle = account(Some(&top)).await?;
    let inviter = account(Some(&middle)).await?;
    let buyer = account(Some(&inviter)).await?;
    let extra = buy(&buyer, &plan, "month_price").await?;
    app.travel(73.hours());
    commissions::check().await?;
    // Where nobody can withdraw, it is money in the wallet.
    for (who, share) in [(&inviter, 5_000), (&middle, 3_000), (&top, 2_000)] {
        assert_eq!(billing::balance(who.id).await?, share);
        assert_eq!(profile(who).await?.commission_balance, 0);
    }
    let extra = OrderExtra::find_or_fail(extra.id).await?;
    assert_eq!(extra.actual_commission_balance, Some(10_000));
    Ok(())
}

#[laravel::test]
async fn what_was_earned_moves_to_the_wallet_once(_app: Application) -> laravel::Result<()> {
    let user = account(None).await?;
    let mut own = profile(&user).await?;
    update!(own {
        commission_balance: 10_000_i64,
    })
    .await?;
    for amount in [0, -5, 10_001] {
        assert!(commissions::transfer_to_wallet(user.id, amount).await.is_err());
    }
    commissions::transfer_to_wallet(user.id, 4_000).await?;
    commissions::transfer_to_wallet(user.id, 4_000).await?;
    assert!(commissions::transfer_to_wallet(user.id, 4_000).await.is_err());
    assert_eq!(billing::balance(user.id).await?, 8_000);
    assert_eq!(profile(&user).await?.commission_balance, 2_000);
    Ok(())
}

// ── Loyalty points ─────────────────────────────────────────────────────────

async fn club() -> laravel::Result<()> {
    settings::set("loyalty_enable", "1").await
}

/// An account's points, and what it was given and has spent, oldest first.
async fn points(user: &User) -> laravel::Result<(i64, Vec<(String, i64)>)> {
    let rows = LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(user.id))
        .order_by(LoyaltyLog::id.asc())
        .get()
        .await?;
    let total: i64 = rows.iter().map(|row| row.points).sum();
    let balance = profile(user).await?.loyalty_points;
    assert_eq!(total, balance, "the history adds up");
    Ok((balance, rows.into_iter().map(|row| (row.reason, row.points)).collect()))
}

fn row(reason: &str, points: i64) -> (String, i64) {
    (reason.to_owned(), points)
}

#[laravel::test]
async fn every_order_earns_its_points_once(app: Application) -> laravel::Result<()> {
    let plan = plan(100_500).await?;
    let user = account(None).await?;
    buy(&user, &plan, "month_price").await?;
    assert_eq!(points(&user).await?, (0, vec![]), "the club is closed");

    club().await?;
    deposit(&user, 20_000).await?;
    let extra = buy(&user, &plan, "month_price").await?;
    assert_eq!(
        points(&user).await?,
        (100, vec![row("order", 100)]),
        "the wallet's part too"
    );
    // A second confirmation of the same payment changes nothing.
    payments::record_payment(extra.order_id, "again").await?;
    assert_eq!(points(&user).await?.0, 100);

    // The third in a row earns a bonus; a traffic reset is no purchase of a plan.
    buy(&user, &plan, "reset_price").await?;
    buy(&user, &plan, "month_price").await?;
    buy(&user, &plan, "month_price").await?;
    let (balance, rows) = points(&user).await?;
    assert_eq!(balance, 500);
    assert_eq!(rows[rows.len() - 1], row("streak", 100));
    assert_eq!(profile(&user).await?.loyalty_streak, 3);

    // After the plans have been over for more than two days the run begins again.
    app.travel((200 * 24).hours());
    let mut sub = Subscription::query().first_or_fail().await?;
    update!(sub {
        expires: now() - 3 * DAY
    })
    .await?;
    buy(&user, &plan, "month_price").await?;
    assert_eq!(profile(&user).await?.loyalty_streak, 1);

    // A top-up earns nothing: its points come when the wallet is spent.
    let before = points(&user).await?;
    let (order, _) = commerce::create_api_order(user.id, 0, "deposit", None, Some(500_000), false, "api").await?;
    payments::record_payment(order.id, "bank").await?;
    assert_eq!(points(&user).await?, before);
    Ok(())
}

#[laravel::test]
async fn points_pay_for_an_order_and_come_back_with_it(app: Application) -> laravel::Result<()> {
    club().await?;
    let plan = plan(100_000).await?;
    let inviter = account(None).await?;
    let user = account(Some(&inviter)).await?;
    loyalty::adjust(user.id, 1_000, "seed").await?;
    let token = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
    let post = async |what: &str, trade_no: &str| {
        app.post(format!("/api/v1/user/{what}"))
            .header("Authorization", &token)
            .json(json!({ "trade_no": trade_no }))
            .await
    };
    // 1,000 points are 40,000 tomans.
    let (order, extra) = place(&user, &plan, "month_price").await?;
    for _ in 0..2 {
        let paid = post("loyalty/pay", &extra.trade_no).await;
        paid.assert_ok();
        let paid = &paid.json()["data"];
        assert_eq!(paid["total_amount"], 60_000);
        assert_eq!(paid["loyalty_points"], 1_000);
        assert_eq!(paid["loyalty_amount"], 40_000);
        assert_eq!(paid["points"], 0);
    }
    let commission = async || {
        laravel::Result::<i64, laravel::Error>::Ok(OrderExtra::find_or_fail(extra.id).await?.commission_balance)
    };
    assert_eq!(commission().await?, 6_000, "points earn nobody a commission");
    refused(commerce::apply_coupon(user.id, &extra.trade_no, "ANY").await, "امتیاز");
    post("loyalty/unpay", &extra.trade_no).await.assert_ok();
    assert_eq!((points(&user).await?.0, commission().await?), (1_000, 10_000));
    assert_eq!(Order::find_or_fail(order.id).await?.amount, 100_000);

    post("loyalty/pay", &extra.trade_no).await.assert_ok();
    commerce::cancel_order_by_id(user.id, order.id, false).await?;
    assert_eq!(points(&user).await?.0, 1_000);
    // Paid after it was cancelled: the points have been given back, so the money goes to the wallet.
    payments::record_payment(order.id, "late").await?;
    assert_eq!(billing::balance(user.id).await?, 60_000);
    assert_eq!(points(&user).await?.0, 1_000);

    // Enough points pay everything, and only as many as it takes.
    loyalty::adjust(user.id, 9_000, "seed").await?;
    let (order, extra) = place(&user, &plan, "month_price").await?;
    assert_eq!((order.amount, extra.balance_amount), (40_000, 60_000));
    post("loyalty/pay", &extra.trade_no).await.assert_ok();
    assert_eq!(points(&user).await?.0, 9_000);
    let done = post("order/checkout", &extra.trade_no).await;
    done.assert_ok();
    assert_eq!(done.json()["type"], -1);
    assert_eq!(Order::find_or_fail(order.id).await?.status, "paid");
    // The wallet's 60,000 earned points, what points paid for did not.
    assert_eq!(points(&user).await?.0, 9_060);
    Ok(())
}

#[laravel::test]
async fn points_buy_traffic_days_and_codes(app: Application) -> laravel::Result<()> {
    club().await?;
    settings::set("loyalty_daily_limit", "3").await?;
    let plan = plan(100_000).await?;
    let user = account(None).await?;
    loyalty::adjust(user.id, 2_000, "seed").await?;
    refused(loyalty::redeem(user.id, "gb", 1).await, "اشتراک فعال");
    let end = now() + 5 * DAY;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires: end,
        quota_bytes: 100 * BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    refused(loyalty::redeem(user.id, "gb", 3).await, "ارائه نمی‌شود");
    loyalty::redeem(user.id, "gb", 5).await?;
    loyalty::redeem(user.id, "day", 1).await?;
    let sub = Subscription::query().first_or_fail().await?;
    assert_eq!((sub.quota_bytes, sub.expires), (105 * BYTES_PER_GB, end + DAY));
    let given = loyalty::redeem(user.id, "coupon", 1000).await?;
    assert_eq!(given["value"], 40_000);
    assert_eq!(points(&user).await?.0, 2_000 - 500 - 150 - 1000);

    refused(loyalty::redeem(user.id, "gb", 1).await, "۲۴ ساعت");
    app.travel(25.hours());
    refused(loyalty::redeem(user.id, "gb", 5).await, "امتیاز کافی نیست");
    loyalty::redeem(user.id, "gb", 1).await?;

    // The code is the customer's own.
    let code = given["code"].as_str().unwrap();
    let options = || OrderOptions {
        source: "api",
        use_wallet: true,
    };
    let stranger = account(None).await?;
    let order =
        commerce::create_order_with_options(stranger.id, plan.id, "month_price", Some(code), None, false, options());
    refused(order.await, "حساب دیگری");
    let (order, _) =
        commerce::create_order_with_options(user.id, plan.id, "month_price", Some(code), None, false, options())
            .await?;
    assert_eq!(order.amount, 60_000);
    assert_eq!(Coupon::first_where(Coupon::code.eq(code)).await?.unwrap().used_count, 1);
    Ok(())
}

#[laravel::test]
async fn what_was_bought_before_the_club_opened_is_credited_once(app: Application) -> laravel::Result<()> {
    let plan = plan(100_000).await?;
    let (regular, once, given_up) = (account(None).await?, account(None).await?, account(None).await?);
    for _ in 0..3 {
        buy(&regular, &plan, "month_price").await?;
        for _ in 0..20 {
            app.travel(24.hours());
            delivery::activate_due().await?;
        }
    }
    buy(&once, &plan, "month_price").await?;
    deposit(&given_up, 10_000).await?;
    let (order, _) = place(&given_up, &plan, "month_price").await?;
    commerce::cancel_order_by_id(given_up.id, order.id, false).await?;
    payments::record_payment(order.id, "late").await?;

    // While the club is closed nothing can be credited.
    assert_ne!(app.command("loyalty:backfill --apply").await.exit_code(), 0);
    club().await?;
    app.command("loyalty:backfill").await.assert_successful();
    assert_eq!(points(&regular).await?.0, 0);
    app.command(&format!("loyalty:backfill --apply --user={}", once.id))
        .await
        .assert_successful();
    assert_eq!((points(&once).await?.0, points(&regular).await?.0), (100, 0));
    for _ in 0..2 {
        app.command("loyalty:backfill --apply").await.assert_successful();
    }
    assert_eq!(points(&once).await?, (100, vec![row("history", 100)]));
    assert_eq!(
        points(&regular).await?,
        (
            400,
            vec![
                row("history", 100),
                row("history", 100),
                row("history", 100),
                row("streak", 100)
            ]
        )
    );
    assert_eq!(points(&given_up).await?, (0, vec![]));

    // The run goes on from there.
    buy(&regular, &plan, "month_price").await?;
    assert_eq!(profile(&regular).await?.loyalty_streak, 4);
    app.command("loyalty:backfill --apply").await.assert_successful();
    assert_eq!(points(&regular).await?.0, 500);
    Ok(())
}
