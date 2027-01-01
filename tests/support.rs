//! What customers ask support and what they can read by themselves: tickets, articles, announcements.

use app::{
    jobs::{SendMailJob, SendTelegramJob, TicketNotice},
    models::{Administrator, ApiSession, KnowledgeArticle, Notice, Order, Plan, Subscription, Ticket, User},
    services::{auth_api, settings, subscription_links, tickets},
};
use axum::http::HeaderMap;
use laravel::{
    http::client,
    model::{create, update},
    queue,
    testing::{TestResponse, prelude::*},
    time::ToSpan,
};
use serde_json::Value;

const GIGABYTE: i64 = 1_073_741_824;

/// Somebody signed in to the app.
struct Visitor<'a> {
    app: &'a Application,
    user: User,
    jwt: String,
}

impl<'a> Visitor<'a> {
    async fn new(app: &'a Application, name: &str) -> laravel::Result<Self> {
        let mut user = User::factory().create().await?;
        update!(user {
            email: format!("{name}@example.com")
        })
        .await?;
        auth_api::ensure_profile(user.id).await?;
        let jwt = auth_api::issue_session(&user, &HeaderMap::new()).await?.0;
        Ok(Self { app, user, jwt })
    }

    async fn admin(app: &'a Application) -> laravel::Result<Self> {
        let admin = Self::new(app, "admin").await?;
        create!(Administrator { user_id: admin.user.id }).await?;
        Ok(admin)
    }

    async fn get(&self, path: &str) -> TestResponse {
        self.app
            .get(format!("/api/v1/{path}"))
            .header("Authorization", &self.jwt)
            .await
    }

    async fn post(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .post(format!("/api/v1/{path}"))
            .header("Authorization", &self.jwt)
            .json(body)
            .await
    }

    /// The data of an answer that must be there.
    async fn read(&self, path: &str) -> Value {
        let answer = self.get(path).await;
        answer.assert_ok();
        answer.json()["data"].clone()
    }

    async fn profile(&self) -> laravel::Result<app::models::UserProfile> {
        auth_api::ensure_profile(self.user.id).await
    }

    async fn opens_a_ticket(&self, subject: &str) -> laravel::Result<u64> {
        self.post(
            "user/ticket/save",
            json!({ "subject": subject, "level": "1", "message": "وصل نمی‌شود" }),
        )
        .await
        .assert_ok();
        Ok(tickets::has_open(self.user.id).await?.expect("the ticket is open"))
    }

    async fn subscribes(&self, expires: i64) -> laravel::Result<()> {
        let plan = create!(Plan {
            name: "طرح",
            quota_gib: 50_i64,
            months: 1_i32,
            price: 100_000_i64,
            enabled: true,
        })
        .await?;
        create!(Subscription {
            user_id: self.user.id,
            plan_id: plan.id,
            expires,
            quota_bytes: 50 * GIGABYTE,
            used_bytes: 3 * GIGABYTE,
            uploaded: GIGABYTE,
        })
        .await?;
        Ok(())
    }
}

fn column(rows: &Value, name: &str) -> Vec<Value> {
    rows.as_array().unwrap().iter().map(|row| row[name].clone()).collect()
}

