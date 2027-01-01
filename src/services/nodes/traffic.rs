//! From a node's report to the accounts, the wallets and the statistics: every byte once.
//!
//! The rules are those of `UniProxyController::push()`, `App\Node\TrafficLedger`, `TrafficFetchJob`
//! and `AddonBillingService` in PHP Irboard.

use super::users;
use crate::services::{
    calendar,
    protocols::{BYTES_PER_GB, FullNode},
};
use laravel::{db, time::Timestamp};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Upload and download of each account, as the node counted them.
pub type Report = BTreeMap<u64, [i64; 2]>;

/// The field of a report that cannot be booked, and PHP's words for it.
pub type Invalid = (String, &'static str);

/// What a node sent. Nothing of a report with a mistake is booked: it can be corrected and sent again.
pub fn read(sent: &Value, rate: f64) -> Result<Report, Invalid> {
    let pairs = || {
        (
            "traffic".to_owned(),
            "Each positive user id needs exactly [upload, download].",
        )
    };
    let accounts = match sent {
        Value::Object(accounts) => accounts,
        Value::Array(none) if none.is_empty() => return Ok(Report::new()),
        Value::Array(_) => return Err(pairs()),
        _ => {
            return Err((
                "traffic".to_owned(),
                "Traffic must map user ids to [upload, download] bytes.",
            ));
        }
    };
    // So much can be multiplied with the rate and still be counted.
    let most = i64::MAX / (rate.ceil() as i64).max(1);
    accounts
        .iter()
        .map(|(id, counts)| {
            let id = id.parse().ok().filter(|id| *id > 0).ok_or_else(pairs)?;
            let Some([up, down]) = counts.as_array().and_then(|counts| counts.as_array()) else {
                return Err(pairs());
            };
            let bytes = |count: &Value| count.as_i64().filter(|bytes| *bytes >= 0);
            let (Some(up), Some(down)) = (bytes(up), bytes(down)) else {
                return Err((format!("traffic.{id}"), "Byte counts must be non-negative integers."));
            };
            if up.checked_add(down).is_none_or(|sum| sum > most) {
                return Err((
                    format!("traffic.{id}"),
                    "Traffic counters exceed the supported integer range.",
                ));
            }
            Ok((id, [up, down]))
        })
        .collect()
}

/// Book a report, all of it or nothing. A node sends one again under the same `name` until it hears
/// that it has arrived: only the first counts.
pub async fn record(full: &FullNode, name: Option<&str>, report: &Report) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let (node, at, accounts) = (full.node.id, now.as_second(), report.len() as i64);
    db::transaction(async |_| {
        if !report.is_empty() && is_new(node, name, now).await? {
            Box::pin(book(full, report, now)).await?;
        }
        db::query!("UPDATE node_extras SET online_count = {accounts}, last_push_at = {at} WHERE node_id = {node}")
            .update()
            .await?;
        Ok(())
    })
    .await
}

/// Note the name of a report. Another node may use the same one.
async fn is_new(node: u64, name: Option<&str>, now: Timestamp) -> laravel::Result<bool> {
    let Some(name) = name else {
        return Ok(true);
    };
    let receipt = format!("{node}:{name}");
    let noted = db::query!(
        "INSERT INTO traffic_reports (node_id, receipt, created_at, updated_at) \
         VALUES ({node}, {receipt}, {now}, {now}) ON CONFLICT (receipt) DO NOTHING"
    )
    .update()
    .await?;
    Ok(noted > 0)
}

