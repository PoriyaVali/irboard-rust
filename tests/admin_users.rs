//! The administrator's user list, and the buttons beside it that act on whatever its filter leaves.

use app::{
    jobs::SendMailJob,
    models::{
        Administrator, ApiSession, Node, NodeAliveUser, Plan, PlanExtra, Posting, ReservedPlan, Subscription, User,
        UserProfile,
    },
    services::{auth_api, settings},
};
use axum::http::HeaderMap;
use laravel::{
    hash,
    model::{create, update},
    queue,
    testing::{TestResponse, prelude::*},
    time::ToSpan,
};
use serde_json::Value;

const GIGABYTE: i64 = 1_073_741_824;
const PASSWORD: &str = "Example-Secure-2026";

struct Panel {
    app: Application,
    admin: u64,
    jwt: String,
}

impl Panel {
    async fn new(app: Application) -> laravel::Result<Self> {
        let admin = customer("root@example.com").await?;
        create!(Administrator { user_id: admin }).await?;
        let jwt = session(admin).await?;
        Ok(Self { app, admin, jwt })
    }

    async fn get(&self, path: &str) -> TestResponse {
        self.app
            .get(format!("/api/v1/admin/{path}"))
            .header("Authorization", &self.jwt)
            .await
    }

    async fn post(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .post(format!("/api/v1/admin/{path}"))
            .header("Authorization", &self.jwt)
            .json(body)
            .await
    }

