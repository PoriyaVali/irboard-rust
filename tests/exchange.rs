//! The dollar rate every price in dollars is multiplied by, and the alarm that says when it stops
//! moving. No network is reached: the relay, the two pages and Telegram are fakes.

use app::{
    models::{Administrator, Plan, PlanExtra, User},
    services::{auth_api, exchange, settings},
};
use axum::http::HeaderMap;
use laravel::{
    http::client::{self, HttpFake},
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

const RELAY: &str = "https://relay.test/get-dollar-price.php";
const BOT: &str = "123456:EXCHANGE";
const ADMIN_CHAT: i64 = 82_000;

/// What each source answers now; a test changes it on the way.
#[derive(Clone, Default)]
struct Market(Arc<Mutex<Sources>>);

#[derive(Default)]
struct Sources {
    /// The relay's price and the age of its reading in seconds; `None`: the relay is down.
    relay: Option<(i64, i64)>,
    alanchand: Option<i64>,
    tgju: Option<i64>,
}

impl Market {
    fn set(&self, relay: Option<(i64, i64)>, alanchand: Option<i64>, tgju: Option<i64>) {
        *self.0.lock().unwrap() = Sources { relay, alanchand, tgju };
    }

    fn fake(&self) -> HttpFake {
        let (relay, alanchand, tgju) = (self.clone(), self.clone(), self.clone());
        client::fake()
            .with("relay.test/*", move |_: &client::Request| {
                match relay.0.lock().unwrap().relay {
                    Some((price, age)) => client::response().json(json!({
                        "success": true,
                        "price": price,
                        "timestamp": laravel::now().timestamp().as_second() - age,
                    })),
                    None => client::response().status(502),
                }
            })
            .with("alanchand.com/*", move |_: &client::Request| {
                let price = alanchand.0.lock().unwrap().alanchand;
                let price = price.map(|price| {
                    format!(
                        "<b data-live=\"c.eur\" data-f=\"s\">۱۱۱,۱۱۱</b><b data-live=\"c.usd\" data-f=\"s\">{price}</b>"
                    )
                });
                client::response().body(format!("{}{}", "<p>filler</p>".repeat(100), price.unwrap_or_default()))
            })
            .with("www.tgju.org/*", move |_: &client::Request| {
                let price = tgju.0.lock().unwrap().tgju;
                let price =
                    price.map(|toman| format!("<td data-col=\"info.last_trade.PDrCotVal\">{}</td>", toman * 10));
                client::response().body(format!("{}{}", "<p>filler</p>".repeat(100), price.unwrap_or_default()))
            })
            .with(
                "api.telegram.org/*",
                json!({ "ok": true, "result": { "message_id": 7 } }),
            )
            .prevent_stray_requests()
    }
}

/// An admin with the bot; answers the token of a session of theirs.
async fn admin() -> laravel::Result<String> {
    let user = User::factory().create().await?;
    create!(Administrator { user_id: user.id }).await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile {
        telegram_id: Some(ADMIN_CHAT)
    })
    .await?;
    settings::set("telegram_bot_token", BOT).await?;
    settings::set("telegram_bot_enable", "1").await?;
    Ok(auth_api::issue_session(&user, &HeaderMap::new()).await?.0)
}

/// The texts sent to the admin so far.
fn alerts(http: &HttpFake) -> Vec<String> {
    http.sent()
        .iter()
        .filter(|sent| sent.url().contains("/sendMessage"))
        .map(|sent| sent.data()["text"].as_str().unwrap_or_default().to_owned())
        .collect()
}

async fn number(key: &str) -> laravel::Result<i64> {
    settings::get_i64(key, 0).await
}

async fn source() -> laravel::Result<String> {
    let last: Value = serde_json::from_str(&settings::get_or("exchange_last_good", "{}").await?).unwrap();
    Ok(last["source"].as_str().unwrap_or_default().to_owned())
}

async fn extra(plan_id: u64) -> laravel::Result<PlanExtra> {
    PlanExtra::query()
        .filter(PlanExtra::plan_id.eq(plan_id))
        .first_or_fail()
        .await
}

