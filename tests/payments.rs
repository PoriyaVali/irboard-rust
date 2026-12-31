//! A customer's money on its way to an order: the bank, the proxy in front of it, card transfers,
//! and payments nobody came back for.

use app::{
    models::{
        Administrator, CardPayment, Coupon, CouponUsage, Order, OrderExtra, Payment, PaymentTrack, Plan, Posting,
        ReservedPlan, Subscription, Ticket, User, UserProfile,
    },
    services::{
        auth_api, billing, commerce,
        payments::{
            cards::{self, Claim},
            proxy, receipts,
            recovery::{self, Recovery},
        },
        settings,
    },
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    http::client::{self, HttpFake},
    model::{create, update},
    storage,
    testing::{TestResponse, prelude::*},
    time::ToSpan,
};
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard};

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAIAAAA2iEnWAAAAC0lEQVR4nGNggAMAAA8AAUw8VQEAAAAASUVORK5CYII=";
const BOT: &str = "123456:PAYMENTS";
const ADMIN_CHAT: i64 = 81_000;

/// One payment link of [`Zibal`]. `status` is what an inquiry about it says: 0 waits for the
/// customer, 2 was paid, 1 was paid and accepted by the shop.
struct Link {
    order: String,
    rial: i64,
    status: i64,
}

/// A Zibal that numbers its links from [`Zibal::FIRST`] and knows what became of each.
#[derive(Clone, Default)]
struct Zibal(Arc<Mutex<Vec<Link>>>);

impl Zibal {
    const FIRST: u64 = 5_000_001;

    fn links(&self) -> MutexGuard<'_, Vec<Link>> {
        self.0.lock().unwrap()
    }

    /// What the last link came to, as its customer's bank would.
    fn last(&self, status: i64) -> u64 {
        let mut links = self.links();
        links.last_mut().unwrap().status = status;
        Self::FIRST + links.len() as u64 - 1
    }

    fn answer(&self, action: &str, asked: &Value) -> Value {
        let mut links = self.links();
        if action == "request" {
            links.push(Link {
                order: asked["orderId"].as_str().unwrap().to_owned(),
                rial: asked["amount"].as_i64().unwrap(),
                status: 0,
            });
            return json!({ "result": 100, "trackId": Self::FIRST + links.len() as u64 - 1 });
        }
        let at = asked["trackId"].as_u64().unwrap() - Self::FIRST;
        let link = &mut links[at as usize];
        if action == "inquiry" {
            return json!({ "result": 100, "status": link.status });
        }
        let result = match link.status {
            2 => 100,
            1 => 201,
            _ => return json!({ "result": 202, "message": "not paid" }),
        };
        link.status = 1;
        json!({ "result": result, "amount": link.rial, "orderId": link.order, "cardNumber": "603799******4455" })
    }

    fn fake(&self) -> HttpFake {
        let zibal = self.clone();
        client::fake()
            .with("gateway.zibal.ir/v1/*", move |sent: &client::Request| {
                zibal.answer(sent.url().rsplit('/').next().unwrap(), &sent.data())
            })
            .with(
                "api.telegram.org/*",
                json!({ "ok": true, "result": { "message_id": 900 } }),
            )
            .prevent_stray_requests()
    }
}

struct Shop {
    admin: User,
    admin_jwt: String,
    plan: Plan,
    zibal: Payment,
    card: Payment,
}

impl Shop {
    /// A plan of 150,000, both methods, and an admin with the bot.
    async fn open() -> laravel::Result<Self> {
        settings::set("app_url", "https://panel.example.org").await?;
        settings::set("telegram_bot_enable", "1").await?;
        settings::set("telegram_bot_token", BOT).await?;
        let admin = User::factory().create().await?;
        create!(Administrator { user_id: admin.id }).await?;
        chat_with(&admin, ADMIN_CHAT).await?;
        let method = async |name: &'static str, config: Value| {
            create!(Payment {
                uuid: &format!("uuid-{name}"),
                payment: name,
                name,
                config_json: &config.to_string(),
                enable: true,
                sort: 1_i32,
            })
            .await
        };
        Ok(Self {
            admin_jwt: auth_api::issue_session(&admin, &HeaderMap::new()).await?.0,
            admin,
            plan: create!(Plan {
                name: "Silver",
                quota_gib: 30_i64,
                months: 1_i32,
                price: 150_000_i64,
                enabled: true,
            })
            .await?,
            zibal: method("ZibalPayment", json!({ "zibal_merchant": "shop" })).await?,
            card: method(
                "Card2Card",
                json!({ "card_number": "6037991122334455", "card_holder": "Irboard" }),
            )
            .await?,
        })
    }

    /// An unpaid order of this plan; `wallet` is what its customer has there, and puts into it.
    async fn order(&self, wallet: i64) -> laravel::Result<Customer> {
        let user = User::factory().create().await?;
        if wallet > 0 {
            deposit(user.id, wallet).await?;
        }
        let jwt = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
        let trade_no = self.another(user.id).await?;
        Ok(Customer { user, jwt, trade_no })
    }

    async fn another(&self, user_id: u64) -> laravel::Result<String> {
        let options = commerce::OrderOptions {
            source: "web",
            use_wallet: true,
        };
        let (_, extra) =
            commerce::create_order_with_options(user_id, self.plan.id, "month_price", None, None, false, options)
                .await?;
        Ok(extra.trade_no)
    }
}

struct Customer {
    user: User,
    jwt: String,
    trade_no: String,
}

impl Customer {
    async fn checkout(&self, app: &Application, method: &Payment) -> TestResponse {
        app.post("/api/v1/user/order/checkout")
            .header("Authorization", &self.jwt)
            .json(json!({ "trade_no": self.trade_no, "method": method.id }))
            .await
    }

    async fn post(&self, app: &Application, path: &str, mut body: Value) -> TestResponse {
        body["trade_no"] = json!(self.trade_no);
        app.post(format!("/api/v1/user/{path}"))
            .header("Authorization", &self.jwt)
            .json(body)
            .await
    }

    /// Come back from the bank with this link.
    async fn back(&self, app: &Application, track_id: u64) -> TestResponse {
        app.get(format!(
            "/api/v1/guest/payment/notify/ZibalPayment/{0}?success=1&status=2&trackId={track_id}&orderId={0}",
            self.trade_no
        ))
        .await
    }

    async fn order(&self) -> laravel::Result<(Order, OrderExtra)> {
        order_of(&self.trade_no).await
    }

    async fn status(&self) -> laravel::Result<String> {
        Ok(self.order().await?.0.status)
    }

    async fn balance(&self) -> laravel::Result<i64> {
        billing::balance(self.user.id).await
    }

    async fn subscribed(&self) -> laravel::Result<Option<Subscription>> {
        Subscription::first_where(Subscription::user_id.eq(self.user.id)).await
    }

    async fn transfer(&self) -> laravel::Result<CardPayment> {
        Ok(CardPayment::first_where(CardPayment::trade_no.eq(&self.trade_no))
            .await?
            .unwrap())
    }

