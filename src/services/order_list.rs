//! The administrator's list of orders, PHP Irboard's rows of `v2_order`.

use crate::{
    models::{CommissionLog, Order, OrderExtra},
    services::{
        commerce,
        filters::{Column, Filter, Kind},
        order_view, plan_credit,
    },
};
use laravel::db::{self, Builder, Condition, col};
use serde_json::{Value, json};
use std::collections::HashMap;

/// `commerce::order_status_code` in the database.
const STATUS: &str = "CASE orders.status WHEN 'processing' THEN 1 WHEN 'cancelled' THEN 2 \
    WHEN 'paid' THEN 3 WHEN 'completed' THEN 3 WHEN 'discounted' THEN 4 WHEN 'refunded' THEN 4 ELSE 0 END";

const COLUMNS: [Column; 14] = [
    Column::new("id", Kind::Number, "orders.id"),
    Column::new("user_id", Kind::Number, "orders.user_id"),
    Column::new("plan_id", Kind::Number, "orders.plan_id"),
    Column::new("trade_no", Kind::Text, "order_extras.trade_no"),
    Column::new("callback_no", Kind::Text, "order_extras.callback_no"),
    Column::new("status", Kind::Number, STATUS),
    Column::new("type", Kind::Number, "coalesce(order_extras.order_type, 1)"),
    Column::new("period", Kind::Text, "order_extras.period"),
    Column::new("total_amount", Kind::Number, "orders.amount"),
    Column::new("invite_user_id", Kind::Number, "order_extras.invite_user_id"),
    Column::new(
        "commission_status",
        Kind::Number,
        "coalesce(order_extras.commission_status, 0)",
    ),
    Column::new(
        "commission_balance",
        Kind::Number,
        "coalesce(order_extras.commission_balance, 0)",
    ),
    Column::new("paid_at", Kind::Number, "order_extras.paid_at"),
    Column::new("created_at", Kind::Number, "unixepoch(orders.created_at)"),
];

/// Orders to look for. Nothing is read before one of the asking methods.
#[derive(Clone)]
pub struct Search {
    rows: Builder,
}

impl Search {
    pub fn everything() -> Self {
        Self {
            rows: db::table("orders")
                .left_join("order_extras", col("order_extras.order_id").eq(col("orders.id")))
                .left_join("users", col("users.id").eq(col("orders.user_id"))),
        }
    }

    /// Those that every filter lets through.
    pub fn filtered(filters: &[Filter]) -> laravel::Result<Self> {
        let mut found = Self::everything();
        for filter in filters {
            found = found.only(if filter.key == "email" {
                // Part of an address is enough, whatever the row says.
                let about = Filter {
                    condition: "تقریبی".to_owned(),
                    ..filter.clone()
                };
                about.compare(col("users.email"), Kind::Text)?
            } else {
                filter.apply(&COLUMNS)?
            });
        }
        Ok(found)
    }

    pub fn only(mut self, condition: impl Into<Condition>) -> Self {
        self.rows = self.rows.filter(condition.into());
        self
    }

    /// Those in one state, by its number or its name.
    pub fn in_state(self, status: &str) -> laravel::Result<Self> {
        if status.is_empty() {
            return Ok(self);
        }
        if status.parse::<i64>().is_err() {
            return Ok(self.only(col("orders.status").eq(status.to_ascii_lowercase())));
        }
        let state = Filter {
            key: "status".to_owned(),
            condition: "=".to_owned(),
            value: status.to_owned(),
        };
        Ok(self.only(state.apply(&COLUMNS)?))
    }

    /// Those with this text in the number, the name or the customer's address.
    pub fn containing(self, text: &str) -> Self {
        if text.is_empty() {
            return self;
        }
        self.only(
            col("order_extras.trade_no").contains(text)
                | col("users.email").contains(text)
                | col("orders.name").contains(text)
                | db::expr(db::raw!("CAST(orders.id AS TEXT)")).contains(text),
        )
    }

    /// Paid orders that earn whoever invited the customer something.
    pub fn with_commission(self) -> Self {
        self.only(
            col("order_extras.invite_user_id").is_not_null()
                & col("order_extras.commission_balance").gt(0)
                & col("orders.status").is_not_in(["pending", "cancelled"]),
        )
    }

    pub async fn count(&self) -> laravel::Result<u64> {
        self.rows.count().await
    }

    /// One page of them, counted from 1, the newest first.
    pub async fn page(&self, page: u64, size: u64) -> laravel::Result<Vec<Value>> {
        let ids: Vec<u64> = self
            .rows
            .clone()
            .order_by(col("orders.created_at").desc())
            .order_by(col("orders.id").desc())
            .offset(page.max(1).saturating_sub(1).saturating_mul(size))
            .limit(size)
            .pluck("orders.id")
            .await?;
        rows(&ids).await
    }
}