#[laravel::test]
async fn customer_and_support_take_turns(app: Application) -> laravel::Result<()> {
    let admin = Visitor::admin(&app).await?;
    let sara = Visitor::new(&app, "sara").await?;
    let omid = Visitor::new(&app, "omid").await?;
    let sent = queue::fake();
    app.freeze_second();

    // A subject, a text and a level are needed, and one ticket is open at a time.
    for lacking in [
        json!({ "subject": "", "level": 1, "message": "متن" }),
        json!({ "subject": "موضوع", "level": 1, "message": " " }),
        json!({ "subject": "موضوع", "message": "متن" }),
        json!({ "subject": "موضوع", "level": 3, "message": "متن" }),
    ] {
        sara.post("user/ticket/save", lacking).await.assert_status(422);
    }
    let id = sara.opens_a_ticket("اتصال").await?;
    sara.post(
        "user/ticket/save",
        json!({ "subject": "دوم", "level": 1, "message": "متن" }),
    )
    .await
    .assert_status(422);
    assert_eq!(sent.pushed::<TicketNotice>().len(), 1);

    // Nobody else sees it, and its owner waits for an answer.
    omid.get(&format!("user/ticket/fetch?id={id}")).await.assert_status(404);
    let more = json!({ "id": id, "message": "هنوز وصل نمی‌شود" });
    omid.post("user/ticket/reply", more.clone()).await.assert_status(404);
    sara.post("user/ticket/reply", more.clone()).await.assert_status(422);
    let now = laravel::now().timestamp().as_second();
    assert_eq!(
        sara.read("user/ticket/fetch").await,
        json!([{
            "id": id, "user_id": sara.user.id, "subject": "اتصال", "level": 1, "status": 0, "reply_status": 0,
            "created_at": now, "updated_at": now,
        }])
    );

    // The answer arrives by e-mail and on Telegram, and it is the customer's turn.
    settings::set("telegram_bot_enable", "1").await?;
    let mut profile = sara.profile().await?;
    update!(profile { telegram_id: 501_i64 }).await?;
    app.travel(5.minutes());
    admin
        .post(
            "admin/ticket/reply",
            json!({ "id": id, "message": "نسخهٔ تازه را نصب کنید" }),
        )
        .await
        .assert_ok();
    let mail = sent.pushed::<SendMailJob>();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].email, "sara@example.com");
    assert!(mail[0].body.contains("نسخهٔ تازه را نصب کنید"), "{}", mail[0].body);
    let telegram = sent.pushed::<SendTelegramJob>();
    assert_eq!(telegram.len(), 1);
    assert_eq!(telegram[0].chat, 501);
    let conversation = sara.read(&format!("user/ticket/fetch?id={id}")).await;
    assert_eq!(conversation["reply_status"], 1);
    assert_eq!(conversation["updated_at"], now + 300);
    assert_eq!(column(&conversation["message"], "is_me"), [json!(true), json!(false)]);
    // The same conversation from the other side.
    let conversation = admin.read(&format!("admin/ticket/fetch?id={id}")).await;
    assert_eq!(column(&conversation["message"], "is_me"), [json!(false), json!(true)]);
    assert_eq!(conversation["email"], "sara@example.com");

    // A second answer within half an hour is no second letter.
    sara.post("user/ticket/reply", more).await.assert_ok();
    admin
        .post("admin/ticket/reply", json!({ "id": id, "message": "لطفاً عکس بفرستید" }))
        .await
        .assert_ok();
    assert_eq!(sent.pushed::<SendMailJob>().len(), 1);
    assert_eq!(sent.pushed::<SendTelegramJob>().len(), 2);

    // A closed ticket takes nothing from the customer; an answer of ours opens it again.
    sara.post("user/ticket/close", json!({ "id": id })).await.assert_ok();
    sara.post("user/ticket/reply", json!({ "id": id, "message": "راستی" }))
        .await
        .assert_status(422);
    let second = sara.opens_a_ticket("پرداخت").await?;
    app.travel(31.minutes());
    admin
        .post("admin/ticket/reply", json!({ "id": id, "message": "حل شد؟" }))
        .await
        .assert_ok();
    assert!(!Ticket::find_or_fail(id).await?.closed);
    assert_eq!(sent.pushed::<SendMailJob>().len(), 2);

    // The administrator's list: what happened last comes first, by state and by customer.
    let third = omid.opens_a_ticket("سؤال").await?;
    let listed = async |query: &str| column(&admin.read(&format!("admin/ticket/fetch?{query}")).await, "id");
    assert_eq!(listed("").await, [third, id, second].map(|id| json!(id)));
    assert_eq!(listed("reply_status[]=1").await, [json!(id)]);
    assert_eq!(
        listed("status=0&reply_status[]=0").await,
        [third, second].map(|id| json!(id))
    );
    assert_eq!(listed("status=1").await, [json!(null); 0]);
    assert_eq!(listed("email=omid@example.com").await, [json!(third)]);
    assert_eq!(listed("email=nobody@example.com").await.len(), 3);
    Ok(())
}