    /// Check out by card and report the transfer.
    async fn transferred(&self, app: &Application, shop: &Shop, tracking_number: &str) -> laravel::Result<u64> {
        self.checkout(app, &shop.card).await.assert_ok();
        let claim = Claim {
            tracking_number: Some(tracking_number),
            ..Claim::default()
        };
        Ok(cards::claim(self.user.id, &self.trade_no, claim).await?.id)
    }
}

async fn order_of(trade_no: &str) -> laravel::Result<(Order, OrderExtra)> {
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .unwrap();
    Ok((Order::find_or_fail(extra.order_id).await?, extra))
}

async fn deposit(user_id: u64, amount: i64) -> laravel::Result<()> {
    create!(Posting {
        user_id,
        amount,
        reference: &format!("seed:{user_id}:{amount}"),
    })
    .await?;
    Ok(())
}

async fn chat_with(user: &User, chat: i64) -> laravel::Result<()> {
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile {
        telegram_id: Some(chat)
    })
    .await?;
    Ok(())
}

fn asked(http: &HttpFake, what: &str) -> usize {
    http.sent().iter().filter(|sent| sent.url().contains(what)).count()
}

/// Whether the bot sent (or will soon have sent) this text to this chat: some of it goes out after
/// the customer's page did.
async fn told(http: &HttpFake, chat: i64, text: &str) -> bool {
    for _ in 0..100 {
        let sent = http.sent().iter().any(|sent| {
            let data = sent.data();
            data["chat_id"] == chat
                && ["text", "caption"]
                    .iter()
                    .any(|key| data[*key].as_str().is_some_and(|sent| sent.contains(text)))
        });
        if sent {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

// ── The bank ───────────────────────────────────────────────────────────────

#[laravel::test]
async fn a_receipt_opens_the_order_it_was_paid_for_and_no_other(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let http = zibal.fake();
    let payer = shop.order(0).await?;
    let other = shop.order(0).await?;

    let link = payer.checkout(&app, &shop.zibal).await;
    link.assert_ok();
    assert_eq!(link.json()["type"], 1);
    let receipt = zibal.last(2);
    assert_eq!(link.json()["data"], format!("https://gateway.zibal.ir/start/{receipt}"));
    other.checkout(&app, &shop.zibal).await.assert_ok();
    let unpaid = zibal.last(0);

    // Somebody else's receipt: Zibal is not even asked about it, so it stays good for its owner.
    other
        .back(&app, receipt)
        .await
        .assert_ok()
        .assert_see("پرداخت تأیید نشد");
    assert_eq!(asked(&http, "/verify"), 0);
    // Their own link, which nobody paid through, and one Zibal never gave.
    for track_id in [unpaid, 4_242] {
        other.back(&app, track_id).await.assert_see("پرداخت تأیید نشد");
    }
    assert_eq!(other.status().await?, "pending");

    let page = payer.back(&app, receipt).await;
    page.assert_ok()
        .assert_header("Cache-Control", "no-store")
        .assert_see("اشتراک شما فعال شد!")
        .assert_see("150,000 تومان");
    assert_eq!(payer.status().await?, "paid");
    let expires = payer.subscribed().await?.unwrap().expires;
    assert!(
        told(&http, ADMIN_CHAT, "4455......603799").await,
        "the admins hear of it"
    );

    // Loading the page again changes nothing, and neither owner nor stranger can use it again.
    let before = asked(&http, "/verify");
    payer.back(&app, receipt).await.assert_see("اشتراک شما فعال شد!");
    other.back(&app, receipt).await.assert_see("پرداخت تأیید نشد");
    assert_eq!(asked(&http, "/verify"), before);
    assert_eq!(payer.subscribed().await?.unwrap().expires, expires);
    assert!(other.subscribed().await?.is_none());
    let track = PaymentTrack::first_where(PaymentTrack::track_id.eq(receipt.to_string()))
        .await?
        .unwrap();
    assert_eq!((track.is_used, track.status.as_str()), (true, "verified"));
    Ok(())
}

#[laravel::test]
async fn zibal_has_to_confirm_the_order_and_its_amount(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    // What Zibal may say about a link of 1,500,000 rial, and whether that pays the order.
    for (answer, pays) in [
        (json!({ "result": 100, "amount": 1_500_000 }), true),
        (json!({ "result": 100, "amount": "1500000", "orderId": "" }), true),
        (json!({ "result": 100, "amount": 10_000 }), false),
        (
            json!({ "result": 100, "amount": 1_500_000, "orderId": "another" }),
            false,
        ),
        // Confirmed before, in a try whose answer was lost: our own record says what it was for.
        (json!({ "result": 201 }), true),
        (json!({ "result": 201, "amount": 10_000 }), false),
        (json!({ "result": 202, "amount": 1_500_000 }), false),
        (json!({ "result": 102 }), false),
        (json!([]), false),
        (json!("<html>502</html>"), false),
    ] {
        let _http = client::fake()
            .with(
                "gateway.zibal.ir/v1/request",
                json!({ "result": 100, "trackId": laravel::now().timestamp().as_nanosecond() as i64 }),
            )
            .with("gateway.zibal.ir/v1/verify", answer.clone())
            .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));
        let customer = shop.order(0).await?;
        customer.checkout(&app, &shop.zibal).await.assert_ok();
        let track = PaymentTrack::first_where(PaymentTrack::trade_no.eq(&customer.trade_no))
            .await?
            .unwrap();
        customer.back(&app, track.track_id.parse().unwrap()).await.assert_ok();
        let status = customer.status().await?;
        assert_eq!(status, if pays { "paid" } else { "pending" }, "{answer}");
    }

    // Zibal out of reach: the customer is told to look again, not that nothing was paid.
    let _http = client::fake()
        .with(
            "gateway.zibal.ir/v1/request",
            json!({ "result": 100, "trackId": 7_000 }),
        )
        .with("gateway.zibal.ir/v1/verify", client::failed_connection());
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    customer
        .back(&app, 7_000)
        .await
        .assert_ok()
        .assert_see("پرداخت تأیید نشد");
    assert_eq!(customer.status().await?, "pending");
    Ok(())
}

#[laravel::test]
async fn the_bank_finds_its_way_back_under_every_address(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let http = zibal.fake();
    let uuid = &shop.zibal.uuid;
    for (post, address) in [
        (
            false,
            "/api/v1/guest/payment/notify/ZibalPayment/{trade}?{query}".to_owned(),
        ),
        (false, format!("/api/v1/guest/payment/notify/Zibal/{uuid}?{{query}}")),
        (
            false,
            format!("/api/v1/guest/payment/notify/Zibal/{uuid}/{{trade}}?{{query}}"),
        ),
        (false, format!("/payment/notify/zibal/{uuid}?{{query}}")),
        (true, "/api/v1/guest/payment/notify/ZibalPayment/{trade}".to_owned()),
        (true, format!("/payment/notify/zibal/{uuid}")),
    ] {
        let customer = shop.order(0).await?;
        customer.checkout(&app, &shop.zibal).await.assert_ok();
        let track_id = zibal.last(2).to_string();
        let query = format!("success=1&trackId={track_id}&orderId={}", customer.trade_no);
        let url = address
            .replace("{trade}", &customer.trade_no)
            .replace("{query}", &query);
        let page = if post {
            let fields = [
                ("success", "1"),
                ("trackId", &track_id),
                ("orderId", &customer.trade_no),
            ];
            app.post(url).form(fields).await
        } else {
            app.get(url).await
        };
        page.assert_ok().assert_see("پرداخت موفق");
        assert_eq!(customer.status().await?, "paid", "{address}");
    }

    // The address Zibal is given is the one the admin typed, or this panel's.
    let callbacks = |http: &HttpFake| -> Vec<String> {
        http.sent()
            .iter()
            .filter_map(|sent| sent.data()["callbackUrl"].as_str().map(ToOwned::to_owned))
            .collect()
    };
    assert!(
        callbacks(&http)[0].starts_with("https://panel.example.org/api/v1/guest/payment/notify/ZibalPayment/"),
        "{:?}",
        callbacks(&http)
    );
    let mut method = shop.zibal;
    update!(method {
        config_json: r#"{"zibal_merchant":"shop","zibal_callback":"https://site.example.com/api/v1/guest/payment/notify/ZibalPayment/"}"#
    })
    .await?;
    let customer = Shop { zibal: method, ..shop };
    let last = customer.order(0).await?;
    last.checkout(&app, &customer.zibal).await.assert_ok();
    assert_eq!(
        callbacks(&http).pop().unwrap(),
        format!(
            "https://site.example.com/api/v1/guest/payment/notify/ZibalPayment/{}",
            last.trade_no
        )
    );
    Ok(())
}

#[laravel::test]
async fn the_return_page_leads_back_to_where_the_customer_began(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    settings::set("telegram_bot_username", "@shop_bot").await?;
    let zibal = Zibal::default();
    let http = zibal.fake();
    let html = |page: &TestResponse| page.text().replace("&#x2f;", "/").replace("&amp;", "&");

    // Paid from the app, then from the bot, then from the site.
    for (source, link) in [
        ("app", "hiddify://payment-result?status=success&trade_no="),
        ("telegram", "https://t.me/shop_bot"),
        ("web", "https://panel.example.org/#/dashboard"),
    ] {
        let customer = shop.order(0).await?;
        chat_with(&customer.user, 82_000).await?;
        customer
            .post(
                &app,
                "order/checkout",
                json!({ "method": shop.zibal.id, "source": source }),
            )
            .await
            .assert_ok();
        let page = html(&customer.back(&app, zibal.last(2)).await);
        assert!(page.contains(link), "{source}: {page}");
        assert_eq!(told(&http, 82_000, &customer.trade_no).await, source == "telegram");
        customer_gone(customer).await?;
    }

    // Given up at the bank: the order waits on, and the site offers it again.
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(3);
    let page = app
        .get(format!(
            "/api/v1/guest/payment/notify/ZibalPayment/{}?success=0&trackId={track_id}",
            customer.trade_no
        ))
        .await;
    page.assert_ok().assert_see("پرداخت انجام نشد");
    assert!(html(&page).contains(&format!("https://panel.example.org/#/order/{}", customer.trade_no)));
    assert_eq!(customer.status().await?, "pending");

    // What the address says is never written into the page.
    let page = app
        .get("/api/v1/guest/payment/notify/ZibalPayment/x%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E?orderId=%3Cscript%3Ealert(2)%3C%2Fscript%3E&success=1&trackId=%3Cscript%3E")
        .await;
    page.assert_ok().assert_see("پرداخت انجام نشد");
    assert!(!page.text().contains("alert("), "{}", page.text());
    Ok(())
}

/// Free a chat for the next customer.
async fn customer_gone(customer: Customer) -> laravel::Result<()> {
    let mut profile = auth_api::ensure_profile(customer.user.id).await?;
    update!(profile {
        telegram_id: None::<i64>
    })
    .await?;
    Ok(())
}

#[laravel::test]
async fn a_methods_fee_is_asked_and_checked(app: Application) -> laravel::Result<()> {
    let mut shop = Shop::open().await?;
    let method = &mut shop.zibal;
    update!(method {
        handling_fee_fixed: Some(1_000_i64),
        handling_fee_percent: Some("2.5".to_owned()),
    })
    .await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    assert_eq!(zibal.links()[0].rial, (150_000 + 3_750 + 1_000) * 10);
    let detail = app
        .get(format!("/api/v1/user/order/detail?trade_no={}", customer.trade_no))
        .header("Authorization", &customer.jwt)
        .await
        .json();
    assert_eq!(detail["data"]["handling_amount"], 4_750);
    assert_eq!(detail["data"]["total_amount"], 150_000);

    // The order's amount without the fee is not enough.
    zibal.links()[0].rial = 1_500_000;
    let track_id = zibal.last(2);
    customer.back(&app, track_id).await.assert_see("پرداخت تأیید نشد");
    zibal.links()[0].rial = 1_547_500;
    customer.back(&app, track_id).await.assert_see("پرداخت موفق");
    assert_eq!(customer.status().await?, "paid");

    // A transfer by card has no fee here, and choosing it takes the other method's off.
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let card = customer.checkout(&app, &shop.card).await.json();
    assert_eq!(card["data"]["amount"], 150_000);
    assert_eq!(customer.order().await?.1.handling_amount, None);
    Ok(())
}

#[laravel::test]
async fn a_payment_after_cancelling_opens_the_order_or_goes_to_the_wallet(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    let pay_late = async |customer: &Customer| {
        customer.checkout(&app, &shop.zibal).await.assert_ok();
        let track_id = zibal.last(2);
        customer.post(&app, "order/cancel", json!({})).await.assert_ok();
        // Twice, as an impatient customer would.
        customer.back(&app, track_id).await.assert_see("پرداخت موفق");
        customer.back(&app, track_id).await.assert_see("پرداخت موفق");
        customer.status().await
    };

    // It had taken nothing, so nothing was given back: it is opened after all.
    let customer = shop.order(0).await?;
    assert_eq!(pay_late(&customer).await?, "paid");
    assert!(customer.subscribed().await?.is_some());
    assert_eq!(customer.balance().await?, 0);

    // It had taken 50,000 from the wallet, which cancelling gave back.
    let customer = shop.order(50_000).await?;
    assert_eq!(customer.balance().await?, 0);
    assert_eq!(pay_late(&customer).await?, "refunded");
    assert!(customer.subscribed().await?.is_none());
    assert_eq!(customer.balance().await?, 150_000);

    // A code everybody may use: opened, and the customer's use of it counted again.
    let now = laravel::now().timestamp().as_second();
    let coupon = async |code: &'static str, owner: Option<i64>| {
        create!(Coupon {
            code,
            name: code,
            coupon_type: 1_i32,
            value: 30_000_i64,
            show: true,
            limit_use: Some(10_i32),
            limit_use_with_user: Some(1_i32),
            limit_plan_ids: "[]",
            limit_period: "[]",
            owner_user_id: owner,
            is_gift: false,
            used_count: 0_i32,
            started_at: now - 60,
            ended_at: now + 3_600,
        })
        .await
    };
    let public = coupon("PUBLIC", None).await?;
    let customer = shop.order(0).await?;
    commerce::apply_coupon(customer.user.id, &customer.trade_no, "PUBLIC").await?;
    assert_eq!(pay_late(&customer).await?, "paid");
    let uses = || {
        CouponUsage::query()
            .filter(CouponUsage::coupon_id.eq(public.id))
            .count()
    };
    assert_eq!(uses().await?, 1);

    // The same code, but another order took the customer's only use of it meanwhile.
    let customer = shop.order(0).await?;
    commerce::apply_coupon(customer.user.id, &customer.trade_no, "PUBLIC").await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);
    customer.post(&app, "order/cancel", json!({})).await.assert_ok();
    let second = shop.another(customer.user.id).await?;
    commerce::apply_coupon(customer.user.id, &second, "PUBLIC").await?;
    customer.back(&app, track_id).await.assert_see("به کیف پول شما برگشت");
    assert_eq!(customer.balance().await?, 120_000);
    assert_eq!(uses().await?, 2);

    // A code of one's own went back to its owner, who can still use it.
    let customer = shop.order(0).await?;
    let own = coupon("OWN", Some(customer.user.id as i64)).await?;
    commerce::apply_coupon(customer.user.id, &customer.trade_no, "OWN").await?;
    assert_eq!(Coupon::find_or_fail(own.id).await?.used_count, 1);
    assert_eq!(pay_late(&customer).await?, "refunded");
    assert_eq!(customer.balance().await?, 120_000);
    assert_eq!(Coupon::find_or_fail(own.id).await?.used_count, 0);
    Ok(())
}