async fn plan(prices: Value) -> laravel::Result<Plan> {
    let plan = create!(Plan {
        name: "دلاری",
        quota_gib: 100_i64,
        months: 1_i32,
        price: 5_000_i64,
        enabled: true,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id: Some(1_i64),
        content: "",
        sort: 1_i32,
        renew: true,
        show: true,
        carry_over_days: false,
        month_price: Some(5_000_i64),
        quarter_price: Some(12_000_i64),
        usd_prices_json: &prices.to_string(),
        last_exchange_rate: 0_i64,
    })
    .await?;
    Ok(plan)
}

#[laravel::test]
async fn the_market_is_read_at_its_freshest_source(app: Application) -> laravel::Result<()> {
    let market = Market::default();
    let _http = market.fake();
    settings::set(exchange::RELAY_URL, RELAY).await?;

    // Before any reading there is only a number that keeps the panel standing.
    assert_eq!(exchange::current().await?, 210_000);

    market.set(Some((269_000, 300)), Some(268_500), Some(268_000));
    assert_eq!(exchange::refresh(false).await?, 269_000);
    assert_eq!(source().await?, "relay");

    // The relay froze a day ago: it loses to a page read right now ...
    app.travel(20.minutes());
    market.set(Some((269_275, 86_400)), Some(270_000), Some(271_000));
    assert_eq!(exchange::refresh(false).await?, 270_000);
    assert_eq!(source().await?, "alanchand");
    let day_ago = laravel::now().timestamp().as_second() - 86_400;
    assert!((number("exchange_relay_read_at").await? - day_ago).abs() <= 2);

    // ... to the second page when the first one changed its markup ...
    app.travel(20.minutes());
    market.set(Some((269_275, 86_400)), None, Some(271_000));
    assert_eq!(exchange::refresh(false).await?, 271_000);
    assert_eq!(source().await?, "tgju");
    let fresh_at = number("exchange_fresh_at").await?;

    // ... and is still better than nothing, but no fresh reading.
    app.travel(20.minutes());
    market.set(Some((269_275, 90_000)), None, None);
    assert_eq!(exchange::refresh(false).await?, 269_275);
    assert_eq!(number("exchange_fresh_at").await?, fresh_at);

    // Nobody answers: the last rate stays.
    app.travel(20.minutes());
    market.set(None, None, None);
    assert_eq!(exchange::refresh(false).await?, 269_275);
    Ok(())
}

#[laravel::test]
async fn a_young_reading_is_kept_and_a_jump_is_refused(app: Application) -> laravel::Result<()> {
    let market = Market::default();
    let http = market.fake();
    market.set(None, None, Some(269_000));
    assert_eq!(exchange::refresh(false).await?, 269_000);
    let asked = http.sent().len();

    // Within a quarter of an hour nobody is asked again.
    app.travel(10.minutes());
    market.set(None, None, Some(280_000));
    assert_eq!(exchange::refresh(false).await?, 269_000);
    assert_eq!(http.sent().len(), asked);

    // 146,700 is some other currency.
    app.travel(10.minutes());
    market.set(None, None, Some(146_700));
    assert_eq!(exchange::refresh(false).await?, 269_000);
    // An admin who presses the button sees what it says.
    assert_eq!(exchange::refresh(true).await?, 146_700);
    // After an hour there is nothing left to compare with.
    app.travel(2.hours());
    market.set(None, None, Some(290_000));
    assert_eq!(exchange::refresh(false).await?, 290_000);
    Ok(())
}

#[laravel::test]
async fn a_relay_that_serves_its_own_default_has_no_reading(_app: Application) -> laravel::Result<()> {
    let _http = client::fake()
        .with(
            "relay.test/*",
            json!({ "price": 107_000, "fallback": true, "timestamp": laravel::now().timestamp().as_second() }),
        )
        .with("alanchand.com/*", 503)
        .with("www.tgju.org/*", client::failed_connection())
        .prevent_stray_requests();
    settings::set(exchange::RELAY_URL, RELAY).await?;
    assert_eq!(exchange::refresh(true).await?, 210_000);
    assert_eq!(number("exchange_relay_read_at").await?, 0);
    Ok(())
}