async fn book(full: &FullNode, report: &Report, now: Timestamp) -> laravel::Result<()> {
    let (node, protocol, rate) = (full.node.id, full.node.protocol.as_str(), full.rate());
    let (at, day) = (now.as_second(), calendar::day_start(now.as_second()));
    let paying = charge(full, report, rate, now).await?;
    let rows: Vec<_> = report
        .iter()
        .map(|(id, &[up, down])| {
            // What a wallet paid for is no part of the plan's.
            let [counted_up, counted_down] = if paying.contains(id) {
                [0, 0]
            } else {
                [counted([up], rate), counted([down], rate)]
            };
            (id, up, down, counted_up, counted_down)
        })
        .collect();
    let rows = serde_json::to_string(&rows)?;
    // A sum SQLite cannot hold becomes a fraction, and nothing could read the account any more.
    db::query!(
        "UPDATE subscriptions SET \
             used_bytes = MIN(used_bytes + sent.up + sent.down, 9223372036854775807), \
             uploaded = MIN(uploaded + sent.up, 9223372036854775807), \
             online_at = {at}, updated_at = {now} \
         FROM (SELECT json_extract(value, '$[0]') AS id, json_extract(value, '$[3]') AS up, \
                 json_extract(value, '$[4]') AS down FROM json_each({rows})) AS sent \
         WHERE subscriptions.user_id = sent.id"
    )
    .update()
    .await?;
    let server_rate = format!("{rate:.2}");
    db::query!(
        "INSERT INTO traffic_logs (user_id, node_id, day, rate, uploaded, downloaded, created_at, updated_at) \
         SELECT json_extract(value, '$[0]'), {node}, {day}, {server_rate}, \
             json_extract(value, '$[1]'), json_extract(value, '$[2]'), {now}, {now} \
         FROM json_each({rows}) WHERE true \
         ON CONFLICT (user_id, node_id, day, rate) DO UPDATE SET \
             uploaded = MIN(uploaded + excluded.uploaded, 9223372036854775807), \
             downloaded = MIN(downloaded + excluded.downloaded, 9223372036854775807), \
             updated_at = excluded.updated_at"
    )
    .update()
    .await?;
    let [up, down] = report.values().fold([0_i64; 2], |sum, bytes| {
        [sum[0].saturating_add(bytes[0]), sum[1].saturating_add(bytes[1])]
    });
    db::query!(
        "INSERT INTO stat_servers (node_id, protocol, day, uploaded, downloaded, created_at, updated_at) \
         VALUES ({node}, {protocol}, {day}, {up}, {down}, {now}, {now}) \
         ON CONFLICT (node_id, day) DO UPDATE SET \
             uploaded = MIN(uploaded + excluded.uploaded, 9223372036854775807), \
             downloaded = MIN(downloaded + excluded.downloaded, 9223372036854775807), \
             updated_at = excluded.updated_at"
    )
    .update()
    .await?;
    Ok(())
}

/// What bytes count for at this rate, cut and not rounded like in PHP.
fn counted<const N: usize>(bytes: [i64; N], rate: f64) -> i64 {
    if rate.fract() == 0.0 {
        bytes.iter().sum::<i64>() * rate as i64
    } else {
        bytes.iter().map(|bytes| *bytes as f64 * rate).sum::<f64>() as i64
    }
}

/// A bought group, for an account nothing else opens the node to.
#[derive(db::FromRow)]
struct Grant {
    id: u64,
    user_id: u64,
    group_id: u64,
    unbilled_bytes: i64,
    price_per_gb: i64,
    balance: i64,
}