#[laravel::test]
async fn a_late_payment_opens_its_order_while_another_one_waits(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);
    customer.post(&app, "order/cancel", json!({})).await.assert_ok();
    let second = shop.another(customer.user.id).await?;
    customer.back(&app, track_id).await.assert_see("پرداخت موفق");
    assert_eq!(customer.status().await?, "paid");
    let waits = OrderExtra::first_where(OrderExtra::trade_no.eq(&second))
        .await?
        .unwrap();
    assert_eq!(Order::find_or_fail(waits.order_id).await?.status, "pending");
    Ok(())
}

#[laravel::test]
async fn an_older_link_pays_an_order_that_became_cheaper(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    let now = laravel::now().timestamp().as_second();
    create!(Coupon {
        code: "OFF",
        name: "OFF",
        coupon_type: 1_i32,
        value: 40_000_i64,
        show: true,
        limit_plan_ids: "[]",
        limit_period: "[]",
        is_gift: false,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 3_600,
    })
    .await?;
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);
    commerce::apply_coupon(customer.user.id, &customer.trade_no, "OFF").await?;
    customer.back(&app, track_id).await.assert_see("پرداخت موفق");
    assert_eq!(customer.status().await?, "paid");
    assert_eq!(customer.balance().await?, 40_000, "what was over is the customer's");
    Ok(())
}