    /// The addresses on a page of the list, and how many the filter leaves in all.
    async fn list(&self, query: &str) -> (Vec<String>, u64) {
        let answer = self.get(&format!("user/fetch?{query}")).await;
        answer.assert_ok();
        let answer = answer.json();
        let emails = answer["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["email"].as_str().unwrap().split('@').next().unwrap().to_owned())
            .collect();
        (emails, answer["total"].as_u64().unwrap())
    }

    /// The same for one row of the filter, in alphabetical order.
    async fn matching(&self, key: &str, condition: &str, value: &str) -> String {
        let query = format!(
            "pageSize=100&sort=email&sort_type=ASC&filter[0][key]={key}&filter[0][condition]={}&filter[0][value]={}",
            encoded(condition),
            encoded(value),
        );
        self.list(&query).await.0.join(" ")
    }
}

fn encoded(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
}

async fn customer(email: &str) -> laravel::Result<u64> {
    let user = create!(User {
        name: email.split('@').next().unwrap(),
        email,
        password: hash::make(PASSWORD).await?,
    })
    .await?;
    auth_api::ensure_profile(user.id).await?;
    auth_api::ensure_access_key(user.id).await?;
    Ok(user.id)
}

async fn session(id: u64) -> laravel::Result<String> {
    let user = User::find_or_fail(id).await?;
    Ok(auth_api::issue_session(&user, &HeaderMap::new()).await?.0)
}

async fn profile(id: u64) -> laravel::Result<UserProfile> {
    UserProfile::first_where(UserProfile::user_id.eq(id))
        .await
        .map(Option::unwrap)
}

async fn plan(name: &str, group_id: i64) -> laravel::Result<Plan> {
    let plan = create!(Plan {
        name,
        quota_gib: 30_i64,
        months: 1_i32,
        price: 150_000_i64,
        enabled: true,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        content: "",
        sort: 0_i32,
        group_id,
        device_limit: 2_i32,
        carry_over_days: false,
        renew: true,
        show: true,
        month_price: 150_000_i64,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
    })
    .await?;
    Ok(plan)
}

async fn node(protocol: &str, plan_id: u64) -> laravel::Result<Node> {
    create!(Node {
        plan_id,
        protocol,
        name: "Node",
        host: "node.example.org",
        port: 443_i32,
        secret_hash: &uuid::Uuid::new_v4().to_string(),
        enabled: true,
        seen: 0_i64,
    })
    .await
}

async fn subscribe(id: u64, plan: &Plan, gigabytes: i64, used: i64, expires: i64) -> laravel::Result<Subscription> {
    create!(Subscription {
        user_id: id,
        plan_id: plan.id,
        expires,
        quota_bytes: gigabytes * GIGABYTE,
        used_bytes: used * GIGABYTE,
        uploaded: 0_i64,
    })
    .await
}

fn filter(key: &str, condition: &str, value: Value) -> Value {
    json!([{ "key": key, "condition": condition, "value": value }])
}

#[laravel::test]
async fn the_database_searches_sorts_and_counts(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let silver = plan("Silver", 7).await?;
    let gold = plan("Gold", 8).await?;
    let now = laravel::now().timestamp().as_second();
    let amir = customer("amir@example.com").await?;
    let babak = customer("babak@example.com").await?;
    let cyrus = customer("cyrus@other.example.org").await?;
    let dara = customer("dara_x@example.com").await?;
    subscribe(amir, &silver, 30, 10, now + 86_400).await?;
    subscribe(babak, &gold, 100, 99, now - 86_400).await?;
    subscribe(cyrus, &gold, 5, 0, 0).await?;
    for (id, amount) in [(amir, 9_000_i64), (amir, 1_000), (babak, 200), (cyrus, -50)] {
        create!(Posting {
            user_id: id,
            amount,
            reference: &format!("test:{id}:{amount}"),
        })
        .await?;
    }
    let mut row = profile(babak).await?;
    update!(row {
        invite_user_id: amir as i64,
        remarks: "مشتری VIP",
        telegram_id: 4_242_i64
    })
    .await?;
    let mut row = profile(dara).await?;
    update!(row {
        invite_user_id: amir as i64,
        banned: true,
        device_limit: 3_i32
    })
    .await?;

    // Text: capitals do not matter, and a name's own signs are not wildcards.
    assert_eq!(
        panel.matching("email", "تقریبی", "EXAMPLE.com").await,
        "amir babak dara_x root"
    );
    assert_eq!(panel.matching("email", "模糊", "a_x").await, "dara_x");
    assert_eq!(panel.matching("email", "تقریبی", "a_a").await, "");
    assert_eq!(panel.matching("email", "تقریبی", "%").await, "");
    assert_eq!(panel.matching("email", "like", "%.org").await, "cyrus");
    assert_eq!(panel.matching("email", "=", "Amir@Example.com").await, "amir");
    assert_eq!(panel.matching("remarks", "تقریبی", "vip").await, "babak");
    // Numbers, gigabytes, and what is not there.
    assert_eq!(panel.matching("id", "=", &babak.to_string()).await, "babak");
    assert_eq!(panel.matching("transfer_enable", ">=", "30").await, "amir babak");
    assert_eq!(panel.matching("d", ">", "9.5").await, "amir babak");
    assert_eq!(
        panel.matching("plan_id", "=", &gold.id.to_string()).await,
        "babak cyrus"
    );
    assert_eq!(panel.matching("plan_id", "=", "null").await, "dara_x root");
    assert_eq!(panel.matching("plan_id", "!=", "null").await, "amir babak cyrus");
    // An account without an end never ends, one without a subscription has ended.
    assert_eq!(
        panel.matching("expired_at", "<", &now.to_string()).await,
        "babak dara_x root"
    );
    assert_eq!(panel.matching("expired_at", ">=", &now.to_string()).await, "amir");
    assert_eq!(panel.matching("expired_at", "=", "null").await, "cyrus");
    assert_eq!(panel.matching("banned", "=", "1").await, "dara_x");
    assert_eq!(panel.matching("balance", ">", "100").await, "amir babak");
    assert_eq!(panel.matching("telegram_id", "=", "4242").await, "babak");
    assert_eq!(panel.matching("is_admin", "=", "1").await, "root");
    // Whom an address has invited.
    assert_eq!(
        panel.matching("invite_by_email", "=", "amir@example.com").await,
        "babak dara_x"
    );
    assert_eq!(panel.matching("invite_by_email", "تقریبی", "nobody").await, "");
    assert_eq!(
        panel.matching("invite_user_id", "=", &amir.to_string()).await,
        "babak dara_x"
    );

    // All rows of a filter together.
    let (found, total) = panel
        .list(&format!(
            "filter[0][key]=email&filter[0][condition]={}&filter[0][value]=example.com\
             &filter[1][key]=balance&filter[1][condition]=%3E&filter[1][value]=500",
            encoded("تقریبی")
        ))
        .await;
    assert_eq!((found.join(" ").as_str(), total), ("amir", 1));

    // Sorting, by numbers that are in another table too.
    let (found, _) = panel.list("sort=balance&sort_type=DESC").await;
    assert_eq!(found[..2], ["amir", "babak"]);
    assert_eq!(found.last().unwrap(), "cyrus");
    let (found, _) = panel.list("sort=total_used&sort_type=DESC").await;
    assert_eq!(found[..2], ["babak", "amir"]);
    // What nobody can sort by is the order of registration, the newest first.
    let (found, total) = panel.list("sort=password&sort_type=DESC").await;
    assert_eq!((found[0].as_str(), total), ("dara_x", 5));

    // The row itself: PHP's columns and PHP's numbers.
    let answer = panel
        .get(&format!(
            "user/fetch?filter[0][key]=id&filter[0][condition]==&filter[0][value]={amir}"
        ))
        .await
        .json();
    let row = &answer["data"][0];
    assert_eq!(row["balance"], 10_000);
    assert_eq!(row["transfer_enable"], 30 * GIGABYTE);
    assert_eq!(row["total_used"], 10 * GIGABYTE);
    assert_eq!(row["d"], 10 * GIGABYTE);
    assert_eq!(row["expired_at"], now + 86_400);
    assert_eq!(row["plan_name"], "Silver");
    assert_eq!(row["group_id"], 7);
    assert_eq!(
        (&row["banned"], &row["is_admin"], &row["is_staff"]),
        (&json!(0), &json!(0), &json!(0))
    );
    assert_eq!(row["device_limit"], Value::Null);
    assert!(row["created_at"].is_i64());
    assert!(
        row["subscribe_url"]
            .as_str()
            .unwrap()
            .contains("/api/v1/client/subscribe?token=")
    );
    assert!(row.get("password").is_none());
    Ok(())
}

#[laravel::test]
async fn a_row_of_the_filter_nobody_understands_is_refused(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let amir = customer("amir@example.com").await?;
    for (key, condition, value) in [
        ("", "=", "1"),
        ("password", "=", "1"),
        ("email;drop table users", "=", "1"),
        ("email", "", "amir"),
        ("email", "or 1=1 --", "amir"),
        ("email", "=", ""),
        ("id", "=", "amir"),
        ("expired_at", ">", "null"),
        ("transfer_enable", "تقریبی", "3"),
    ] {
        let rows = filter(key, condition, json!(value));
        let refusal = panel.post("user/ban", json!({ "filter": rows })).await;
        assert_eq!(
            refusal.status(),
            422,
            "ban {key} {condition} {value}: {}",
            refusal.text()
        );
        for path in ["user/allDel", "user/dumpCSV"] {
            let refusal = panel.post(path, json!({ "filter": rows })).await;
            assert_eq!(refusal.status(), 422, "{path} {key} {condition} {value}");
        }
        let letter = json!({ "filter": rows, "subject": "سلام", "content": "متن" });
        assert_eq!(panel.post("user/sendMail", letter).await.status(), 422);
    }
    let refusal = panel
        .get("user/fetch?filter[0][key]=password&filter[0][condition]==&filter[0][value]=1")
        .await;
    assert_eq!(refusal.status(), 422);
    // Without any filter these would be about everybody.
    for body in [
        json!({}),
        json!({ "filter": [] }),
        json!({ "filter": null }),
        json!({ "filter": "" }),
    ] {
        assert_eq!(panel.post("user/ban", body.clone()).await.status(), 422, "ban {body}");
        assert_eq!(
            panel.post("user/allDel", body.clone()).await.status(),
            422,
            "allDel {body}"
        );
    }
    assert!(!profile(amir).await?.banned);
    assert!(User::find(amir).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn pages_hold_every_account_once(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    for number in 0..24 {
        customer(&format!("u{number:02}@example.com")).await?;
    }
    // Most were made in the same second, so only their number tells them apart.
    let mut seen = Vec::new();
    for page in 1..=3 {
        let (found, total) = panel
            .list(&format!("current={page}&pageSize=10&sort=created_at&sort_type=ASC"))
            .await;
        assert_eq!(total, 25);
        assert_eq!(found.len(), if page == 3 { 5 } else { 10 });
        seen.extend(found);
    }
    let whole = seen.len();
    seen.sort();
    seen.dedup();
    assert_eq!((whole, seen.len()), (25, 25));
    // Never less than ten rows, as in PHP; a page after the last one is empty.
    assert_eq!(panel.list("pageSize=1").await.0.len(), 10);
    assert_eq!(panel.list("current=99").await, (vec![], 25));
    Ok(())
}

#[laravel::test]
async fn one_account_shows_its_inviter_devices_and_waiting_plans(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let silver = plan("Silver", 7).await?;
    let inviter = customer("inviter@example.com").await?;
    let amir = customer("amir@example.com").await?;
    let mut row = profile(amir).await?;
    update!(row {
        invite_user_id: inviter as i64
    })
    .await?;
    for (period, status) in [("month_price", 0_i32), ("year_price", 0), ("quarter_price", 2)] {
        create!(ReservedPlan {
            user_id: amir,
            plan_id: silver.id as i64,
            period,
            quota_bytes: GIGABYTE,
            duration_days: 31_i32,
            status,
        })
        .await?;
    }
    let node = node("vless", silver.id).await?;
    let now = laravel::now().timestamp().as_second();
    create!(NodeAliveUser {
        node_id: node.id,
        user_id: amir,
        ips_json: r#"["192.0.2.7","192.0.2.8"]"#,
        alive_count: 2_i32,
        updated_at_ts: now,
    })
    .await?;

    let answer = panel.get(&format!("user/getUserInfoById?id={amir}")).await;
    answer.assert_ok();
    let data = &answer.json()["data"];
    assert_eq!(
        data["invite_user"],
        json!({ "id": inviter, "email": "inviter@example.com" })
    );
    assert_eq!(data["alive_ip"], 2);
    assert_eq!(data["ips"], format!("192.0.2.7_vless{0}, 192.0.2.8_vless{0}", node.id));
    let waiting = data["reserved_plans"].as_array().unwrap();
    let periods: Vec<&str> = waiting.iter().map(|plan| plan["period"].as_str().unwrap()).collect();
    assert_eq!(periods, ["month_price", "year_price"]);
    assert_eq!(waiting[0]["plan"], json!({ "id": silver.id, "name": "Silver" }));
    assert!((waiting[0]["created_at"].as_i64().unwrap() - now).abs() < 60);

    // Only one that still waits can be taken out of the queue.
    let first = waiting[0]["id"].as_u64().unwrap();
    panel
        .post("user/deleteReservedPlan", json!({ "id": first }))
        .await
        .assert_ok();
    let again = panel.post("user/deleteReservedPlan", json!({ "id": first })).await;
    assert_eq!(again.status(), 422);
    assert_eq!(
        panel
            .post("user/deleteReservedPlan", json!({ "id": 999 }))
            .await
            .status(),
        404
    );
    assert_eq!(ReservedPlan::query().count().await?, 3);

    assert_eq!(panel.get("user/getUserInfoById").await.status(), 422);
    assert_eq!(panel.get("user/getUserInfoById?id=99999").await.status(), 404);
    Ok(())
}

#[laravel::test]
async fn an_edit_changes_what_the_form_names_and_nothing_else(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let silver = plan("Silver", 7).await?;
    let gold = plan("Gold", 8).await?;
    let inviter = customer("inviter@example.com").await?;
    let amir = customer("amir@example.com").await?;
    let now = laravel::now().timestamp().as_second();
    subscribe(amir, &silver, 30, 10, now + 86_400).await?;
    let mut row = profile(amir).await?;
    update!(row {
        remarks: "قدیمی",
        discount: 10_i32,
        invite_user_id: inviter as i64,
        group_id: 7_i64
    })
    .await?;
    let jwt = session(amir).await?;
    let signed_in = async || {
        let answer = panel.app.get("/api/v1/user/info").header("Authorization", &jwt).await;
        answer.status() == 200
    };

    // One field: the rest stays, and nobody has to sign in again for a note.
    panel
        .post("user/update", json!({ "id": amir, "remarks": "تازه" }))
        .await
        .assert_ok();
    let row = profile(amir).await?;
    assert_eq!((row.remarks.as_str(), row.discount), ("تازه", 10));
    assert_eq!((row.invite_user_id, row.group_id), (Some(inviter as i64), Some(7)));
    let sub = Subscription::first_where(Subscription::user_id.eq(amir))
        .await?
        .unwrap();
    assert_eq!(
        (sub.expires, sub.quota_bytes, sub.used_bytes),
        (now + 86_400, 30 * GIGABYTE, 10 * GIGABYTE)
    );
    assert!(signed_in().await);

    // An address nobody has leaves the inviter; an empty one removes it.
    panel
        .post(
            "user/update",
            json!({ "id": amir, "invite_user_email": "nobody@example.com" }),
        )
        .await
        .assert_ok();
    assert_eq!(profile(amir).await?.invite_user_id, Some(inviter as i64));
    panel
        .post("user/update", json!({ "id": amir, "invite_user_email": null }))
        .await
        .assert_ok();
    assert_eq!(profile(amir).await?.invite_user_id, None);

    // A group of its own, and the plan's group with a plan.
    panel
        .post("user/update", json!({ "id": amir, "group_id": 9 }))
        .await
        .assert_ok();
    assert_eq!(profile(amir).await?.group_id, Some(9));
    panel
        .post(
            "user/update",
            json!({ "id": amir, "plan_id": gold.id, "group_id": 9, "expired_at": null }),
        )
        .await
        .assert_ok();
    assert_eq!(profile(amir).await?.group_id, Some(8));
    let sub = Subscription::first_where(Subscription::user_id.eq(amir))
        .await?
        .unwrap();
    assert_eq!((sub.plan_id, sub.expires), (gold.id, 0));
    assert!(signed_in().await);

    // What cannot be right is refused, and then nothing of the form is saved.
    for wrong in [
        json!({ "email": "no address" }),
        json!({ "email": "inviter@example.com" }),
        json!({ "password": "short" }),
        json!({ "discount": 101 }),
        json!({ "commission_rate": -1 }),
        json!({ "device_limit": "many" }),
        json!({ "plan_id": 999 }),
    ] {
        let mut body = wrong.clone();
        body["id"] = json!(amir);
        body["remarks"] = json!("نباید بماند");
        let refusal = panel.post("user/update", body).await;
        assert!(refusal.status().is_client_error(), "{wrong}: {}", refusal.status());
        assert_eq!(profile(amir).await?.remarks, "تازه", "{wrong}");
    }
    assert_eq!(panel.post("user/update", json!({ "id": 999 })).await.status(), 404);
    assert!(signed_in().await);

    // A new password signs out every device.
    panel
        .post("user/update", json!({ "id": amir, "password": "Another-Secure-2026" }))
        .await
        .assert_ok();
    assert!(!signed_in().await);
    let sign_in = panel
        .app
        .post("/api/v1/passport/auth/login")
        .json(json!({ "email": "amir@example.com", "password": "Another-Secure-2026" }))
        .await;
    sign_in.assert_ok();

    // Nobody takes their own rights away by mistake.
    let own = json!({ "id": panel.admin, "banned": 1 });
    assert_eq!(panel.post("user/update", own).await.status(), 422);
    let own = json!({ "id": panel.admin, "is_admin": 0 });
    assert_eq!(panel.post("user/update", own).await.status(), 422);
    assert!(Administrator::check(panel.admin).await?);
    Ok(())
}

#[laravel::test]
async fn accounts_are_made_as_the_form_says(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let silver = plan("Silver", 7).await?;
    let now = laravel::now().timestamp().as_second();
    let sign_in = async |email: &str, password: &str| {
        let answer = panel
            .app
            .post("/api/v1/passport/auth/login")
            .json(json!({ "email": email, "password": password }))
            .await;
        answer.status() == 200
    };

    // One, by name. Its password is its address, as the form says.
    let one = json!({ "email_prefix": "Amir", "email_suffix": "example.com", "plan_id": silver.id });
    let made = panel.post("user/generate", one.clone()).await;
    made.assert_ok();
    assert_eq!(made.json()["data"], true);
    let amir = User::first_where(User::email.eq("amir@example.com")).await?.unwrap();
    let sub = Subscription::first_where(Subscription::user_id.eq(amir.id))
        .await?
        .unwrap();
    assert_eq!((sub.expires, sub.quota_bytes), (0, 30 * GIGABYTE));
    assert_eq!(profile(amir.id).await?.group_id, Some(7));
    assert!(sign_in("amir@example.com", "amir@example.com").await);
    let twice = panel.post("user/generate", one).await;
    assert_eq!(twice.status(), 422);
    assert!(twice.text().contains("از قبل در سیستم وجود دارد"));

    // Many: the file is the only place that names them.
    let many = json!({
        "email_suffix": "example.org",
        "generate_count": 12,
        "plan_id": silver.id,
        "expired_at": now + 86_400,
        "transfer_enable": 5,
        "password": PASSWORD,
    });
    let file = panel.post("user/generate", many).await;
    file.assert_ok();
    assert!(file.header("content-type").unwrap().starts_with("text/csv"));
    let text = file.text();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').trim_end().split("\r\n").collect();
    assert_eq!(lines[0], "نام کاربری,رمز عبور,زمان انقضا,UUID,زمان ساخت,آدرس اشتراک");
    assert_eq!(lines.len(), 13);
    for line in &lines[1..] {
        let cells: Vec<&str> = line.split(',').collect();
        assert_eq!((cells.len(), cells[1]), (6, PASSWORD), "{line}");
        let user = User::first_where(User::email.eq(cells[0])).await?.unwrap();
        let sub = Subscription::first_where(Subscription::user_id.eq(user.id))
            .await?
            .unwrap();
        assert_eq!((sub.expires, sub.quota_bytes), (now + 86_400, 5 * GIGABYTE));
    }
    let first = lines[1].split(',').next().unwrap();
    assert!(sign_in(first, PASSWORD).await);

    for wrong in [
        json!({ "email_prefix": "babak" }),
        json!({ "email_suffix": "example.com" }),
        json!({ "email_suffix": "example.com", "generate_count": 501 }),
        json!({ "email_suffix": "example.com", "generate_count": "many" }),
        json!({ "email_prefix": "ba bak", "email_suffix": "example.com" }),
        json!({ "email_prefix": "babak", "email_suffix": "example.com", "expired_at": "soon" }),
        json!({ "email_prefix": "babak", "email_suffix": "example.com", "transfer_enable": "much" }),
    ] {
        let refusal = panel.post("user/generate", wrong.clone()).await;
        assert_eq!(refusal.status(), 422, "{wrong}");
    }
    let unknown = json!({ "email_prefix": "babak", "email_suffix": "example.com", "plan_id": 999 });
    assert_eq!(panel.post("user/generate", unknown).await.status(), 404);
    assert_eq!(User::query().count().await?, 14);
    Ok(())
}

#[laravel::test]
async fn blocking_by_filter_spares_administrators_and_signs_the_others_out(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let second = customer("second@example.com").await?;
    create!(Administrator { user_id: second }).await?;
    let amir = customer("amir@example.com").await?;
    let other = customer("other@example.org").await?;
    // An account from before profiles were made with the account.
    let bare = create!(User {
        name: "bare",
        email: "bare@example.com",
        password: hash::make(PASSWORD).await?,
    })
    .await?;
    let (jwt, stays) = (session(amir).await?, session(other).await?);

    let rows = filter("email", "تقریبی", json!("@example.com"));
    let answer = panel.post("user/ban", json!({ "filter": rows })).await;
    answer.assert_ok();
    assert_eq!(answer.json(), json!({ "data": true, "count": 2 }));
    let mut blocked: Vec<u64> = UserProfile::query()
        .filter(UserProfile::banned.eq(true))
        .pluck(UserProfile::user_id)
        .await?;
    blocked.sort_unstable();
    assert_eq!(blocked, [amir, bare.id]);
    let open: Vec<u64> = ApiSession::query()
        .filter(ApiSession::revoked_at.is_null())
        .pluck(ApiSession::user_id)
        .await?;
    assert!(!open.contains(&amir) && open.contains(&other) && open.contains(&panel.admin));
    for (jwt, status) in [(&jwt, 403), (&stays, 200)] {
        let answer = panel.app.get("/api/v1/user/info").header("Authorization", jwt).await;
        assert_eq!(answer.status(), status);
    }

    // One account: the switch in its row.
    panel.post("user/ban", json!({ "id": amir })).await.assert_ok();
    assert!(!profile(amir).await?.banned);
    assert_eq!(panel.post("user/ban", json!({ "id": panel.admin })).await.status(), 422);

    // The administrator is not even deleted by a filter about nobody else.
    let rows = filter("email", "=", json!("second@example.com"));
    let answer = panel.post("user/allDel", json!({ "filter": rows })).await;
    answer.assert_ok();
    assert_eq!(answer.json()["data"], 0);
    let rows = filter("banned", "=", json!(1));
    let answer = panel.post("user/allDel", json!({ "filter": rows })).await;
    assert_eq!(answer.json()["data"], 1);
    assert!(User::find(bare.id).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn the_file_has_what_the_list_shows(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let silver = plan("Silver, large", 7).await?;
    let amir = customer("amir@example.com").await?;
    // 2026-12-31 08:18:34 UTC
    subscribe(amir, &silver, 30, 10, 1_798_705_114).await?;
    create!(Posting {
        user_id: amir,
        amount: 2_500_i64,
        reference: "test:1",
    })
    .await?;
    // Whoever registers such an address runs nothing in the administrator's spreadsheet.
    customer("=cmd|'/c calc'!a1@example.com").await?;

    let file = panel.post("user/dumpCSV", json!({ "filter": [] })).await;
    file.assert_ok();
    assert!(file.header("content-type").unwrap().starts_with("text/csv"));
    let text = file.text();
    assert!(text.starts_with('\u{feff}'));
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').trim_end().split("\r\n").collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(
        lines[0],
        "ایمیل,موجودی,پورسانت معرفی,کل ترافیک,محدودیت دستگاه,ترافیک باقی‌مانده,زمان انقضای بسته,پلن اشتراک,آدرس اشتراک"
    );
    assert!(
        lines[2].starts_with("amir@example.com,2500,0,30,,20,2026-12-31 11:48:34,\"Silver, large\",http"),
        "{}",
        lines[2]
    );
    assert!(lines[3].starts_with("'=cmd|"), "{}", lines[3]);

    let rows = filter("email", "تقریبی", json!("amir"));
    let file = panel.post("user/dumpCSV", json!({ "filter": rows })).await;
    assert_eq!(file.text().trim_end().split("\r\n").count(), 2);
    Ok(())
}

/// Everybody a letter has been queued for, once `wanted` have been.
async fn recipients(mail: &queue::QueueFake, wanted: usize) -> Vec<String> {
    for _ in 0..200 {
        if mail.pushed::<SendMailJob>().len() >= wanted {
            break;
        }
        laravel::task::sleep(10.milliseconds()).await;
    }
    let mut emails: Vec<String> = mail
        .pushed::<SendMailJob>()
        .iter()
        .map(|job| job.email.split('@').next().unwrap().to_owned())
        .collect();
    emails.sort();
    emails
}

#[laravel::test]
async fn letters_go_to_whom_the_filter_leaves(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let reseller = customer("reseller@example.com").await?;
    let mut row = profile(reseller).await?;
    update!(row { is_staff: true }).await?;
    let amir = customer("amir@example.com").await?;
    let mut row = profile(amir).await?;
    update!(row {
        invite_user_id: reseller as i64
    })
    .await?;
    customer("babak@example.com").await?;
    let letter = |filter: Value| json!({ "filter": filter, "subject": "قطعی", "content": "امشب" });

    {
        let mail = queue::fake();
        let answer = panel
            .post("user/sendMail", letter(filter("email", "تقریبی", json!("bab"))))
            .await;
        assert_eq!(answer.json(), json!({ "data": true, "count": 1 }));
        assert_eq!(recipients(&mail, 1).await, ["babak"]);
    }
    {
        // The page sends an empty filter for everybody.
        let mail = queue::fake();
        panel.post("user/sendMail", letter(json!([]))).await.assert_ok();
        assert_eq!(recipients(&mail, 4).await, ["amir", "babak", "reseller", "root"]);
    }
    {
        // A reseller writes to its own customers only, with or without a filter.
        let mail = queue::fake();
        let jwt = session(reseller).await?;
        for rows in [json!([]), filter("email", "تقریبی", json!("@example.com"))] {
            let answer = panel
                .app
                .post("/api/v1/staff/user/sendMail")
                .header("Authorization", &jwt)
                .json(letter(rows))
                .await;
            assert_eq!(answer.json(), json!({ "data": true, "count": 1 }));
        }
        assert_eq!(recipients(&mail, 2).await, ["amir", "amir"]);
        // The same for blocking.
        let rows = filter("email", "تقریبی", json!("@example.com"));
        let answer = panel
            .app
            .post("/api/v1/staff/user/ban")
            .header("Authorization", &jwt)
            .json(json!({ "filter": rows }))
            .await;
        assert_eq!(answer.json(), json!({ "data": true, "count": 1 }));
        assert!(profile(amir).await?.banned);
        assert_eq!(
            UserProfile::query()
                .filter(UserProfile::banned.eq(true))
                .count()
                .await?,
            1
        );
    }
    for wrong in [
        json!({ "filter": [], "subject": "قطعی" }),
        json!({ "filter": [], "content": "امشب" }),
    ] {
        assert_eq!(panel.post("user/sendMail", wrong).await.status(), 422);
    }
    Ok(())
}

#[laravel::test]
async fn a_blocked_account_is_signed_out_of_the_website_and_stays_out(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let amir = customer("amir@example.com").await?;
    let form = [("email", "amir@example.com"), ("password", PASSWORD)];
    let browser = panel.app.post("/login").form(form).await;
    browser.assert_redirect_to("/dashboard").assert_authenticated();
    let dashboard = async || panel.app.get("/dashboard").with_cookies_from(&browser).await;
    dashboard().await.assert_ok();

    panel
        .post("user/ban", json!({ "id": amir, "banned": 1 }))
        .await
        .assert_ok();
    dashboard().await.assert_redirect_to("/");
    let refused = panel.app.post("/login").form(form).await;
    refused.assert_guest();
    refused.assert_invalid_messages(&[("email", "حساب کاربری شما مسدود شده است")]);
    // Whoever does not know the password learns nothing about the account.
    let wrong = panel
        .app
        .post("/login")
        .form([("email", "amir@example.com"), ("password", "wrong")])
        .await;
    wrong.assert_guest();
    wrong.assert_invalid_messages(&[("email", "ایمیل یا رمز عبور اشتباه است")]);

    panel
        .post("user/ban", json!({ "id": amir, "banned": 0 }))
        .await
        .assert_ok();
    panel.app.post("/login").form(form).await.assert_authenticated();
    Ok(())
}

#[laravel::test]
async fn devices_that_stopped_reporting_are_not_online(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let amir = customer("amir@example.com").await?;
    settings::set("server_push_interval", "60").await?;
    let now = laravel::now().timestamp().as_second();
    let silver = plan("Silver", 7).await?;
    for (number, seen) in [(1, now), (2, now - 90), (3, now - 500)] {
        let node = node("trojan", silver.id).await?;
        create!(NodeAliveUser {
            node_id: node.id,
            user_id: amir,
            ips_json: &format!(r#"["192.0.2.{number}"]"#),
            alive_count: 1_i32,
            updated_at_ts: seen,
        })
        .await?;
    }
    let row = panel.get(&format!("user/getUserInfoById?id={amir}")).await.json();
    assert_eq!(row["data"]["alive_ip"], 2);
    Ok(())
}