#[laravel::test]
async fn the_panel_decides_who_may_open_a_ticket(app: Application) -> laravel::Result<()> {
    let sara = Visitor::new(&app, "sara").await?;
    let ticket = json!({ "subject": "اتصال", "level": 0, "message": "متن" });
    settings::set("ticket_status", "1").await?;
    let refused = sara.post("user/ticket/save", ticket.clone()).await;
    refused.assert_status(422);
    refused.assert_see("ابتدا یک بسته خریداری کنید");
    sara.subscribes(0).await?;
    let plan = Plan::query().first().await?.unwrap();
    create!(Order {
        user_id: sara.user.id,
        plan_id: plan.id,
        name: "طرح",
        amount: 100_000_i64,
        status: "paid",
    })
    .await?;
    sara.post("user/ticket/save", ticket.clone()).await.assert_ok();
    let id = tickets::has_open(sara.user.id).await?.unwrap();
    sara.post("user/ticket/close", json!({ "id": id })).await.assert_ok();
    settings::set("ticket_status", "2").await?;
    sara.post("user/ticket/save", ticket).await.assert_status(422);
    Ok(())
}

#[laravel::test]
async fn commission_is_paid_out_through_a_ticket(app: Application) -> laravel::Result<()> {
    let sara = Visitor::new(&app, "sara").await?;
    sara.opens_a_ticket("اتصال").await?;
    let wish = |method: &str| json!({ "withdraw_method": method, "withdraw_account": 6037991122334455_u64 });
    let mut profile = sara.profile().await?;
    update!(profile {
        commission_balance: 9_999_i64
    })
    .await?;
    // The setting counts in hundreds: 100 are 10,000 tomans.
    let refused = sara.post("user/ticket/withdraw", wish("USDT")).await;
    refused.assert_status(422);
    refused.assert_see("10,000");
    update!(profile {
        commission_balance: 10_000_i64
    })
    .await?;
    sara.post("user/ticket/withdraw", wish("Paypal"))
        .await
        .assert_status(422);
    settings::set("withdraw_close_enable", "1").await?;
    sara.post("user/ticket/withdraw", wish("USDT")).await.assert_status(422);
    settings::set("withdraw_close_enable", "0").await?;
    // An open ticket about something else is not in the way.
    let answer = sara.post("user/ticket/withdraw", wish("USDT")).await;
    answer.assert_ok();
    assert_eq!(answer.json(), json!({ "data": true }));
    let list = sara.read("user/ticket/fetch").await;
    assert_eq!(column(&list, "level"), [json!(2), json!(1)]);
    let asked = sara.read(&format!("user/ticket/fetch?id={}", list[0]["id"])).await;
    let text = asked["message"][0]["message"].as_str().unwrap();
    assert!(text.contains("USDT") && text.contains("6037991122334455"), "{text}");
    Ok(())
}

#[laravel::test]
async fn a_reseller_answers_its_own_customers(app: Application) -> laravel::Result<()> {
    let admin = Visitor::admin(&app).await?;
    let reseller = Visitor::new(&app, "reseller").await?;
    let mut profile = reseller.profile().await?;
    update!(profile { is_staff: true }).await?;
    let sara = Visitor::new(&app, "sara").await?;
    let mut profile = sara.profile().await?;
    update!(profile {
        invite_user_id: reseller.user.id as i64
    })
    .await?;
    let omid = Visitor::new(&app, "omid").await?;
    let own = sara.opens_a_ticket("اتصال").await?;
    let foreign = omid.opens_a_ticket("پرداخت").await?;

    let list = reseller.get("staff/ticket/fetch").await.json();
    assert_eq!(
        (column(&list["data"], "id"), &list["total"]),
        (vec![json!(own)], &json!(1))
    );
    reseller
        .get(&format!("staff/ticket/fetch?id={foreign}"))
        .await
        .assert_status(404);
    for path in ["reply", "close"] {
        reseller
            .post(
                &format!("staff/ticket/{path}"),
                json!({ "id": foreign, "message": "پاسخ" }),
            )
            .await
            .assert_status(404);
    }
    reseller
        .post("staff/ticket/reply", json!({ "id": own, "message": "پاسخ" }))
        .await
        .assert_ok();
    let conversation = reseller.read(&format!("staff/ticket/fetch?id={own}")).await;
    assert_eq!(column(&conversation["message"], "is_me"), [json!(false), json!(true)]);
    reseller
        .post("staff/ticket/close", json!({ "id": own }))
        .await
        .assert_ok();
    assert_eq!(
        column(&admin.read("staff/ticket/fetch?status=0").await, "id"),
        [json!(foreign)]
    );
    Ok(())
}

