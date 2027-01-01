//! The administrator's list of orders: the database searches all of them, and a row reads like PHP's.

use app::{
    models::{Administrator, CommissionLog, Order, OrderExtra, Plan, User},
    services::auth_api,
};
use axum::http::HeaderMap;
use laravel::{
    db,
    hash::PasswordHash,
    model::create,
    testing::{TestResponse, prelude::*},
};
use serde_json::Value;

/// Nobody signs in with a password here.
const HASHED: &str = "$2y$04$KbQi1Wv2Yb1uYb1uYb1uYOe1yqUe1yqUe1yqUe1yqUe1yqUe1yqUe";

struct Panel {
    app: Application,
    jwt: String,
    plan: Plan,
}

/// An order with what the list shows of it.
struct Sold<'a> {
    user: u64,
    status: &'a str,
    period: &'a str,
    kind: i32,
    amount: i64,
    inviter: Option<i64>,
    commission: i64,
    product: Option<i64>,
}

impl Default for Sold<'_> {
    fn default() -> Self {
        Self {
            user: 0,
            status: "paid",
            period: "month_price",
            kind: 1,
            amount: 150_000,
            inviter: None,
            commission: 0,
            product: None,
        }
    }
}

impl Panel {
    async fn new(app: Application) -> laravel::Result<Self> {
        let admin = customer("root@example.com").await?;
        create!(Administrator { user_id: admin }).await?;
        let user = User::find_or_fail(admin).await?;
        let plan = create!(Plan {
            name: "Silver",
            quota_gib: 30_i64,
            months: 1_i32,
            price: 150_000_i64,
            enabled: true,
        })
        .await?;
        Ok(Self {
            app,
            jwt: auth_api::issue_session(&user, &HeaderMap::new()).await?.0,
            plan,
        })
    }

    async fn get(&self, query: &str) -> TestResponse {
        self.app
            .get(format!("/api/v1/admin/order/fetch?{query}"))
            .header("Authorization", &self.jwt)
            .await
    }

    async fn post(&self, path: &str, body: Value) -> TestResponse {
        self.app
            .post(format!("/api/v1/admin/order/{path}"))
            .header("Authorization", &self.jwt)
            .json(body)
            .await
    }