/// Take the price of the traffic from the wallets of those who reach the node only because they bought
/// a group of it that has a price now. Returns who they are.
async fn charge(full: &FullNode, report: &Report, rate: f64, now: Timestamp) -> laravel::Result<BTreeSet<u64>> {
    let mut paying = BTreeSet::new();
    let groups = json!(users::served_groups(full).await?).to_string();
    let accounts = json!(report.keys().collect::<Vec<_>>()).to_string();
    let at = now.as_second();
    let grants = db::query!(
        "SELECT bought.id, bought.user_id, bought.group_id, bought.unbilled_bytes, tier.price_per_gb, \
             (SELECT COALESCE(SUM(amount), 0) FROM postings WHERE postings.user_id = bought.user_id) AS balance \
         FROM json_each({accounts}) AS reported \
         JOIN user_groups AS bought ON bought.user_id = reported.value \
         JOIN server_groups AS tier ON tier.id = bought.group_id \
         LEFT JOIN user_profiles AS profile ON profile.user_id = bought.user_id \
         LEFT JOIN subscriptions AS plan ON plan.user_id = bought.user_id \
         LEFT JOIN plan_extras AS extra ON extra.plan_id = plan.plan_id \
         WHERE bought.is_paid AND tier.addon_enabled AND tier.price_per_gb > 0 \
             AND (bought.expired_at IS NULL OR bought.expired_at > {at}) \
             AND bought.group_id IN (SELECT value FROM json_each({groups})) \
             AND COALESCE(profile.group_id, extra.group_id, 0) NOT IN (SELECT value FROM json_each({groups})) \
             AND NOT EXISTS ( \
                 SELECT 1 FROM user_groups AS other JOIN server_groups AS free ON free.id = other.group_id \
                 WHERE other.user_id = bought.user_id \
                     AND (other.expired_at IS NULL OR other.expired_at > {at}) \
                     AND other.group_id IN (SELECT value FROM json_each({groups})) \
                     AND NOT (other.is_paid AND free.addon_enabled AND free.price_per_gb > 0)) \
         ORDER BY bought.id"
    )
    .select_as::<Grant>()
    .await?;
    let date = calendar::date(at).map(|date| date.to_string()).unwrap_or_default();
    let mut charges = Vec::new();
    for grant in grants {
        // Of two bought groups the one bought first pays.
        if !paying.insert(grant.user_id) {
            continue;
        }
        let bytes = counted(report[&grant.user_id], rate);
        let total = i128::from(grant.unbilled_bytes) + i128::from(bytes);
        let (price, gigabyte) = (i128::from(grant.price_per_gb), i128::from(BYTES_PER_GB));
        // Whole units of money. The remainder waits for the next report, and so do the bytes a wallet
        // has no money for: a wallet never falls below zero.
        let paid = (total * price / gigabyte).clamp(0, grant.balance.max(0).into());
        let unbilled = i64::try_from(total - paid * gigabyte / price).unwrap_or(i64::MAX);
        // One entry of the wallet a day. A node reports every minute.
        let reference = format!("addon:{}:{}:{date}", grant.group_id, grant.user_id);
        charges.push((
            grant.id,
            unbilled,
            grant.user_id,
            grant.group_id,
            bytes,
            paid as i64,
            reference,
        ));
    }
    if charges.is_empty() {
        return Ok(paying);
    }
    let charges = serde_json::to_string(&charges)?;
    let day = calendar::day_start(at);
    db::query!(
        "UPDATE user_groups SET unbilled_bytes = charge.unbilled, updated_at = {now} \
         FROM (SELECT json_extract(value, '$[0]') AS id, json_extract(value, '$[1]') AS unbilled \
             FROM json_each({charges})) AS charge \
         WHERE user_groups.id = charge.id"
    )
    .update()
    .await?;
    db::query!(
        "INSERT INTO postings (user_id, amount, reference, created_at, updated_at) \
         SELECT json_extract(value, '$[2]'), -json_extract(value, '$[5]'), json_extract(value, '$[6]'), {now}, {now} \
         FROM json_each({charges}) WHERE json_extract(value, '$[5]') > 0 \
         ON CONFLICT (reference) DO UPDATE SET amount = amount + excluded.amount, updated_at = excluded.updated_at"
    )
    .update()
    .await?;
    db::query!(
        "INSERT INTO user_group_usages (user_id, group_id, day, bytes, charged, created_at, updated_at) \
         SELECT json_extract(value, '$[2]'), json_extract(value, '$[3]'), {day}, \
             json_extract(value, '$[4]'), json_extract(value, '$[5]'), {now}, {now} \
         FROM json_each({charges}) WHERE true \
         ON CONFLICT (user_id, group_id, day) DO UPDATE SET \
             bytes = MIN(bytes + excluded.bytes, 9223372036854775807), \
             charged = charged + excluded.charged, updated_at = excluded.updated_at"
    )
    .update()
    .await?;
    Ok(paying)
}