// ── The proxy ──────────────────────────────────────────────────────────────

#[laravel::test]
async fn with_the_proxy_on_zibal_never_sees_this_server(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    settings::set("payment_proxy_enable", "1").await?;
    settings::set("payment_proxy_url", "https://relay.example.ir/payment_proxy.php").await?;
    settings::set("mirror_secret", "shared").await?;
    settings::set("payment_proxy_secret", "typed").await?;

    // It knows only the typed key, as a server whose mirror secret differs would.
    let zibal = Zibal::default();
    let behind = zibal.clone();
    let http = client::fake()
        .with("relay.example.ir/*", move |sent: &client::Request| {
            let body = sent.data();
            if body["_secret"] != "typed" {
                return client::response().status(403).json(json!({ "error": "Forbidden" }));
            }
            let answer = match body["_action"].as_str().unwrap().strip_prefix("zibal_") {
                Some(action) => behind.answer(action, &body),
                None => json!({ "ok": true, "gateway": true }),
            };
            client::response().json(answer)
        })
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }))
        .prevent_stray_requests();
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    customer.back(&app, zibal.last(2)).await.assert_see("پرداخت موفق");
    let actions: Vec<(String, String)> = http
        .sent()
        .iter()
        .filter(|sent| sent.url().contains("relay.example.ir"))
        .map(|sent| {
            let body = sent.data();
            let field = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
            (
                field("_action"),
                if field("_secret") == "typed" { "typed" } else { "shared" }.to_owned(),
            )
        })
        .collect();
    let pairs: Vec<(&str, &str)> = actions.iter().map(|(a, k)| (a.as_str(), k.as_str())).collect();
    // The key that worked is offered first from then on.
    assert_eq!(
        pairs,
        [
            ("zibal_request", "shared"),
            ("zibal_request", "typed"),
            ("zibal_verify", "typed")
        ]
    );
    assert_eq!(proxy::check().await?["state"], "ok");

    // A dead proxy fails the checkout; it is never gone around.
    let http = client::fake()
        .with("relay.example.ir/*", client::failed_connection())
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }))
        .prevent_stray_requests();
    let customer = shop.order(0).await?;
    let refused = customer.checkout(&app, &shop.zibal).await;
    refused.assert_status(500);
    assert!(
        refused.json()["message"].as_str().unwrap().contains("ناموفق"),
        "{}",
        refused.text()
    );
    assert_eq!(asked(&http, "zibal.ir"), 0);
    assert_eq!(asked(&http, "relay.example.ir"), 4, "tried again while there is time");
    assert_eq!(proxy::check().await?["state"], "down");
    assert!(told(&http, ADMIN_CHAT, "پروکسی درگاه پرداخت قطع است").await);
    Ok(())
}

// ── Card transfers ─────────────────────────────────────────────────────────

