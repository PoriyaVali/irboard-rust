//! The numbers on the administrator's dashboard: what came in, who registered, where the traffic
//! went. A day, a month and "yesterday" are the panel's (`calendar`), as in PHP Irboard, and the
//! database does the adding up.

use crate::{
    models::DailyStat,
    services::calendar::{self, DAY},
};
use laravel::{
    db,
    model::{create, update},
    time::Timestamp,
};
use serde::Serialize;
use serde_json::{Value, json};

/// Days on the chart, as in PHP.
const CHART_DAYS: i64 = 31;
/// Rows of a ranking, as in PHP.
const RANKED: i64 = 15;
/// Whoever has not been heard of for this long is not online, as in PHP.
const ONLINE: i64 = 600;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// PHP's `getOverride`, and some counts that only this panel's own pages show.
#[derive(Clone, Debug, db::FromRow, Serialize)]
pub struct Overview {
    pub online_user: i64,
    pub month_income: i64,
    pub last_month_income: i64,
    pub day_income: i64,
    pub month_register_total: i64,
    pub day_register_total: i64,
    /// Customers who wait for an answer.
    pub ticket_pending_total: i64,
    /// Paid orders whose commission has not been given yet.
    pub commission_pending_total: i64,
    pub commission_month_payout: i64,
    pub commission_last_month_payout: i64,
    pub total_users: i64,
    pub active_subscriptions: i64,
    pub paid_orders: i64,
    pub open_tickets: i64,
    pub pending_card_payments: i64,
}

pub async fn overview() -> laravel::Result<Overview> {
    let now = laravel::now().timestamp().as_second();
    let day = at(calendar::day_start(now));
    let month = at(calendar::month_start(now));
    let last_month = at(calendar::month_start(month.as_second() - 1));
    let heard = now - ONLINE;
    db::query!(
        "SELECT \
         (SELECT count(DISTINCT user_id) FROM node_alive_users WHERE updated_at_ts >= {heard}) AS online_user, \
         (SELECT coalesce(sum(amount), 0) FROM orders \
             WHERE created_at >= {month} AND status NOT IN ('pending', 'cancelled')) AS month_income, \
         (SELECT coalesce(sum(amount), 0) FROM orders WHERE created_at >= {last_month} AND created_at < {month} \
             AND status NOT IN ('pending', 'cancelled')) AS last_month_income, \
         (SELECT coalesce(sum(amount), 0) FROM orders \
             WHERE created_at >= {day} AND status NOT IN ('pending', 'cancelled')) AS day_income, \
         (SELECT count(*) FROM users WHERE created_at >= {month}) AS month_register_total, \
         (SELECT count(*) FROM users WHERE created_at >= {day}) AS day_register_total, \
         (SELECT count(*) FROM tickets WHERE closed = 0 AND user_id = coalesce((SELECT user_id FROM ticket_messages \
             WHERE ticket_id = tickets.id ORDER BY id DESC LIMIT 1), user_id)) AS ticket_pending_total, \
         (SELECT count(*) FROM order_extras JOIN orders ON orders.id = order_extras.order_id \
             WHERE commission_status = 0 AND invite_user_id IS NOT NULL AND commission_balance > 0 \
             AND status NOT IN ('pending', 'cancelled')) AS commission_pending_total, \
         (SELECT coalesce(sum(get_amount), 0) FROM commission_logs WHERE created_at >= {month}) \
             AS commission_month_payout, \
         (SELECT coalesce(sum(get_amount), 0) FROM commission_logs \
             WHERE created_at >= {last_month} AND created_at < {month}) AS commission_last_month_payout, \
         (SELECT count(*) FROM users) AS total_users, \
         (SELECT count(*) FROM subscriptions \
             WHERE (expires = 0 OR expires > {now}) AND used_bytes < quota_bytes) AS active_subscriptions, \
         (SELECT count(*) FROM orders WHERE status NOT IN ('pending', 'cancelled')) AS paid_orders, \
         (SELECT count(*) FROM tickets WHERE closed = 0) AS open_tickets, \
         (SELECT count(*) FROM card_payments WHERE status = 'claimed') AS pending_card_payments"
    )
    .select_one_as::<Overview>()
    .await?
    .ok_or_else(|| laravel::abort(500))
}

/// What a day is counted as, PHP's `StatisticalService::generateStatData`.
#[derive(Clone, Debug, Default, PartialEq, Eq, db::FromRow)]
struct Counted {
    order_count: i64,
    order_total: i64,
    paid_count: i64,
    paid_total: i64,
    commission_count: i64,
    commission_total: i64,
    register_count: i64,
    invite_count: i64,
    transfer_used_total: i64,
}