#[laravel::test]
async fn administrators_read_who_asks_and_from_where(app: Application) -> laravel::Result<()> {
    let admin = Visitor::admin(&app).await?;
    let mut profile = admin.profile().await?;
    update!(profile { telegram_id: 700_i64 }).await?;
    settings::set("telegram_bot_enable", "1").await?;
    settings::set("telegram_bot_token", "1:t").await?;
    let sara = Visitor::new(&app, "sara").await?;
    sara.subscribes(0).await?;
    let web = client::fake()
        .with(
            "api.telegram.org/*",
            json!({ "ok": true, "result": { "message_id": 1 } }),
        )
        .with(
            "ip-api.com/*",
            json!({ "status": "success", "city": "Tehran", "country": "Iran" }),
        );
    // Only the last address was written by a proxy of ours.
    app.post("/api/v1/user/ticket/save")
        .header("Authorization", &sara.jwt)
        .header("X-Forwarded-For", "198.51.100.1, 203.0.113.7")
        .header("X-Real-IP", "198.51.100.2")
        .json(json!({ "subject": "اتصال", "level": 2, "message": "وصل نمی‌شود" }))
        .await
        .assert_ok();
    web.assert_sent(|request| request.url().contains("ip-api.com/json/203.0.113.7"));
    web.assert_sent(|request| {
        let text = request.data()["text"].as_str().unwrap_or_default().to_owned();
        request.data()["chat_id"] == 700
            && [
                "sara@example.com",
                "203.0.113.7",
                "Tehran، Iran",
                "طرح",
                "3.00 GB از 50.00 GB",
                "انقضا: ندارد",
                "🔴 بالا",
                "وصل نمی‌شود",
            ]
            .iter()
            .all(|part| text.contains(part))
    });
    // The same address is the session's when somebody signs in.
    let mut user = User::find_or_fail(sara.user.id).await?;
    let password = laravel::hash::make("Example-Secure-2026").await?;
    update!(user { password }).await?;
    app.post("/api/v1/passport/auth/login")
        .header("X-Forwarded-For", "198.51.100.1, 203.0.113.7")
        .json(json!({ "email": "sara@example.com", "password": "Example-Secure-2026" }))
        .await
        .assert_ok();
    let session = ApiSession::query().order_by(ApiSession::id.desc()).first().await?;
    assert_eq!(session.unwrap().ip, "203.0.113.7");
    Ok(())
}