#[laravel::test]
async fn a_transfer_is_reported_with_a_number_or_a_picture(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let shop = Shop::open().await?;
    let http = Zibal::default().fake();
    let customer = shop.order(0).await?;
    let card = customer.checkout(&app, &shop.card).await.json();
    assert_eq!(card["type"], 0);
    assert_eq!(card["data"]["card_number"], "6037-9911-2233-4455");
    assert_eq!(card["data"]["remaining_seconds"], 1_800);

    for (body, why) in [
        (json!({}), "شماره پیگیری یا تصویر رسید را وارد کنید"),
        (
            json!({ "tracking_number": "RRN-554433" }),
            "شماره پیگیری باید فقط شامل اعداد باشد",
        ),
        (json!({ "tracking_number": "12" }), "شماره پیگیری نامعتبر است"),
        (
            json!({ "receipt": "PHN2Zy8+" }),
            "فقط تصویر JPG، PNG یا WebP پذیرفته می‌شود",
        ),
    ] {
        let refused = customer.post(&app, "card-payment/claim", body).await;
        refused.assert_status(400);
        assert_eq!(refused.json()["message"], why);
    }
    assert_eq!(customer.transfer().await?.status, "pending");

    let picture = format!("data:image/png;base64,{PNG}");
    let claimed = customer
        .post(
            &app,
            "card-payment/claim",
            json!({ "tracking_number": "۱۲۳۴۵۶", "receipt": picture }),
        )
        .await;
    claimed.assert_ok();
    assert_eq!(claimed.json()["data"]["receipt"], true);
    let transfer = customer.transfer().await?;
    assert_eq!(transfer.status, "claimed");
    assert_eq!(transfer.tracking_number.as_deref(), Some("123456"));
    assert_eq!(receipts::read(&transfer).await?.unwrap().1, "image/png");
    assert!(told(&http, ADMIN_CHAT, &customer.trade_no).await);
    assert_eq!(asked(&http, "/sendPhoto"), 1);

    // The money may be on its way: the order can be neither cancelled nor sent to the bank.
    for path in ["order/cancel", "card-payment/cancel", "order/checkout"] {
        let refused = customer.post(&app, path, json!({ "method": shop.card.id })).await;
        assert!(refused.status().is_client_error(), "{path}: {}", refused.text());
    }
    assert_eq!(customer.status().await?, "pending");

    // The same number does not report another transfer, and the same amount within minutes is
    // pointed out to the admin.
    let second = shop.order(0).await?;
    second.checkout(&app, &shop.card).await.assert_ok();
    let again = second
        .post(&app, "card-payment/claim", json!({ "tracking_number": "123456" }))
        .await;
    again.assert_status(400);
    assert_eq!(again.json()["message"], "این شماره پیگیری قبلاً استفاده شده است");
    second
        .post(&app, "card-payment/claim", json!({ "receipt": PNG }))
        .await
        .assert_ok();
    assert!(second.transfer().await?.duplicate_warning);

    // A picture after the claim replaces the first and reaches the admins as well.
    let first = second.transfer().await?.receipt_path.unwrap();
    second
        .post(&app, "card-payment/receipt", json!({ "receipt": PNG }))
        .await
        .assert_ok();
    assert_ne!(second.transfer().await?.receipt_path.unwrap(), first);
    assert!(storage::get(&first).await.is_err(), "the replaced picture is gone");
    assert_eq!(asked(&http, "/sendPhoto"), 3);

    // A stranger sees nothing of it.
    let foreign = app
        .get(format!("/api/v1/user/card-payment/info?trade_no={}", customer.trade_no))
        .header("Authorization", &second.jwt)
        .await;
    foreign.assert_status(404);

    // Not reported yet: the customer can give it up, order and all.
    let third = shop.order(20_000).await?;
    third.checkout(&app, &shop.card).await.assert_ok();
    third.post(&app, "card-payment/cancel", json!({})).await.assert_ok();
    assert_eq!(third.status().await?, "cancelled");
    assert_eq!(third.balance().await?, 20_000);
    Ok(())
}

#[laravel::test]
async fn an_admin_decides_a_transfer_once(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let http = zibal.fake();
    let admin = shop.admin.id;
    // (from the wallet, what arrived, status of the transfer, of the order, wallet afterwards)
    for (number, (wallet, arrived, status, order, balance)) in [
        (0, None, "verified_full", "paid", 0),
        (50_000, Some(100_000), "verified_full", "paid", 0),
        (50_000, Some(130_000), "verified_excess", "paid", 30_000),
        (50_000, Some(60_000), "verified_partial", "cancelled", 110_000),
    ]
    .into_iter()
    .enumerate()
    {
        let customer = shop.order(wallet).await?;
        let id = customer.transferred(&app, &shop, &format!("70000{number}")).await?;
        match arrived {
            None => cards::verify_full(admin, id).await?,
            Some(arrived) => cards::verify_amount(admin, id, arrived).await?,
        };
        assert_eq!(customer.transfer().await?.status, status);
        assert_eq!(customer.status().await?, order, "{status}");
        assert_eq!(customer.balance().await?, balance, "{status}");
        // The second admin, or the second tap, is told so and changes nothing.
        for again in [
            cards::verify_full(admin, id).await,
            cards::verify_amount(admin, id, 900_000).await,
            cards::reject(admin, id, "").await,
        ] {
            assert_eq!(again.unwrap_err().to_string(), "این پرداخت قبلاً پردازش شده است");
        }
        assert_eq!(customer.balance().await?, balance, "{status}");
    }

    // Nothing arrived: what the order had taken goes back.
    let customer = shop.order(50_000).await?;
    let id = customer.transferred(&app, &shop, "710001").await?;
    let rejected = app
        .post("/api/v1/admin/card-payment/reject")
        .header("Authorization", &shop.admin_jwt)
        .json(json!({ "id": id, "reason": "واریزی مشاهده نشد" }))
        .await;
    rejected.assert_ok();
    assert_eq!(customer.status().await?, "cancelled");
    assert_eq!(customer.balance().await?, 50_000);
    let info = app
        .get(format!("/api/v1/user/card-payment/info?trade_no={}", customer.trade_no))
        .header("Authorization", &customer.jwt)
        .await
        .json();
    assert_eq!(info["data"]["status"], "rejected");
    assert_eq!(info["data"]["reject_reason"], "واریزی مشاهده نشد");

    // Paid through the bank while the transfer waited for its admin: the customer keeps both.
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);
    let id = customer.transferred(&app, &shop, "720001").await?;
    customer.back(&app, track_id).await.assert_see("پرداخت موفق");
    assert_eq!(customer.status().await?, "paid");
    let outcome = cards::verify_full(admin, id).await?;
    assert!(outcome.contains("کیف پول"), "{outcome}");
    assert_eq!(customer.balance().await?, 150_000);
    // An admin who opened the order by hand did so for this very transfer.
    let customer = shop.order(0).await?;
    let id = customer.transferred(&app, &shop, "730001").await?;
    app.post("/api/v1/admin/order/paid")
        .header("Authorization", &shop.admin_jwt)
        .json(json!({ "trade_no": customer.trade_no }))
        .await
        .assert_ok();
    cards::verify_full(admin, id).await?;
    assert_eq!(customer.balance().await?, 0);

    // Nobody decides a transfer that was not reported, and nonsense is refused.
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.card).await.assert_ok();
    let id = customer.transfer().await?.id;
    assert!(cards::verify_full(admin, id).await.is_err());
    assert!(cards::verify_amount(admin, id, 0).await.is_err());
    assert!(cards::verify_full(admin, 999_999).await.is_err());
    assert_eq!(customer.status().await?, "pending");
    assert_eq!(asked(&http, "/sendPhoto"), 0);
    Ok(())
}

#[laravel::test]
async fn a_transfer_nobody_reported_expires_and_can_still_be_confirmed(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    app.freeze_second();
    let late = shop.order(50_000).await?;
    late.checkout(&app, &shop.card).await.assert_ok();
    let reported = shop.order(0).await?;
    reported.transferred(&app, &shop, "740001").await?;
    let elsewhere = shop.order(0).await?;
    elsewhere.checkout(&app, &shop.card).await.assert_ok();
    elsewhere.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);

    app.travel(29.minutes());
    assert_eq!(commerce::expire_pending_orders_and_cards().await?, (0, 0));
    app.travel(2.minutes());
    let claim = late
        .post(&app, "card-payment/claim", json!({ "tracking_number": "750001" }))
        .await;
    assert_eq!(claim.json()["message"], "مهلت پرداخت به پایان رسیده است");
    elsewhere.back(&app, track_id).await.assert_see("پرداخت موفق");
    commerce::expire_pending_orders_and_cards().await?;
    assert_eq!(late.transfer().await?.status, "expired");
    assert_eq!(late.status().await?, "cancelled");
    assert_eq!(late.balance().await?, 50_000);
    assert_eq!(
        elsewhere.transfer().await?.status,
        "cancelled",
        "no money is looked for"
    );
    assert_eq!(elsewhere.status().await?, "paid");
    // The money of a reported transfer may be here: nothing takes its order away but an admin.
    app.travel(5.days());
    commerce::expire_pending_orders_and_cards().await?;
    assert_eq!(reported.status().await?, "pending");
    assert_eq!(reported.transfer().await?.status, "claimed");

    // The customer shows the receipt to an admin after all.
    cards::verify_full(shop.admin.id, late.transfer().await?.id).await?;
    assert_eq!(late.status().await?, "refunded");
    assert_eq!(late.balance().await?, 150_000);
    assert!(late.subscribed().await?.is_none());
    assert_eq!(ReservedPlan::query().count().await?, 0);
    Ok(())
}