#[laravel::test]
async fn plans_priced_in_dollars_follow_the_market(app: Application) -> laravel::Result<()> {
    let market = Market::default();
    let _http = market.fake();
    let first = plan(json!({ "month_price": 1.5, "year_price": "15" })).await?;
    let other = plan(json!({})).await?;
    market.set(None, Some(298_500), None);

    app.command("exchange:sync").await.assert_successful();
    let row = extra(first.id).await?;
    assert_eq!(row.month_price, Some(447_000), "447,750 down to a full thousand");
    assert_eq!(row.year_price, Some(4_477_000));
    assert_eq!(row.quarter_price, Some(12_000), "no dollar price: left alone");
    assert_eq!(row.last_exchange_rate, 298_500);
    assert_eq!(Plan::find_or_fail(first.id).await?.price, 447_000);
    let row = extra(other.id).await?;
    assert_eq!(row.month_price, Some(5_000));

    // The admin's own number is used at once, and the market is left alone.
    market.set(None, Some(310_000), None);
    app.command("exchange:sync --rate=300000").await.assert_successful();
    let row = extra(first.id).await?;
    assert_eq!(row.month_price, Some(450_000));
    app.travel(1.hour());
    app.command("exchange:sync").await.assert_successful();
    assert_eq!(exchange::current().await?, 300_000);
    app.command("exchange:sync --rate=0").await.assert_successful();
    assert_eq!(exchange::current().await?, 310_000);

    // The other way round, for plans that have dollar prices.
    app.command("plan:sync-prices --reverse").await.assert_successful();
    let row = extra(first.id).await?;
    let usd: Value = serde_json::from_str(&row.usd_prices_json).unwrap();
    assert_eq!(usd["month_price"], json!(1.5));
    assert_eq!(usd["quarter_price"], json!(0.04));
    let row = extra(other.id).await?;
    assert_eq!(row.usd_prices_json, "{}");
    Ok(())
}

#[laravel::test]
async fn a_plan_saved_with_dollar_prices_gets_its_toman_prices_at_once(app: Application) -> laravel::Result<()> {
    let market = Market::default();
    let _http = market.fake();
    market.set(None, Some(298_500), None);
    let auth = admin().await?;
    let path = "/api/v1/admin/plan/save";

    let plan = json!({ "name": "دلاری", "group_id": 1, "transfer_enable": 50, "month_price": 1000,
        "month_price_usd": 2, "quarter_price": 9000 });
    // Switched off: the typed price stands until the rate moves.
    let saved = app.post(path).header("Authorization", &auth).json(plan.clone()).await;
    let id = saved.assert_ok().json()["data"].as_u64().unwrap();
    let row = extra(id).await?;
    assert_eq!(row.month_price, Some(1_000));

    settings::set("usd_pricing_enabled", "1").await?;
    let mut again = plan;
    again["id"] = json!(id);
    app.post(path)
        .header("Authorization", &auth)
        .json(again.clone())
        .await
        .assert_ok();
    let row = extra(id).await?;
    assert_eq!(row.month_price, Some(597_000));
    assert_eq!(row.quarter_price, Some(9_000));

    // A dollar price that was cleared does not come back.
    again["month_price_usd"] = Value::Null;
    app.post(path)
        .header("Authorization", &auth)
        .json(again)
        .await
        .assert_ok();
    app.command("plan:sync-prices --force").await.assert_successful();
    let row = extra(id).await?;
    assert_eq!(row.month_price, Some(1_000));
    Ok(())
}

#[laravel::test]
async fn a_silent_relay_is_reported_once_while_the_panel_covers(app: Application) -> laravel::Result<()> {
    admin().await?;
    let market = Market::default();
    let http = market.fake();
    settings::set(exchange::RELAY_URL, RELAY).await?;

    market.set(Some((269_000, 300)), None, Some(268_000));
    app.command("exchange:watch").await.assert_successful();
    assert!(alerts(&http).is_empty(), "nothing to say while the rate is fresh");

    app.travel(4.hours());
    market.set(Some((269_275, 3 * 3600)), None, Some(269_000));
    app.command("exchange:watch").await.assert_successful();
    app.command("exchange:watch").await.assert_successful();
    let sent = alerts(&http);
    assert_eq!(sent.len(), 1, "one message, not one per run: {sent:?}");
    assert!(sent[0].contains("رله") && sent[0].contains("tgju") && sent[0].contains("269,000"));

    // It goes on: again after six hours.
    app.travel(6.hours());
    market.set(Some((269_275, 9 * 3600)), None, Some(269_000));
    app.command("exchange:watch").await.assert_successful();
    assert_eq!(alerts(&http).len(), 2);
    Ok(())
}