/// These orders, in this order.
async fn rows(ids: &[u64]) -> laravel::Result<Vec<Value>> {
    let orders = Order::query().filter(Order::id.is_in(ids.to_vec())).get().await?;
    let mut extras: HashMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(ids.to_vec()))
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.order_id, extra))
        .collect();
    let of_orders = |table: &str, column: &str, ids: Vec<i64>| {
        db::table(table.to_owned())
            .select(["id", column])
            .filter(col("id").is_in(ids))
            .get::<(u64, String)>()
    };
    let emails: HashMap<u64, String> = of_orders(
        "users",
        "email",
        orders.iter().map(|order| order.user_id as i64).collect(),
    )
    .await?
    .into_iter()
    .collect();
    let plans: HashMap<u64, String> = of_orders(
        "plans",
        "name",
        orders.iter().map(|order| order.plan_id as i64).collect(),
    )
    .await?
    .into_iter()
    .collect();
    let mut shown: HashMap<u64, Value> = orders
        .iter()
        .map(|order| {
            let row = row(
                order,
                extras.remove(&order.id).as_ref(),
                emails.get(&order.user_id),
                plans.get(&order.plan_id),
            );
            (order.id, row)
        })
        .collect();
    Ok(ids.iter().filter_map(|id| shown.remove(id)).collect())
}

fn row(order: &Order, extra: Option<&OrderExtra>, email: Option<&String>, plan: Option<&String>) -> Value {
    let number = |field: fn(&OrderExtra) -> i64| extra.map_or(0, field);
    let kind = order_view::Kind::of(extra);
    let package = extra.is_some_and(|extra| extra.custom_snapshot.is_some());
    let mut row = json!({
        "id": order.id,
        "user_id": order.user_id,
        "email": email,
        // Orders that are not for a plan have a hidden one, which is nobody's concern.
        "plan_id": if kind == order_view::Kind::Plan { order.plan_id } else { 0 },
        "plan_name": match kind {
            order_view::Kind::Product => format!("🛍 {}", order.name),
            order_view::Kind::Plan if !package => plan.unwrap_or(&order.name).clone(),
            _ => order.name.clone(),
        },
        "name": order.name,
        "trade_no": extra.map_or_else(|| format!("ORD{}", order.id), |extra| extra.trade_no.clone()),
        "callback_no": extra.and_then(|extra| extra.callback_no.as_deref()),
        "payment_id": extra.and_then(|extra| extra.payment_id),
        "period": extra.map_or("month_price", |extra| extra.period.as_str()),
        "type": extra.map_or(1, |extra| extra.order_type),
        "status": commerce::order_status_code(&order.status),
        "status_text": order.status,
        "total_amount": order.amount,
        "handling_amount": extra.and_then(|extra| extra.handling_amount),
        "discount_amount": number(|extra| extra.discount_amount),
        "balance_amount": number(|extra| extra.balance_amount),
        "surplus_amount": number(|extra| extra.surplus_amount),
        "surplus_order_ids": extra.map(plan_credit::order_ids).filter(|ids| !ids.is_empty()),
        "refund_amount": number(|extra| extra.refund_amount),
        "loyalty_points": number(|extra| extra.loyalty_points),
        "loyalty_amount": number(|extra| extra.loyalty_amount),
        "exchange_rate": number(|extra| extra.exchange_rate),
        "coupon_id": extra.and_then(|extra| extra.coupon_id),
        "source": extra.map(|extra| extra.source.as_str()),
        "is_gift": u8::from(extra.is_some_and(|extra| extra.is_gift)),
        "gift_code": extra.and_then(|extra| extra.gift_code.as_deref()),
        "invite_user_id": extra.and_then(|extra| extra.invite_user_id),
        "commission_status": extra.map_or(0, |extra| extra.commission_status),
        "commission_balance": number(|extra| extra.commission_balance),
        "actual_commission_balance": extra.and_then(|extra| extra.actual_commission_balance),
        "paid_at": extra.and_then(|extra| extra.paid_at),
        "created_at": order.created_at.as_second(),
        "updated_at": order.updated_at.as_second(),
    });
    if kind == order_view::Kind::Product {
        row["is_product"] = json!(true);
        row["product_id"] = json!(extra.and_then(|extra| extra.product_id));
    }
    row
}

/// One order with what was credited for it and what it has earned the customer's inviters.
pub async fn detail(id: u64) -> laravel::Result<Value> {
    let mut detail = rows(&[id])
        .await?
        .pop()
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد"))?;
    let credited: Vec<u64> = detail["surplus_order_ids"]
        .as_array()
        .map(|ids| ids.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if !credited.is_empty() {
        detail["surplus_orders"] = json!(rows(&credited).await?);
    }
    detail["extra"] = json!(OrderExtra::first_where(OrderExtra::order_id.eq(id)).await?);
    let trade_no = detail["trade_no"].as_str().unwrap_or_default();
    let log = CommissionLog::query()
        .filter(CommissionLog::trade_no.eq(trade_no))
        .order_by(CommissionLog::id.asc())
        .get()
        .await?;
    detail["commission_log"] = log
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "invite_user_id": entry.invite_user_id,
                "user_id": entry.user_id,
                "trade_no": entry.trade_no,
                "order_amount": entry.order_amount,
                "get_amount": entry.get_amount,
                "level": entry.level,
                "created_at": entry.created_at.as_second(),
                "updated_at": entry.updated_at.as_second(),
            })
        })
        .collect();
    Ok(detail)
}