// ── Payments nobody came back for ──────────────────────────────────────────

#[laravel::test]
async fn a_payment_is_found_when_the_customer_does_not_come_back(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let http = zibal.fake();
    app.freeze_second();
    let mut customers = Vec::new();
    // Paid; still at the bank; given up at the bank; a status nobody knows.
    for status in [2, 0, 3, 99] {
        let customer = shop.order(0).await?;
        customer.checkout(&app, &shop.zibal).await.assert_ok();
        zibal.last(status);
        customers.push(customer);
    }
    let [paid, waiting, given_up, strange] = <[Customer; 4]>::try_from(customers).ok().unwrap();
    let run = async || recovery::check_pending(Recovery::default()).await;

    let report = run().await?;
    assert_eq!(
        (&report["checked"], &report["settled"]),
        (&json!(4), &json!(1)),
        "{report}"
    );
    assert_eq!(paid.status().await?, "paid");
    assert!(paid.subscribed().await?.is_some());
    for unpaid in [&waiting, &given_up, &strange] {
        assert_eq!(unpaid.status().await?, "pending");
    }

    // Half an hour on, the unused link is cancelled; what is not understood is only reported.
    app.travel(31.minutes());
    run().await?;
    assert_eq!(waiting.status().await?, "cancelled");
    assert_eq!(given_up.status().await?, "pending");
    assert_eq!(strange.status().await?, "pending");
    assert!(told(&http, ADMIN_CHAT, "وضعیت 99 شناخته نشد").await);
    app.travel(91.minutes());
    run().await?;
    assert_eq!(given_up.status().await?, "cancelled");
    assert_eq!(strange.status().await?, "pending");

    // The customer of the cancelled one paid after all; only the hourly run looks at those.
    zibal.links()[1].status = 2;
    let track = PaymentTrack::first_where(PaymentTrack::trade_no.eq(&waiting.trade_no))
        .await?
        .unwrap();
    assert!(track.is_used, "a cancelled order's link is not accepted any more");
    Ok(())
}

#[laravel::test]
async fn a_payment_for_a_cancelled_order_is_found_by_the_hourly_run(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    app.freeze_second();
    let customer = shop.order(50_000).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    zibal.last(2);
    customer.post(&app, "order/cancel", json!({})).await.assert_ok();
    assert_eq!(customer.balance().await?, 50_000);

    app.travel(6.minutes());
    app.command("payment:check-pending").await.assert_successful();
    assert_eq!(customer.balance().await?, 50_000);
    app.command("payment:check-pending --check-cancelled")
        .await
        .assert_successful();
    assert_eq!(customer.balance().await?, 150_000);
    assert_eq!(customer.status().await?, "refunded");
    app.travel(6.minutes());
    app.command("payment:check-pending --check-cancelled")
        .await
        .assert_successful();
    assert_eq!(customer.balance().await?, 150_000);
    Ok(())
}