#[laravel::test]
async fn only_subscribers_read_what_an_article_keeps_for_them(app: Application) -> laravel::Result<()> {
    let admin = Visitor::admin(&app).await?;
    let sara = Visitor::new(&app, "sara").await?;
    let omid = Visitor::new(&app, "omid").await?;
    let past = laravel::now().timestamp().as_second() - 60;
    sara.subscribes(0).await?;
    omid.subscribes(past).await?;
    settings::set("app_name", "نمونه").await?;
    let write = async |title: &str, category: &str, body: &str| -> laravel::Result<u64> {
        let answer = admin
            .post(
                "admin/knowledge/save",
                json!({ "title": title, "category": category, "language": "fa-IR", "body": body }),
            )
            .await;
        answer.assert_ok();
        Ok(answer.json()["article"]["id"].as_u64().unwrap())
    };
    let text = "به {{siteName}} خوش آمدید<!--access start-->: {{subscribeUrl}}<!--access end-->.";
    let phone = write("آیفون", "نصب", text).await?;
    let money = write("کارت به کارت", "پرداخت", "متن").await?;
    let computer = write("ویندوز", "نصب", "متن").await?;

    // Hidden until the administrator shows it, and hidden again by a second press.
    assert_eq!(sara.read("user/knowledge/fetch?language=fa-IR").await, json!([]));
    sara.get(&format!("user/knowledge/fetch?id={phone}"))
        .await
        .assert_status(404);
    for id in [phone, money, computer] {
        admin
            .post("admin/knowledge/show", json!({ "id": id }))
            .await
            .assert_ok();
    }
    admin
        .post(
            "admin/knowledge/sort",
            json!({ "knowledge_ids": [computer, money, phone] }),
        )
        .await
        .assert_ok();
    // Writing it anew changes neither its place nor that it is shown.
    admin
        .post(
            "admin/knowledge/save",
            json!({ "id": phone, "title": "آیفون", "category": "نصب", "language": "fa-IR", "body": text }),
        )
        .await
        .assert_ok();

    // The list has titles only. The categories come in the order of their first article.
    let list = sara.read("user/knowledge/fetch?language=fa-IR").await;
    assert_eq!(list.as_object().unwrap().keys().collect::<Vec<_>>(), ["نصب", "پرداخت"]);
    assert_eq!(column(&list["نصب"], "id"), [json!(computer), json!(phone)]);
    assert_eq!(list["نصب"][0].as_object().unwrap().len(), 4);
    assert_eq!(sara.read("user/knowledge/fetch?language=en-US").await, json!([]));
    assert_eq!(
        column(
            &sara.read("user/knowledge/fetch?language=fa-IR&keyword=خوش").await["نصب"],
            "id"
        ),
        [json!(phone)]
    );

    let key = auth_api::ensure_access_key(sara.user.id).await?;
    let link = subscription_links::url(&key).await?;
    let path = format!("user/knowledge/fetch?id={phone}");
    assert_eq!(
        sara.read(&path).await["body"],
        format!("به نمونه خوش آمدید<!--access start-->: {link}<!--access end-->.")
    );
    let body = omid.read(&path).await["body"].as_str().unwrap().to_owned();
    assert!(body.starts_with("به نمونه خوش آمدید<div"), "{body}");
    assert!(body.ends_with("</div>."), "{body}");
    // The other ways to the same text keep it as well.
    let tutorials = omid.read("user/tutorial/fetch?language=fa-IR").await.to_string();
    assert!(!tutorials.contains("token="), "{tutorials}");
    let account = app
        .get("/account")
        .acting_as(&omid.user)
        .header("X-Inertia", "true")
        .await;
    assert!(!account.text().contains("access start"));
    Ok(())
}

#[laravel::test]
async fn announcements_are_for_everybody_or_for_one(app: Application) -> laravel::Result<()> {
    let admin = Visitor::admin(&app).await?;
    let sara = Visitor::new(&app, "sara").await?;
    let omid = Visitor::new(&app, "omid").await?;
    for number in 1..=6 {
        create!(Notice {
            title: format!("اعلان {number}"),
            content: "متن",
            tags: r#"["مهم"]"#,
            show: number != 6,
            target_email: (number == 5).then(|| "sara@example.com".to_owned()),
        })
        .await?;
    }
    let page = sara.get("user/notice/fetch?current=1&pageSize=2").await.json();
    assert_eq!(column(&page["data"], "id"), [json!(5), json!(4)]);
    assert_eq!(page["total"], 5);
    assert_eq!(page["data"][0]["tags"], json!(["مهم"]));
    assert_eq!(omid.get("user/notice/fetch").await.json()["total"], 4);
    sara.get("user/notice/fetch?id=5").await.assert_ok();
    omid.get("user/notice/fetch?id=5").await.assert_status(404);
    sara.get("user/notice/fetch?id=6").await.assert_status(404);

    // The form does not say whether an announcement is shown or whose it is: both stay.
    admin
        .post(
            "admin/notice/save",
            json!({ "id": 5, "title": "نو", "content": "متن نو" }),
        )
        .await
        .assert_ok();
    let notice = Notice::find_or_fail(5).await?;
    assert_eq!((notice.title.as_str(), notice.show), ("نو", true));
    assert_eq!(notice.target_email.as_deref(), Some("sara@example.com"));
    admin
        .post(
            "admin/notice/save",
            json!({ "title": "تازه", "content": "متن", "tags": ["الف"] }),
        )
        .await
        .assert_ok();
    assert!(!Notice::find_or_fail(7).await?.show);
    admin
        .post("admin/notice/save", json!({ "title": "تازه" }))
        .await
        .assert_status(422);
    assert_eq!(KnowledgeArticle::query().count().await?, 0);
    Ok(())
}