#[laravel::test]
async fn a_frozen_rate_is_reported_and_then_cleared_once(app: Application) -> laravel::Result<()> {
    admin().await?;
    let market = Market::default();
    let http = market.fake();
    settings::set(exchange::RELAY_URL, RELAY).await?;
    market.set(Some((269_275, 60)), None, None);
    app.command("exchange:watch").await.assert_successful();

    app.travel(3.hours());
    market.set(None, None, None);
    app.command("exchange:watch").await.assert_successful();
    let sent = alerts(&http);
    assert_eq!(sent.len(), 2, "frozen, and the relay among the reasons: {sent:?}");
    assert!(sent[0].contains("🔴") && sent[0].contains("3 ساعت") && sent[0].contains("269,275"));
    assert!(!sent[1].contains("می‌خواند"), "the panel is not covering");

    market.set(Some((268_990, 120)), None, None);
    app.command("exchange:watch").await.assert_successful();
    app.command("exchange:watch").await.assert_successful();
    let sent = alerts(&http);
    assert_eq!(sent.len(), 4, "one all-clear each: {sent:?}");
    assert!(sent[2].contains("268,990") && sent[3].contains("✅"));

    app.command("exchange:watch --test").await.assert_successful();
    assert_eq!(alerts(&http).len(), 5);
    Ok(())
}

#[laravel::test]
async fn a_panel_that_never_reached_a_source_is_told_so_but_not_one_with_its_own_rate(
    app: Application,
) -> laravel::Result<()> {
    admin().await?;
    let market = Market::default();
    let http = market.fake();
    app.command("exchange:watch").await.assert_successful();
    app.travel(3.hours());
    app.command("exchange:watch").await.assert_successful();
    let sent = alerts(&http);
    assert_eq!(sent.len(), 1, "no relay is configured, so none is missed: {sent:?}");
    assert!(sent[0].contains("210,000"));

    settings::set(exchange::MANUAL, "۳۰۰٬۰۰۰").await?;
    app.travel(12.hours());
    app.command("exchange:watch").await.assert_successful();
    assert_eq!(alerts(&http).len(), 1);
    assert_eq!(exchange::current().await?, 300_000);
    Ok(())
}

#[laravel::test]
async fn the_rate_is_answered_without_asking_the_market(app: Application) -> laravel::Result<()> {
    let market = Market::default();
    let http = market.fake();
    market.set(None, Some(298_500), None);
    app.get("/api/v1/guest/exchange-rate")
        .await
        .assert_status(500)
        .assert_see("خطا در دریافت نرخ دلار");

    exchange::refresh(false).await?;
    let asked = http.sent().len();
    app.travel(5.minutes());
    let answer = app.get("/api/v1/guest/exchange-rate").await.assert_ok().json();
    assert_eq!(answer["data"]["rate"], 298_500);
    assert_eq!(answer["data"]["formatted"], "298,500");
    assert_eq!(answer["data"]["minutes_ago"], 5);
    assert_eq!(answer["data"]["minutes_ago_text"], "5 دقیقه پیش");
    assert!(answer["data"]["updated_at"].as_str().unwrap().ends_with("+08:00"));
    app.travel(3.hours());
    let answer = app.get("/api/v1/guest/exchange-rate").await.assert_ok().json();
    assert_eq!(answer["data"]["minutes_ago_text"], "3 ساعت پیش");
    assert_eq!(http.sent().len(), asked);

    let auth = admin().await?;
    let current = app
        .get("/api/v1/admin/exchange-rate/current")
        .header("Authorization", &auth)
        .await
        .assert_ok()
        .json();
    assert_eq!(current["data"]["has_cache"], true);
    assert_eq!(current["data"]["formatted"], "298,500");
    market.set(None, Some(299_000), None);
    let refreshed = app
        .post("/api/v1/admin/exchange-rate/refresh")
        .header("Authorization", &auth)
        .json(json!({}))
        .await
        .assert_ok()
        .json();
    assert_eq!(refreshed["data"]["rate"], 299_000);
    assert_eq!(refreshed["data"]["success"], true);
    assert_eq!(refreshed["data"]["minutes_ago_text"], "همین الان");
    Ok(())
}