    /// The numbers of the orders on a page, and how many there are in all.
    async fn list(&self, query: &str) -> (Vec<u64>, u64) {
        let answer = self.get(query).await;
        answer.assert_ok();
        let answer = answer.json();
        let ids = answer["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_u64().unwrap())
            .collect();
        (ids, answer["total"].as_u64().unwrap())
    }

    async fn matching(&self, key: &str, condition: &str, value: &str) -> Vec<u64> {
        let encoded =
            |text: &str| percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string();
        let query = format!(
            "filter[0][key]={key}&filter[0][condition]={}&filter[0][value]={}",
            encoded(condition),
            encoded(value)
        );
        self.list(&query).await.0
    }

    async fn sell(&self, sold: Sold<'_>) -> laravel::Result<Order> {
        let order = create!(Order {
            user_id: sold.user,
            plan_id: self.plan.id,
            name: if sold.product.is_some() { "Spotify" } else { "Silver" },
            amount: sold.amount,
            status: sold.status,
        })
        .await?;
        create!(OrderExtra {
            order_id: order.id,
            trade_no: &format!("T2026{:05}", order.id),
            period: sold.period,
            order_type: sold.kind,
            discount_amount: 0_i64,
            balance_amount: 0_i64,
            surplus_amount: 0_i64,
            refund_amount: 0_i64,
            loyalty_points: 0_i64,
            loyalty_amount: 0_i64,
            is_gift: false,
            product_id: sold.product,
            exchange_rate: 0_i64,
            source: "web",
            invite_user_id: sold.inviter,
            commission_status: 0_i32,
            commission_balance: sold.commission,
        })
        .await?;
        Ok(order)
    }
}

async fn customer(email: &str) -> laravel::Result<u64> {
    let user = create!(User {
        name: email,
        email,
        password: PasswordHash::from(HASHED),
    })
    .await?;
    auth_api::ensure_profile(user.id).await?;
    Ok(user.id)
}

#[laravel::test]
async fn all_orders_are_searched(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let amir = customer("amir@example.com").await?;
    let babak = customer("babak@example.com").await?;
    let first = panel
        .sell(Sold {
            user: amir,
            ..Sold::default()
        })
        .await?;
    // More than were ever looked through before.
    for _ in 0..520 {
        panel
            .sell(Sold {
                user: babak,
                status: "cancelled",
                ..Sold::default()
            })
            .await?;
    }
    let pending = panel
        .sell(Sold {
            user: amir,
            status: "pending",
            ..Sold::default()
        })
        .await?;
    let inviter = Some(babak as i64);
    let earned = panel
        .sell(Sold {
            user: amir,
            status: "completed",
            inviter,
            commission: 15_000,
            ..Sold::default()
        })
        .await?;
    // Nothing is earned with an order nobody has paid, or without a percentage.
    panel
        .sell(Sold {
            user: babak,
            status: "pending",
            inviter,
            commission: 15_000,
            ..Sold::default()
        })
        .await?;
    panel
        .sell(Sold {
            user: amir,
            status: "discounted",
            inviter,
            ..Sold::default()
        })
        .await?;

    assert_eq!(panel.list("").await.1, 525);
    assert_eq!(panel.matching("email", "تقریبی", "amir").await.len(), 4);
    // PHP looks for part of an address whatever the condition says.
    assert_eq!(panel.matching("email", "=", "amir").await.len(), 4);
    assert_eq!(
        panel.matching("trade_no", "=", &format!("T2026{:05}", first.id)).await,
        [first.id]
    );
    assert_eq!(
        panel.matching("trade_no", "تقریبی", &format!("{:05}", first.id)).await,
        [first.id]
    );
    assert_eq!(panel.matching("status", "=", "0").await.len(), 2);
    assert_eq!(panel.matching("status", "=", "3").await, [earned.id, first.id]);
    assert_eq!(panel.matching("user_id", "=", &amir.to_string()).await.len(), 4);
    assert_eq!(panel.matching("commission_balance", ">", "0").await.len(), 2);
    assert_eq!(panel.list("is_commission=1").await, (vec![earned.id], 1));
    assert_eq!(panel.list("is_commission=0").await.1, 525);
    assert_eq!(panel.list("status=2").await.1, 520);
    assert_eq!(panel.list("search=amir&status=0").await, (vec![pending.id], 1));
    for (key, condition) in [("password", "="), ("", "="), ("status", "or"), ("status", "")] {
        let refusal = panel
            .get(&format!(
                "filter[0][key]={key}&filter[0][condition]={condition}&filter[0][value]=1"
            ))
            .await;
        assert_eq!(refusal.status(), 422, "{key} {condition}");
    }

    // Pages: each order once, the newest first, never less than ten.
    let (one, _) = panel.list("current=1&pageSize=300").await;
    let (two, _) = panel.list("current=2&pageSize=300").await;
    let all: Vec<u64> = one.into_iter().chain(two).collect();
    assert_eq!(all.len(), 525);
    assert!(all.windows(2).all(|pair| pair[0] > pair[1]));
    assert_eq!(panel.list("pageSize=3").await.0.len(), 10);
    Ok(())
}

#[laravel::test]
async fn a_row_says_what_was_sold(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let amir = customer("amir@example.com").await?;
    let inviter = customer("inviter@example.com").await?;
    let plan = panel
        .sell(Sold {
            user: amir,
            inviter: Some(inviter as i64),
            commission: 15_000,
            ..Sold::default()
        })
        .await?;
    let product = panel
        .sell(Sold {
            user: amir,
            period: "product",
            kind: 10,
            product: Some(5),
            ..Sold::default()
        })
        .await?;
    create!(CommissionLog {
        invite_user_id: inviter,
        user_id: amir,
        trade_no: &format!("T2026{:05}", plan.id),
        order_amount: 150_000_i64,
        get_amount: 15_000_i64,
        level: 1_i32,
    })
    .await?;

    let answer = panel.get("").await.json();
    let (sold, bought) = (&answer["data"][0], &answer["data"][1]);
    assert_eq!(sold["id"], product.id);
    assert_eq!(
        (&sold["plan_name"], &sold["is_product"]),
        (&json!("🛍 Spotify"), &json!(true))
    );
    assert_eq!(sold["plan_id"], 0);
    assert_eq!(bought["plan_name"], "Silver");
    assert_eq!((&bought["status"], &bought["type"]), (&json!(3), &json!(1)));
    assert_eq!(
        (&bought["total_amount"], &bought["email"]),
        (&json!(150_000), &json!("amir@example.com"))
    );
    assert_eq!(
        (&bought["commission_balance"], &bought["commission_status"]),
        (&json!(15_000), &json!(0))
    );
    assert!(bought["created_at"].is_i64());
    assert!(bought.get("is_product").is_none());

    // One order, as the page asks for it, and by its trade number.
    for body in [
        json!({ "id": plan.id }),
        json!({ "trade_no": format!("T2026{:05}", plan.id) }),
    ] {
        let detail = panel.post("detail", body).await;
        detail.assert_ok();
        let detail = detail.json();
        assert_eq!(detail["data"]["id"], plan.id);
        assert_eq!(detail["data"]["commission_log"][0]["get_amount"], 15_000);
    }
    assert_eq!(panel.post("detail", json!({ "id": 999 })).await.status(), 404);
    assert_eq!(panel.post("detail", json!({})).await.status(), 404);

    // The old plan of an order that replaced it is shown with it.
    let upgrade = panel
        .sell(Sold {
            user: amir,
            kind: 3,
            ..Sold::default()
        })
        .await?;
    let credited = format!("[{}]", plan.id);
    db::query!("UPDATE order_extras SET surplus_order_ids = {credited} WHERE order_id = {upgrade.id}")
        .update()
        .await?;
    let detail = panel.post("detail", json!({ "id": upgrade.id })).await.json();
    assert_eq!(detail["data"]["surplus_order_ids"], json!([plan.id]));
    assert_eq!(detail["data"]["surplus_orders"][0]["id"], plan.id);
    Ok(())
}