/// Count the day that began at `day`. What was paid belongs to the day it was paid on, whenever it
/// was ordered.
pub async fn count_day(day: i64) -> laravel::Result<DailyStat> {
    let end = day + DAY;
    let (from, until) = (at(day), at(end));
    let counted = db::query!(
        "SELECT \
         (SELECT count(*) FROM orders WHERE created_at >= {from} AND created_at < {until}) AS order_count, \
         (SELECT coalesce(sum(amount), 0) FROM orders \
             WHERE created_at >= {from} AND created_at < {until}) AS order_total, \
         (SELECT count(*) FROM order_extras JOIN orders ON orders.id = order_extras.order_id \
             WHERE paid_at >= {day} AND paid_at < {end} AND status NOT IN ('pending', 'cancelled')) AS paid_count, \
         (SELECT coalesce(sum(amount), 0) FROM order_extras JOIN orders ON orders.id = order_extras.order_id \
             WHERE paid_at >= {day} AND paid_at < {end} AND status NOT IN ('pending', 'cancelled')) AS paid_total, \
         (SELECT count(*) FROM commission_logs \
             WHERE created_at >= {from} AND created_at < {until}) AS commission_count, \
         (SELECT coalesce(sum(get_amount), 0) FROM commission_logs \
             WHERE created_at >= {from} AND created_at < {until}) AS commission_total, \
         (SELECT count(*) FROM users WHERE created_at >= {from} AND created_at < {until}) AS register_count, \
         (SELECT count(*) FROM users JOIN user_profiles ON user_profiles.user_id = users.id \
             WHERE users.created_at >= {from} AND users.created_at < {until} \
             AND invite_user_id IS NOT NULL) AS invite_count, \
         (SELECT coalesce(sum(uploaded + downloaded), 0) FROM stat_servers \
             WHERE day >= {day} AND day < {end}) AS transfer_used_total"
    )
    .select_one_as::<Counted>()
    .await?
    .unwrap_or_default();
    let Counted {
        order_count,
        order_total,
        paid_count,
        paid_total,
        commission_count,
        commission_total,
        register_count,
        invite_count,
        transfer_used_total,
    } = counted;
    if let Some(mut known) = DailyStat::first_where(DailyStat::day.eq(day)).await? {
        update!(known {
            order_count,
            order_total,
            paid_count,
            paid_total,
            commission_count,
            commission_total,
            register_count,
            invite_count,
            transfer_used_total,
        })
        .await?;
        return Ok(known);
    }
    create!(DailyStat {
        day,
        order_count,
        order_total,
        paid_count,
        paid_total,
        commission_count,
        commission_total,
        register_count,
        invite_count,
        transfer_used_total,
    })
    .await
}

/// Count yesterday, and every earlier day of the chart nobody has counted: the panel was off then,
/// or is new here. Returns yesterday.
pub async fn count_days() -> laravel::Result<DailyStat> {
    let today = calendar::today();
    let first = today - CHART_DAYS * DAY;
    let known: Vec<i64> = DailyStat::query()
        .filter(DailyStat::day.ge(first))
        .pluck(DailyStat::day)
        .await?;
    for day in (1..CHART_DAYS).map(|number| first + number * DAY) {
        if !known.contains(&day) && day < today - DAY {
            count_day(day).await?;
        }
    }
    count_day(today - DAY).await
}

/// The chart of the dashboard: five numbers for each of the last 31 days that have been counted,
/// the oldest first.
pub async fn chart() -> laravel::Result<Vec<Value>> {
    let days = DailyStat::query()
        .order_by(DailyStat::day.desc())
        .limit(CHART_DAYS as u64)
        .get()
        .await?;
    let mut points = Vec::with_capacity(days.len() * 5);
    for day in days.iter().rev() {
        let date = calendar::date(day.day).map(|date| format!("{:02}-{:02}", date.month(), date.day()));
        for (key, name, value) in [
            ("commission_count", "تعداد پورسانت (پرداخت‌شده)", day.commission_count),
            ("commission_total", "مبلغ پورسانت (پرداخت‌شده)", day.commission_total),
            ("paid_count", "تعداد تراکنش دریافتی", day.paid_count),
            ("paid_total", "مبلغ دریافتی", day.paid_total),
            ("register_count", "تعداد ثبت‌نام", day.register_count),
        ] {
            points.push(json!({ "type": name, "key": key, "date": date, "record_at": day.day, "value": value }));
        }
    }
    Ok(points)
}

#[derive(db::FromRow)]
struct Ranked {
    id: u64,
    name: Option<String>,
    kind: String,
    uploaded: i64,
    downloaded: i64,
}

const GIGABYTE: f64 = 1_073_741_824.0;

