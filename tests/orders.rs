//! What an order costs, what it gives, and what comes back when it is given up. The cases are those
//! of PHP Irboard's `OrderMoneyFlowTest`.

use app::{
    models::{
        Coupon, CouponUsage, Order, OrderExtra, Plan, PlanExtra, Posting, Product, ProductItem, ReservedPlan,
        Subscription, User, UserProfile,
    },
    services::{
        auth_api, billing,
        commerce::{self, OrderOptions},
        delivery, giftcards, plan_credit, products,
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
use serde_json::Value;

const DAY: i64 = 86_400;

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// A plan of 100 GB, at 100,000 for a month unless the prices say otherwise.
struct Offer {
    prices: Vec<(&'static str, i64)>,
    reset: Option<i32>,
    group: Option<i64>,
    devices: Option<i32>,
    carry_over: bool,
}

impl Default for Offer {
    fn default() -> Self {
        Self {
            prices: vec![("month_price", 100_000)],
            reset: None,
            group: None,
            devices: None,
            carry_over: false,
        }
    }
}

impl Offer {
    fn at(prices: &[(&'static str, i64)]) -> Self {
        Self {
            prices: prices.to_vec(),
            ..Self::default()
        }
    }

    async fn make(self) -> laravel::Result<Plan> {
        let price = |period: &str| {
            self.prices
                .iter()
                .find(|(name, _)| *name == period)
                .map(|(_, price)| *price)
        };
        let plan = create!(Plan {
            name: "پلن",
            quota_gib: 100_i64,
            months: 1_i32,
            price: self.prices[0].1,
            enabled: true,
        })
        .await?;
        create!(PlanExtra {
            plan_id: plan.id,
            content: "",
            sort: 0_i32,
            group_id: self.group,
            device_limit: self.devices,
            reset_traffic_method: self.reset,
            carry_over_days: self.carry_over,
            renew: true,
            show: true,
            month_price: price("month_price"),
            quarter_price: price("quarter_price"),
            year_price: price("year_price"),
            onetime_price: price("onetime_price"),
            reset_price: price("reset_price"),
            usd_prices_json: "{}",
            last_exchange_rate: 0_i64,
        })
        .await?;
        Ok(plan)
    }
}

/// A customer with this plan; `used` is in gigabytes, `expires` 0 is never.
async fn customer(plan: Option<(&Plan, i64, i64)>) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    auth_api::ensure_profile(user.id).await?;
    if let Some((plan, expires, used)) = plan {
        create!(Subscription {
            user_id: user.id,
            plan_id: plan.id,
            expires,
            quota_bytes: 100 * BYTES_PER_GB,
            used_bytes: used * BYTES_PER_GB,
            uploaded: 0_i64,
        })
        .await?;
    }
    Ok(user)
}

async fn deposit(user: &User, amount: i64) -> laravel::Result<()> {
    create!(Posting {
        user_id: user.id,
        amount,
        reference: &format!("seed:{}:{amount}", user.id),
    })
    .await?;
    Ok(())
}

/// An order the customer paid at the bank `days` ago.
async fn earlier(user: &User, plan: &Plan, period: &str, amount: i64, days: i64) -> laravel::Result<Order> {
    let order = create!(Order {
        user_id: user.id,
        plan_id: plan.id,
        name: &plan.name,
        amount,
        status: "paid",
    })
    .await?;
    create!(OrderExtra {
        order_id: order.id,
        trade_no: &commerce::generate_trade_no(),
        period,
        order_type: if period == "deposit" { 9_i32 } else { 1_i32 },
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        is_gift: false,
        exchange_rate: 0_i64,
        source: "web",
        paid_at: Some(now() - days * DAY),
        commission_status: 0_i32,
        commission_balance: 0_i64,
    })
    .await?;
    Ok(order)
}

async fn queue(user: &User, plan: &Plan, order_id: i64, status: i32) -> laravel::Result<ReservedPlan> {
    create!(ReservedPlan {
        user_id: user.id,
        order_id: Some(order_id),
        plan_id: plan.id as i64,
        period: "year_price",
        quota_bytes: 100 * BYTES_PER_GB,
        duration_days: 365_i32,
        status,
        activated_at: (status == 1).then(|| now() - 3600),
    })
    .await
}

async fn place(user: &User, plan: &Plan, period: &str) -> laravel::Result<(Order, OrderExtra)> {
    place_with(user, plan, period, None, true).await
}

async fn place_with(
    user: &User,
    plan: &Plan,
    period: &str,
    code: Option<&str>,
    use_wallet: bool,
) -> laravel::Result<(Order, OrderExtra)> {
    let options = OrderOptions {
        source: "api",
        use_wallet,
    };
    commerce::create_order_with_options(user.id, plan.id, period, code, None, false, options).await
}

async fn sub_of(user: &User) -> laravel::Result<Subscription> {
    Subscription::query()
        .filter(Subscription::user_id.eq(user.id))
        .first_or_fail()
        .await
}

async fn status(id: u64) -> laravel::Result<String> {
    Ok(Order::find_or_fail(id).await?.status)
}

fn refused<T>(outcome: laravel::Result<T>, why: &str) {
    match outcome {
        Ok(_) => panic!("this was to be refused: {why}"),
        Err(error) => assert!(error.to_string().contains(why), "{error}"),
    }
}

// ── What is left of the current plan ───────────────────────────────────────

#[laravel::test]
async fn a_plan_without_traffic_is_worth_nothing(_app: Application) -> laravel::Result<()> {
    let current = Offer::default().make().await?;
    let user = customer(Some((&current, now() + 25 * DAY, 100))).await?;
    earlier(&user, &current, "month_price", 100_000, 5).await?;
    // Orders of other plans, and those that still wait or were taken out of the queue, are none of
    // the current plan's.
    let other = Offer::at(&[("year_price", 12_000_000)]).make().await?;
    earlier(&user, &other, "year_price", 12_000_000, 3).await?;
    for state in [0, 2] {
        let order = earlier(&user, &current, "year_price", 12_000_000, 2).await?;
        queue(&user, &current, order.id as i64, state).await?;
    }
    let next = Offer::at(&[("month_price", 150_000)]).make().await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert_eq!(
        (order.amount, extra.surplus_amount, extra.refund_amount),
        (150_000, 0, 0)
    );
    assert_eq!((extra.order_type, extra.surplus_order_ids), (3, None));
    Ok(())
}

#[laravel::test]
async fn the_unused_half_of_a_plan_without_an_end_is_taken_off_the_price(_app: Application) -> laravel::Result<()> {
    let current = Offer::at(&[("onetime_price", 100_000)]).make().await?;
    let user = customer(Some((&current, 0, 50))).await?;
    let bought = earlier(&user, &current, "onetime_price", 100_000, 40).await?;
    let elsewhere = Offer::default().make().await?;
    earlier(&user, &elsewhere, "onetime_price", 900_000, 30).await?;
    earlier(&user, &current, "deposit", 100_000, 20).await?;

    let next = Offer::default().make().await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert_eq!((order.amount, extra.surplus_amount), (50_000, 50_000));
    assert_eq!(plan_credit::order_ids(&extra), [bought.id]);

    // It takes the place of the old plan, whose order cannot be credited again.
    commerce::open_order(order.id, Some("bank"), false).await?;
    let sub = sub_of(&user).await?;
    assert_eq!(
        (sub.plan_id, sub.used_bytes, sub.quota_bytes),
        (next.id, 0, 100 * BYTES_PER_GB)
    );
    assert_eq!(status(bought.id).await?, "discounted");
    assert!(!delivery::is_reserved(order.id).await?);
    Ok(())
}

#[laravel::test]
async fn a_plan_that_came_from_the_queue_is_credited_with_its_own_order(_app: Application) -> laravel::Result<()> {
    let current = Offer {
        prices: vec![("year_price", 1_200_000)],
        reset: Some(2),
        ..Offer::default()
    }
    .make()
    .await?;
    let user = customer(Some((&current, now() + 1800, 0))).await?;
    let mut active = 0;
    for state in [1, 0, 2] {
        let order = earlier(&user, &current, "year_price", 1_200_000, 400).await?;
        queue(&user, &current, order.id as i64, state).await?;
        if state == 1 {
            active = order.id;
        }
    }
    let next = Offer::default().make().await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert!(extra.surplus_amount > 0);
    assert_eq!(plan_credit::order_ids(&extra), [active]);
    assert_eq!(order.amount + extra.surplus_amount, 100_000);
    Ok(())
}

#[laravel::test]
async fn without_plan_credit_only_the_customers_own_discount_is_left(_app: Application) -> laravel::Result<()> {
    settings::set("surplus_enable", "0").await?;
    let current = Offer::default().make().await?;
    let user = customer(Some((&current, 0, 0))).await?;
    earlier(&user, &current, "onetime_price", 100_000, 1).await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile { discount: 10_i32 }).await?;
    let next = Offer::default().make().await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert_eq!((order.amount, extra.discount_amount), (90_000, 10_000));
    assert_eq!(extra.surplus_order_ids, None);
    Ok(())
}

#[laravel::test]
async fn credit_beyond_the_price_goes_to_the_wallet_once_it_is_paid(_app: Application) -> laravel::Result<()> {
    let current = Offer::at(&[("onetime_price", 800_000)]).make().await?;
    let user = customer(Some((&current, 0, 0))).await?;
    let bought = earlier(&user, &current, "onetime_price", 800_000, 10).await?;
    let next = Offer::at(&[("month_price", 500_000)]).make().await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert_eq!(
        (order.amount, extra.surplus_amount, extra.refund_amount),
        (0, 800_000, 300_000)
    );
    assert_eq!(billing::balance(user.id).await?, 0);
    commerce::open_order(order.id, Some("wallet"), false).await?;
    assert_eq!(billing::balance(user.id).await?, 300_000);
    assert_eq!(status(bought.id).await?, "discounted");
    assert_eq!(sub_of(&user).await?.plan_id, next.id);
    Ok(())
}

// ── The queue ──────────────────────────────────────────────────────────────

/// A yearly plan bought a month ago, still running.
async fn on_a_yearly_plan() -> laravel::Result<(Plan, User)> {
    let plan = Offer::at(&[("year_price", 1_200_000)]).make().await?;
    let user = customer(Some((&plan, now() + 330 * DAY, 0))).await?;
    earlier(&user, &plan, "year_price", 1_200_000, 30).await?;
    Ok((plan, user))
}

#[laravel::test]
async fn a_change_waits_for_the_current_plan_at_its_full_price(app: Application) -> laravel::Result<()> {
    let (old, user) = on_a_yearly_plan().await?;
    let next = Offer {
        prices: vec![("month_price", 500_000)],
        group: Some(7),
        devices: Some(3),
        ..Offer::default()
    }
    .make()
    .await?;
    let (order, extra) = place(&user, &next, "month_price").await?;
    assert_eq!((order.amount, extra.order_type), (500_000, 3));
    assert_eq!(extra.surplus_order_ids, None);

    commerce::open_order(order.id, Some("bank"), false).await?;
    assert_eq!(status(order.id).await?, "paid");
    assert!(delivery::is_reserved(order.id).await?);
    assert_eq!(sub_of(&user).await?.plan_id, old.id);
    assert_eq!(delivery::activate_due().await?, 0);

    app.travel((330 * 24).hours());
    assert_eq!(delivery::activate_due().await?, 1);
    let sub = sub_of(&user).await?;
    assert_eq!((sub.plan_id, sub.used_bytes), (next.id, 0));
    // A month of the Persian calendar from the moment it begins.
    assert!((29 * DAY..=31 * DAY).contains(&(sub.expires - now())));
    let profile = auth_api::ensure_profile(user.id).await?;
    assert_eq!((profile.group_id, profile.device_limit), (Some(7), 3));
    assert_eq!(delivery::activate_due().await?, 0);
    Ok(())
}

#[laravel::test]
async fn behind_a_plan_without_an_end_the_queue_waits_for_its_traffic(_app: Application) -> laravel::Result<()> {
    let current = Offer::at(&[("onetime_price", 100_000)]).make().await?;
    let user = customer(Some((&current, 0, 50))).await?;
    let next = Offer::default().make().await?;
    let order = earlier(&user, &next, "month_price", 100_000, 0).await?;
    queue(&user, &next, order.id as i64, 0).await?;
    assert_eq!(delivery::activate_due().await?, 0);
    let mut sub = sub_of(&user).await?;
    update!(sub {
        used_bytes: 100 * BYTES_PER_GB
    })
    .await?;
    assert_eq!(delivery::activate_due().await?, 1);
    assert_eq!(sub_of(&user).await?.plan_id, next.id);
    Ok(())
}

#[laravel::test]
async fn a_full_queue_refuses_orders_but_no_payment(_app: Application) -> laravel::Result<()> {
    let (old, user) = on_a_yearly_plan().await?;
    let next = Offer::at(&[("month_price", 100_000), ("reset_price", 1000)])
        .make()
        .await?;
    let (order, _) = place(&user, &next, "month_price").await?;
    for n in 0..10 {
        queue(&user, &next, 1000 + n, 0).await?;
    }
    commerce::open_order(order.id, Some("bank"), false).await?;
    assert_eq!(status(order.id).await?, "paid");
    let waiting = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user.id))
        .count()
        .await?;
    assert_eq!(waiting, 11);

    refused(place(&user, &next, "month_price").await, "رزرو");
    assert_eq!(sub_of(&user).await?.plan_id, old.id);
    Ok(())
}

// ── What takes effect at once ──────────────────────────────────────────────

#[laravel::test]
async fn whoever_has_used_everything_and_buys_again_gets_fresh_traffic(_app: Application) -> laravel::Result<()> {
    for carry_over in [false, true] {
        let plan = Offer {
            carry_over,
            ..Offer::default()
        }
        .make()
        .await?;
        let end = now() + 10 * DAY;
        let user = customer(Some((&plan, end, 100))).await?;
        let (order, extra) = place(&user, &plan, "month_price").await?;
        assert_eq!((order.amount, extra.order_type), (100_000, 2));
        let opened = now();
        commerce::open_order(order.id, Some("bank"), false).await?;
        let sub = sub_of(&user).await?;
        assert_eq!((sub.used_bytes, sub.quota_bytes), (0, 100 * BYTES_PER_GB));
        // Without the days that were left, the month begins when the order was opened.
        let begun = if carry_over { end..=end } else { opened..=now() };
        let ends = commerce::add_persian_months(*begun.start(), 1)?..=commerce::add_persian_months(*begun.end(), 1)?;
        assert!(ends.contains(&sub.expires), "{carry_over}: {} in {ends:?}", sub.expires);
    }
    Ok(())
}

#[laravel::test]
async fn a_traffic_reset_is_sold_for_the_plan_that_runs(_app: Application) -> laravel::Result<()> {
    let plan = Offer::at(&[("month_price", 100_000), ("reset_price", 30_000)])
        .make()
        .await?;
    let end = now() + 10 * DAY;
    let user = customer(Some((&plan, end, 100))).await?;
    let (order, extra) = place(&user, &plan, "reset_price").await?;
    assert_eq!((order.amount, extra.order_type), (30_000, 4));
    commerce::open_order(order.id, Some("bank"), false).await?;
    let sub = sub_of(&user).await?;
    assert_eq!((sub.used_bytes, sub.expires), (0, end));

    let expired = customer(Some((&plan, now() - DAY, 100))).await?;
    refused(place(&expired, &plan, "reset_price").await, "بازنشانی");
    let other = Offer::at(&[("month_price", 100_000), ("reset_price", 30_000)])
        .make()
        .await?;
    refused(place(&user, &other, "reset_price").await, "بازنشانی");
    Ok(())
}

// ── The wallet ─────────────────────────────────────────────────────────────

#[laravel::test]
async fn an_order_that_cannot_be_written_takes_nothing_from_the_wallet(app: Application) -> laravel::Result<()> {
    let plan = Offer::default().make().await?;
    let user = customer(None).await?;
    deposit(&user, 40_000).await?;
    let token = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
    let save = async || {
        app.post("/api/v1/user/order/save")
            .header("Authorization", &token)
            .json(json!({ "plan_id": plan.id, "period": "month_price" }))
            .await
    };
    laravel::db::query!(
        "CREATE TRIGGER reject_order BEFORE INSERT ON order_extras BEGIN SELECT RAISE(ABORT, 'insert failed'); END"
    )
    .statement()
    .await?;
    save().await.assert_status(500);
    assert_eq!(billing::balance(user.id).await?, 40_000);
    assert_eq!(Order::query().count().await?, 0);

    laravel::db::query!("DROP TRIGGER reject_order").statement().await?;
    save().await.assert_ok();
    save().await.assert_status(422);
    let order = Order::query().first_or_fail().await?;
    let extra = OrderExtra::query().first_or_fail().await?;
    assert_eq!((order.amount, extra.balance_amount), (60_000, 40_000));
    assert_eq!(billing::balance(user.id).await?, 0);

    commerce::cancel_order_by_id(user.id, order.id, false).await?;
    assert!(commerce::cancel_order_by_id(user.id, order.id, false).await.is_err());
    assert_eq!(status(order.id).await?, "cancelled");
    assert_eq!(billing::balance(user.id).await?, 40_000);
    Ok(())
}

#[laravel::test]
async fn a_paid_order_is_not_cancelled(_app: Application) -> laravel::Result<()> {
    let plan = Offer::default().make().await?;
    let user = customer(None).await?;
    deposit(&user, 100_000).await?;
    let (order, _) = place(&user, &plan, "month_price").await?;
    commerce::open_order(order.id, Some("wallet"), false).await?;
    refused(commerce::cancel_order_by_id(user.id, order.id, false).await, "لغو");
    assert_eq!(status(order.id).await?, "paid");
    assert_eq!(billing::balance(user.id).await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_top_up_is_credited_once_with_its_bonus(app: Application) -> laravel::Result<()> {
    // From 50,000 on 5,000 are added, from 200,000 on 30,000: both are typed in hundreds.
    settings::set("deposit_bounus", r#"["500:50","2000:300"]"#).await?;
    let user = customer(None).await?;
    let token = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
    let save = async |amount: Value| {
        app.post("/api/v1/user/order/save")
            .header("Authorization", &token)
            .json(json!({ "plan_id": 0, "period": "deposit", "deposit_amount": amount }))
            .await
    };
    for amount in [json!("0.5"), json!(0), json!(-5), json!(10_000_000)] {
        save(amount).await.assert_status(422);
    }
    assert_eq!(Order::query().count().await?, 0);
    for (amount, credited) in [(49_000, 49_000), (50_000, 55_000), (250_000, 280_000)] {
        let before = billing::balance(user.id).await?;
        let saved = save(json!(amount.to_string())).await;
        saved.assert_ok();
        let trade_no = saved.json()["data"].as_str().unwrap().to_owned();
        let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade_no))
            .await?
            .unwrap();
        assert_eq!(extra.order_type, 9);
        for _ in 0..2 {
            let _ = commerce::open_order(extra.order_id, Some("bank"), false).await;
        }
        assert_eq!(billing::balance(user.id).await? - before, credited, "{amount}");
    }
    Ok(())
}

// ── Codes ──────────────────────────────────────────────────────────────────

async fn coupon(code: &str, kind: i32, value: i64) -> laravel::Result<Coupon> {
    create!(Coupon {
        code,
        name: code,
        coupon_type: kind,
        value,
        show: true,
        limit_use_with_user: Some(1_i32),
        limit_plan_ids: "[]",
        limit_period: "[]",
        is_gift: false,
        used_count: 0_i32,
        started_at: now() - 60,
        ended_at: now() + DAY,
    })
    .await
}

#[laravel::test]
async fn a_code_and_the_customers_discount_are_both_taken_from_the_full_price(
    _app: Application,
) -> laravel::Result<()> {
    let plan = Offer::default().make().await?;
    for (code, kind, value, due) in [
        ("TEN", 2, 10, 70_000),
        ("BIG", 1, 90_000, 0),
        ("SMALL", 1, 5_000, 75_000),
    ] {
        coupon(code, kind, value).await?;
        let user = customer(None).await?;
        let mut profile = auth_api::ensure_profile(user.id).await?;
        update!(profile { discount: 20_i32 }).await?;
        let (order, extra) = place_with(&user, &plan, "month_price", Some(code), true).await?;
        assert_eq!((order.amount, extra.discount_amount), (due, 100_000 - due), "{code}");
        // The code is held by the order, and free again once that is cancelled.
        commerce::cancel_order_by_id(user.id, order.id, false).await?;
        let (order, _) = place_with(&user, &plan, "month_price", Some(code), true).await?;
        commerce::open_order(order.id, Some("bank"), false).await?;
        refused(place_with(&user, &plan, "month_price", Some(code), true).await, "سقف");
    }
    let uses = CouponUsage::query().count().await?;
    assert_eq!(uses, 3);
    Ok(())
}

#[laravel::test]
async fn a_hidden_code_is_switched_off(_app: Application) -> laravel::Result<()> {
    let plan = Offer::default().make().await?;
    let mut code = coupon("OFF", 2, 50).await?;
    update!(code { show: false }).await?;
    let user = customer(None).await?;
    refused(
        place_with(&user, &plan, "month_price", Some("OFF"), true).await,
        "غیرفعال",
    );
    Ok(())
}

#[laravel::test]
async fn a_gift_can_be_used_while_an_order_waits(_app: Application) -> laravel::Result<()> {
    let plan = Offer {
        group: Some(5),
        devices: Some(2),
        ..Offer::default()
    }
    .make()
    .await?;
    let buyer = customer(None).await?;
    let (order, _) = commerce::create_api_order(buyer.id, plan.id, "month_price", None, None, true, "api").await?;
    commerce::open_order(order.id, Some("bank"), false).await?;
    let code = OrderExtra::first_where(OrderExtra::order_id.eq(order.id))
        .await?
        .and_then(|extra| extra.gift_code)
        .expect("a code");

    let friend = customer(None).await?;
    let (waiting, _) = place(&friend, &plan, "month_price").await?;
    giftcards::redeem(friend.id, &code).await?;
    assert_eq!(status(waiting.id).await?, "pending");
    let sub = sub_of(&friend).await?;
    assert_eq!((sub.plan_id, sub.quota_bytes), (plan.id, 100 * BYTES_PER_GB));
    let profile = auth_api::ensure_profile(friend.id).await?;
    assert_eq!((profile.group_id, profile.device_limit), (Some(5), 2));
    assert!(giftcards::redeem(buyer.id, &code).await.is_err());
    Ok(())
}

// ── Products ───────────────────────────────────────────────────────────────

#[laravel::test]
async fn one_customer_buys_a_product_only_so_many_times(_app: Application) -> laravel::Result<()> {
    let product = create!(Product {
        name: "Apple ID",
        category: "apple",
        description: "",
        price: 50_000_i64,
        delivery_mode: "stock",
        fields_json: "[]",
        per_user_limit: Some(1_i64),
        low_stock: 3_i32,
        show: true,
        sort: 0_i32,
    })
    .await?;
    for _ in 0..3 {
        create!(ProductItem {
            product_id: product.id,
            sealed_data: "x",
            status: 0_i32,
        })
        .await?;
    }
    let free = || ProductItem::query().filter(ProductItem::status.eq(0_i32)).count();
    let buy = async |user: &User| {
        let options = OrderOptions {
            source: "api",
            use_wallet: true,
        };
        products::order(user.id, product.id, options).await
    };
    let user = customer(None).await?;
    deposit(&user, 200_000).await?;
    // Giving an order up counts for nothing and frees its unit.
    let (order, _) = buy(&user).await?;
    assert_eq!((order.amount, free().await?), (0, 2));
    commerce::cancel_order_by_id(user.id, order.id, false).await?;
    assert_eq!((billing::balance(user.id).await?, free().await?), (200_000, 3));
    let (order, _) = buy(&user).await?;
    commerce::open_order(order.id, Some("wallet"), false).await?;
    refused(buy(&user).await, "سقف خرید");
    assert_eq!((billing::balance(user.id).await?, free().await?), (150_000, 2));
    assert!(buy(&customer(None).await?).await.is_ok());
    Ok(())
}

// ── By hand ────────────────────────────────────────────────────────────────

#[laravel::test]
async fn an_admins_edit_changes_only_what_the_form_names(app: Application) -> laravel::Result<()> {
    let admin = customer(None).await?;
    create!(app::models::Administrator { user_id: admin.id }).await?;
    let token = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;
    let old = Offer::default().make().await?;
    let next = Offer {
        group: Some(9),
        ..Offer::default()
    }
    .make()
    .await?;
    let end = now() + 12 * DAY;
    let user = customer(Some((&old, end, 30))).await?;
    let edit = async |body: Value| {
        let mut form = json!({ "id": user.id, "email": user.email });
        for (key, value) in body.as_object().unwrap() {
            form[key] = value.clone();
        }
        app.post("/api/v1/admin/user/update")
            .header("Authorization", &token)
            .json(form)
            .await
            .assert_ok();
        sub_of(&user).await
    };
    let sub = edit(json!({ "plan_id": next.id })).await?;
    assert_eq!((sub.plan_id, sub.expires), (next.id, end));
    assert_eq!(
        (sub.quota_bytes, sub.used_bytes),
        (100 * BYTES_PER_GB, 30 * BYTES_PER_GB)
    );
    assert_eq!(auth_api::ensure_profile(user.id).await?.group_id, Some(9));
    let sub = edit(json!({ "transfer_enable": 200 * BYTES_PER_GB })).await?;
    assert_eq!((sub.quota_bytes, sub.expires), (200 * BYTES_PER_GB, end));
    let sub = edit(json!({ "expired_at": end + DAY })).await?;
    assert_eq!((sub.quota_bytes, sub.expires), (200 * BYTES_PER_GB, end + DAY));
    let sub = edit(json!({ "expired_at": null })).await?;
    assert_eq!(sub.expires, 0);
    assert_eq!(
        UserProfile::query()
            .filter(UserProfile::user_id.eq(user.id))
            .count()
            .await?,
        1
    );
    Ok(())
}