#[laravel::test]
async fn zibals_silence_and_a_wrong_amount_are_not_taken_for_a_payment(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    app.freeze_second();
    let silent = client::fake()
        .with(
            "gateway.zibal.ir/v1/request",
            json!({ "result": 100, "trackId": 6_001 }),
        )
        .with("gateway.zibal.ir/v1/inquiry", client::failed_connection())
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    for _ in 0..4 {
        app.travel(11.minutes());
        recovery::check_pending(Recovery::default()).await?;
    }
    assert_eq!(customer.status().await?, "pending", "the customer may have paid");
    assert_eq!(customer.balance().await?, 0);
    assert!(told(&silent, ADMIN_CHAT, "جواب نمی‌دهد").await);
    let alerts = silent
        .sent()
        .iter()
        .filter(|sent| {
            sent.data()["text"]
                .as_str()
                .is_some_and(|text| text.contains("جواب نمی‌دهد"))
        })
        .count();
    assert_eq!(alerts, 1, "said once, not on every run");

    // Accepted by us at Zibal, but for less than the order costs: the wallet, once, and the order
    // is closed.
    let _paid = client::fake()
        .with("gateway.zibal.ir/v1/inquiry", json!({ "result": 100, "status": 1 }))
        .with("gateway.zibal.ir/v1/verify", json!({ "result": 201, "amount": 10 }))
        .with("api.telegram.org/*", json!({ "ok": true, "result": {} }));
    for _ in 0..2 {
        app.travel(11.minutes());
        recovery::check_pending(Recovery::default()).await?;
    }
    assert_eq!(customer.status().await?, "refunded");
    assert_eq!(customer.balance().await?, 150_000);
    assert!(customer.subscribed().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn links_are_given_up_and_forgotten_after_days(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    app.freeze_second();
    let customer = shop.order(0).await?;
    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let links = |used: bool| PaymentTrack::query().filter(PaymentTrack::is_used.eq(used)).count();
    app.travel(47.hours());
    app.command("payment:expire-old-tracks").await.assert_successful();
    assert_eq!((links(false).await?, links(true).await?), (1, 0));
    app.travel(2.hours());
    app.command("payment:expire-old-tracks").await.assert_successful();
    app.command("payment:cleanup-tracks").await.assert_successful();
    // A used link tells a receipt shown twice from a new one; it stays three days.
    assert_eq!((links(false).await?, links(true).await?), (0, 1));
    app.travel(24.hours());
    app.command("payment:cleanup-tracks").await.assert_successful();
    assert_eq!((links(false).await?, links(true).await?), (0, 0));
    app.command("payment:audit --hours=72 --fix").await.assert_successful();
    app.command("payment:health").await.assert_successful();
    Ok(())
}

// ── The methods ────────────────────────────────────────────────────────────

#[laravel::test]
async fn an_admin_sets_up_methods_in_the_app_and_on_the_page(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;
    let api = async |path: &str, body: Value| {
        app.post(format!("/api/v1/admin/payment/{path}"))
            .header("Authorization", &jwt)
            .json(body)
            .await
    };

    // The form of a method nobody has set up yet.
    let form = api("getPaymentForm", json!({ "payment": "Card2Card" })).await;
    form.assert_ok();
    assert_eq!(form.json()["data"]["card_number"]["label"], "شماره کارت");
    assert!(form.json()["data"]["card_number"].get("value").is_none());

    // A new one is off until the admin switches it on, and saving it later leaves that alone.
    let config = json!({ "card_number": "6037991122334455", "card_holder": "Ali" });
    let card = json!({ "name": "کارت", "payment": "Card2Card", "config": config });
    api("save", card.clone()).await.assert_ok();
    let method = Payment::query().first().await?.unwrap();
    assert!(!method.enable);
    let mut changed = card.clone();
    changed["id"] = json!(method.id);
    changed["name"] = json!("کارت بانکی");
    changed["handling_fee_percent"] = json!("1.5");
    api("save", changed).await.assert_ok();
    let method = Payment::find_or_fail(method.id).await?;
    assert!(!method.enable);
    assert_eq!(method.name, "کارت بانکی");
    assert_eq!(method.handling_fee_percent.as_deref(), Some("1.5"));
    let form = api("getPaymentForm", json!({ "payment": "Card2Card", "id": method.id })).await;
    assert_eq!(form.json()["data"]["card_holder"]["value"], "Ali");
    api("show", json!({ "id": method.id })).await.assert_ok();
    assert!(Payment::find_or_fail(method.id).await?.enable);

    for (field, value) in [
        ("name", json!("")),
        ("config", json!({})),
        ("notify_domain", json!("pay.example.com")),
        ("handling_fee_percent", json!("101")),
        ("handling_fee_fixed", json!("abc")),
    ] {
        let mut wrong = card.clone();
        wrong[field] = value;
        let refused = api("save", wrong).await;
        assert!(refused.status().is_client_error(), "{field}: {}", refused.text());
    }
    assert_eq!(Payment::query().count().await?, 1);

    // The same on the panel's own page.
    let page = async |path: String, body: Value| app.post(format!("/admin/{path}")).acting_as(&admin).form(body).await;
    page(
        "payments".into(),
        json!({
            "name": "زیبال",
            "payment": "ZibalPayment",
            "config_json": r#"{"zibal_merchant":"shop","zibal_callback":""}"#,
            "handling_fee_fixed": "",
            "handling_fee_percent": "",
            "notify_domain": "",
        }),
    )
    .await
    .assert_redirect();
    let zibal = Payment::first_where(Payment::payment.eq("ZibalPayment"))
        .await?
        .unwrap();
    assert!(!zibal.enable);
    page(format!("payments/{}/toggle", zibal.id), json!({}))
        .await
        .assert_redirect();
    assert!(Payment::find_or_fail(zibal.id).await?.enable);
    page(
        "payments".into(),
        json!({ "id": zibal.id, "name": "", "payment": "ZibalPayment", "config_json": "{}" }),
    )
    .await
    .assert_redirect();
    assert_eq!(Payment::find_or_fail(zibal.id).await?.name, "زیبال");
    Ok(())
}

#[laravel::test]
async fn the_admin_page_decides_transfers(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let shop = Shop::open().await?;
    let _http = Zibal::default().fake();
    let post = async |path: String, body: Value| {
        app.post(format!("/admin/cards/{path}"))
            .acting_as(&shop.admin)
            .form(body)
            .await
            .assert_redirect_to("/admin?tab=finance");
    };
    let mut transfers = Vec::new();
    for number in ["760001", "760002", "760003"] {
        let customer = shop.order(0).await?;
        let id = customer.transferred(&app, &shop, number).await?;
        customer
            .post(&app, "card-payment/receipt", json!({ "receipt": PNG }))
            .await
            .assert_ok();
        let receipt = app
            .get(format!("/admin/cards/{id}/receipt"))
            .acting_as(&shop.admin)
            .await;
        receipt.assert_ok().assert_header("Content-Type", "image/png");
        transfers.push((customer, id));
    }
    post(format!("{}/approve", transfers[0].1), json!({})).await;
    post(
        format!("{}/verify-different", transfers[1].1),
        json!({ "paid_amount": 155_000 }),
    )
    .await;
    post(
        format!("{}/reject", transfers[2].1),
        json!({ "reason": "مبلغ اشتباه است" }),
    )
    .await;
    // A decision on one that is decided is answered on the page, not with an error.
    post(format!("{}/approve", transfers[2].1), json!({})).await;
    let mut found = Vec::new();
    for (customer, _) in &transfers {
        found.push((customer.transfer().await?.status, customer.status().await?));
    }
    let found: Vec<(&str, &str)> = found.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(
        found,
        [
            ("verified_full", "paid"),
            ("verified_excess", "paid"),
            ("rejected", "cancelled")
        ]
    );
    assert_eq!(transfers[1].0.balance().await?, 5_000);
    assert_eq!(
        transfers[2].0.transfer().await?.reject_reason.as_deref(),
        Some("مبلغ اشتباه است")
    );
    let page = app.get("/admin/react?tab=finance").acting_as(&shop.admin).await;
    page.assert_ok().assert_see("تأیید شده").assert_see("6037991122334455");
    Ok(())
}

// ── The bot ────────────────────────────────────────────────────────────────

/// Press a button, or send a text or a picture, as this chat, and say what the bot answered.
async fn bot(app: &Application, chat: i64, what: Value) -> laravel::Result<String> {
    let from = json!({ "id": chat });
    let chat = json!({ "id": chat, "type": "private" });
    let update = if let Some(button) = what.get("button") {
        json!({ "callback_query": { "id": "cb", "from": from, "message": { "message_id": 900, "chat": chat }, "data": button } })
    } else {
        let mut message = what;
        message["message_id"] = json!(1);
        message["from"] = from;
        message["chat"] = chat;
        json!({ "message": message })
    };
    let answer = app
        .post("/api/v1/guest/telegram/webhook")
        .header("X-Telegram-Bot-Api-Secret-Token", BOT)
        .json(update)
        .await;
    answer.assert_ok();
    Ok(answer.json()["reply"].as_str().unwrap_or_default().to_owned())
}

#[laravel::test]
async fn a_customer_buys_in_the_bot(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let behind = zibal.clone();
    let http = client::fake()
        .with("gateway.zibal.ir/v1/*", move |sent: &client::Request| {
            behind.answer(sent.url().rsplit('/').next().unwrap(), &sent.data())
        })
        .with(
            "api.telegram.org/*/getFile*",
            json!({ "ok": true, "result": { "file_path": "photos/1.png" } }),
        )
        .with(
            "api.telegram.org/file/*",
            client::response().body(BASE64_STANDARD.decode(PNG).unwrap()),
        )
        .with(
            "api.telegram.org/*",
            json!({ "ok": true, "result": { "message_id": 900 } }),
        )
        .prevent_stray_requests();
    let now = laravel::now().timestamp().as_second();
    create!(Coupon {
        code: "HALF",
        name: "HALF",
        coupon_type: 2_i32,
        value: 50_i64,
        show: true,
        limit_plan_ids: "[]",
        limit_period: "[]",
        is_gift: false,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 3_600,
    })
    .await?;
    let user = User::factory().create().await?;
    let chat = 83_000;
    chat_with(&user, chat).await?;
    let say = async |text: &str| bot(&app, chat, json!({ "text": text })).await;
    let press = async |button: String| bot(&app, chat, json!({ "button": button })).await;
    let buy = format!("tg_order_{}_month_price", shop.plan.id);
    let latest = async || {
        let order = Order::query()
            .filter(Order::user_id.eq(user.id))
            .order_by(Order::id.desc())
            .first()
            .await?
            .unwrap();
        let extra = OrderExtra::first_where(OrderExtra::order_id.eq(order.id))
            .await?
            .unwrap();
        Ok::<_, laravel::Error>((order, extra.trade_no))
    };

    // Two orders in a row: the first one is given up for the second.
    press(buy.clone()).await?;
    let (first, _) = latest().await?;
    let text = press(buy.clone()).await?;
    assert!(text.contains("150,000"), "{text}");
    let (order, trade_no) = latest().await?;
    assert_ne!(order.id, first.id);
    assert_eq!(Order::find_or_fail(first.id).await?.status, "cancelled");

    // One discount code, once.
    press(format!("tg_coupon_{trade_no}")).await?;
    let text = say("NOPE").await?;
    assert!(text.starts_with('❌'), "{text}");
    let text = say("HALF").await?;
    assert!(text.contains("75,000"), "{text}");
    press(format!("tg_coupon_{trade_no}")).await?;
    let _ = say("HALF").await?;
    assert_eq!(Order::find_or_fail(order.id).await?.amount, 75_000);

    // The bank first, then a transfer after all, reported with a picture and a remark under it.
    let text = press(format!("tg_pay_{}_{trade_no}", shop.zibal.id)).await?;
    assert!(
        text.contains(&format!("gateway.zibal.ir/start/{}", zibal.last(0))),
        "{text}"
    );
    let text = press(format!("tg_pay_{}_{trade_no}", shop.card.id)).await?;
    assert!(
        text.contains("6037-9911-2233-4455") && text.contains("75,000"),
        "{text}"
    );
    let text = say("سلام").await?;
    assert!(text.contains("شماره پیگیری باید فقط شامل اعداد باشد"), "{text}");
    let picture = json!({ "photo": [{ "file_id": "fid" }], "caption": "واریز شد" });
    let text = bot(&app, chat, picture).await?;
    assert!(text.contains("تصویر رسید"), "{text}");
    let card = CardPayment::first_where(CardPayment::trade_no.eq(&trade_no))
        .await?
        .unwrap();
    assert_eq!(card.status, "claimed");
    assert_eq!(card.receipt_file_id.as_deref(), Some("fid"));
    assert_eq!(card.tracking_number, None);
    assert!(card.receipt_path.is_some(), "kept for the panel's page as well");

    // Until an admin has looked at it, nothing else is bought, and nothing is lost by trying.
    for button in [
        buy.clone(),
        "tg_charge_50000".into(),
        format!("tg_pay_{}_{trade_no}", shop.zibal.id),
    ] {
        let text = press(button.clone()).await?;
        assert!(text.contains("در حال بررسی"), "{button}: {text}");
    }
    press(format!("tg_order_cancel_{trade_no}")).await?;
    assert_eq!(Order::find_or_fail(order.id).await?.status, "pending");
    assert!(
        press(format!("tg_order_view_{trade_no}"))
            .await?
            .contains("رسید دریافت شده")
    );
    // The admins are reminded once.
    for _ in 0..2 {
        press(format!("tg_remind_{}", card.id)).await?;
    }
    assert_eq!(Ticket::query().filter(Ticket::user_id.eq(user.id)).count().await?, 1);

    // The admin wants to reject, thinks better of it, and is asked for a reason the next time.
    let admin = async |button: String| bot(&app, ADMIN_CHAT, json!({ "button": button })).await;
    let buttons = || {
        http.sent()
            .iter()
            .rev()
            .find(|sent| sent.url().contains("/editMessageReplyMarkup"))
            .map(|sent| sent.data()["reply_markup"].to_string())
            .unwrap()
    };
    admin(format!("card_reject_{}", card.id)).await?;
    assert!(buttons().contains(&format!("card_confirm_reject_{}_fraud", card.id)));
    admin(format!("card_reject_back_{}", card.id)).await?;
    assert!(buttons().contains(&format!("card_verify_full_{}", card.id)));
    assert_eq!(CardPayment::find_or_fail(card.id).await?.status, "claimed");
    admin(format!("card_confirm_reject_{}_wrong_amount", card.id)).await?;
    let card = CardPayment::find_or_fail(card.id).await?;
    assert_eq!(
        (card.status.as_str(), card.reject_reason.as_deref()),
        ("rejected", Some("مبلغ اشتباه است"))
    );
    assert!(told(&http, chat, "مبلغ اشتباه است").await);
    // A second tap is answered over the chat; the webhook does not fail, or Telegram would repeat it.
    admin(format!("card_verify_full_{}", card.id)).await?;
    assert_eq!(Order::find_or_fail(order.id).await?.status, "cancelled");
    http.assert_sent(|sent| {
        sent.url().contains("/answerCallbackQuery")
            && sent.data()["text"]
                .as_str()
                .is_some_and(|text| text.contains("قبلاً پردازش شده"))
    });

    // A plan that cannot be bought any more: the unpaid order the customer has is kept.
    press(buy.clone()).await?;
    let (kept, _) = latest().await?;
    let mut plan = shop.plan;
    update!(plan { enabled: false }).await?;
    let text = press(buy).await?;
    assert!(!text.is_empty());
    assert_eq!(Order::find_or_fail(kept.id).await?.status, "pending");
    assert_eq!(latest().await?.0.id, kept.id);
    let profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    assert_eq!(profile.telegram_id, Some(chat));
    Ok(())
}

// ── What admins do with orders ─────────────────────────────────────────────

#[laravel::test]
async fn an_assigned_order_waits_for_its_payment(app: Application) -> laravel::Result<()> {
    let shop = Shop::open().await?;
    let zibal = Zibal::default();
    let _http = zibal.fake();
    let user = User::factory().create().await?;
    let jwt = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
    let api = async |path: &str, body: Value| {
        app.post(format!("/api/v1/admin/order/{path}"))
            .header("Authorization", &shop.admin_jwt)
            .json(body)
            .await
    };
    let assign = json!({
        "email": user.email, "plan_id": shop.plan.id, "period": "month_price", "total_amount": 90_000
    });
    let mut wrong = assign.clone();
    wrong["period"] = json!("fortnight");
    api("assign", wrong).await.assert_status(422);
    let assigned = api("assign", assign.clone()).await;
    assigned.assert_ok();
    let trade_no = assigned.json()["data"].as_str().unwrap().to_owned();
    let customer = Customer { user, jwt, trade_no };
    assert_eq!(customer.status().await?, "pending");
    assert!(customer.subscribed().await?.is_none());
    // One unpaid order at a time, as in the shop.
    api("assign", assign).await.assert_status(422);

    // Only its commission is edited by hand; an order is opened by paying it.
    let edit = json!({ "trade_no": customer.trade_no, "status": "paid", "commission_status": 3 });
    api("update", edit).await.assert_ok();
    let (order, extra) = customer.order().await?;
    assert_eq!((order.status.as_str(), extra.commission_status), ("pending", 3));
    let edit = json!({ "trade_no": customer.trade_no, "commission_status": 2 });
    api("update", edit).await.assert_status(422);

    customer.checkout(&app, &shop.zibal).await.assert_ok();
    let track_id = zibal.last(2);
    assert_eq!(zibal.links()[0].rial, 900_000);
    customer.back(&app, track_id).await.assert_see("پرداخت موفق");
    assert_eq!(customer.subscribed().await?.unwrap().plan_id, shop.plan.id);
    Ok(())
}