/// The nodes with the most traffic on the days that began in `from..until`.
pub async fn nodes_by_traffic(from: i64, until: i64) -> laravel::Result<Vec<Value>> {
    let ranked: Vec<Ranked> = db::query!(
        "SELECT node_id AS id, (SELECT name FROM nodes WHERE nodes.id = node_id) AS name, max(protocol) AS kind, \
             sum(uploaded) AS uploaded, sum(downloaded) AS downloaded \
         FROM stat_servers WHERE day >= {from} AND day < {until} \
         GROUP BY node_id ORDER BY sum(uploaded + downloaded) DESC, node_id LIMIT {RANKED}"
    )
    .select_as()
    .await?;
    Ok(ranked
        .into_iter()
        .map(|node| {
            let total = node.uploaded + node.downloaded;
            json!({
                "server_id": node.id,
                "server_type": node.kind,
                "server_name": node.name,
                "name": node.name,
                "u": node.uploaded,
                "d": node.downloaded,
                "total": total as f64 / GIGABYTE,
                "total_bytes": total,
                "total_gb": gigabytes(total),
            })
        })
        .collect())
}

/// The accounts with the most traffic on the days that began in `from..until`. `u` and `d` are the
/// bytes that went through the nodes, the totals what they counted for.
pub async fn users_by_traffic(from: i64, until: i64) -> laravel::Result<Vec<Value>> {
    let ranked: Vec<(i64, Option<String>, i64, i64, f64)> = db::query!(
        "SELECT user_id, (SELECT email FROM users WHERE users.id = user_id), sum(uploaded), sum(downloaded), \
             sum((uploaded + downloaded) * CAST(rate AS REAL)) AS counted \
         FROM traffic_logs WHERE day >= {from} AND day < {until} \
         GROUP BY user_id ORDER BY counted DESC, user_id LIMIT {RANKED}"
    )
    .select_as()
    .await?;
    Ok(ranked
        .into_iter()
        .map(|(user, email, uploaded, downloaded, counted)| {
            json!({
                "user_id": user,
                "email": email,
                "name": email,
                "u": uploaded,
                "d": downloaded,
                "total": counted / GIGABYTE,
                "total_bytes": counted as i64,
                "total_gb": gigabytes(counted as i64),
            })
        })
        .collect())
}

fn gigabytes(bytes: i64) -> f64 {
    (bytes as f64 / GIGABYTE * 100.0).round() / 100.0
}

/// What an account used, the last day first: one page, and how many rows there are. A day has a row for
/// every rate the account was charged at on it, as in PHP Irboard.
pub async fn days_of_user(user_id: u64, page: u64, size: u64) -> laravel::Result<(Vec<Value>, i64)> {
    let total = db::query!(
        "SELECT count(*) FROM (SELECT 1 FROM traffic_logs WHERE user_id = {user_id} GROUP BY day, CAST(rate AS REAL))"
    )
    .scalar::<i64>()
    .await?
    .unwrap_or(0);
    let (size, skipped) = (size as i64, page.saturating_sub(1).saturating_mul(size) as i64);
    let days: Vec<Used> = db::query!(
        "SELECT day, CAST(rate AS REAL) AS rate, sum(uploaded) AS uploaded, sum(downloaded) AS downloaded \
         FROM traffic_logs WHERE user_id = {user_id} GROUP BY day, CAST(rate AS REAL) \
         ORDER BY day DESC, CAST(rate AS REAL) LIMIT {size} OFFSET {skipped}"
    )
    .select_as()
    .await?;
    Ok((days.iter().map(|day| day.row(user_id)).collect(), total))
}

/// The same since the day that began at `since`.
pub async fn days_since(user_id: u64, since: i64) -> laravel::Result<Vec<Value>> {
    let days: Vec<Used> = db::query!(
        "SELECT day, CAST(rate AS REAL) AS rate, sum(uploaded) AS uploaded, sum(downloaded) AS downloaded \
         FROM traffic_logs WHERE user_id = {user_id} AND day >= {since} GROUP BY day, CAST(rate AS REAL) \
         ORDER BY day DESC, CAST(rate AS REAL)"
    )
    .select_as()
    .await?;
    Ok(days.iter().map(|day| day.row(user_id)).collect())
}

/// The bytes an account used on a day at one rate.
#[derive(db::FromRow)]
struct Used {
    day: i64,
    rate: f64,
    uploaded: i64,
    downloaded: i64,
}

impl Used {
    fn row(&self, user_id: u64) -> Value {
        json!({
            "user_id": user_id,
            "server_rate": format!("{:.2}", self.rate),
            "u": self.uploaded,
            "d": self.downloaded,
            "record_type": "d",
            "record_at": self.day,
        })
    }
}
