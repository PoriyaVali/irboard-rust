//! The devices each account has online, over all nodes.
//!
//! Every push interval a node says which addresses it sees for which accounts, and every pull
//! interval all nodes ask how many devices the accounts have in all, to hold their limits. The rules
//! are those of `UniProxyController::alive()` and `App\Node\OnlineCounts` in PHP Irboard.

use crate::{
    models::{Node, NodeAliveUser, StatUserDevice},
    services::{calendar, protocols::normalize_protocol, settings},
};
use laravel::db;
use std::collections::{BTreeMap, BTreeSet};

/// Days the daily numbers are kept. The app asks for thirty.
const KEEP_DAYS: i64 = 35;

/// How long a node's report of an account counts beside those of other nodes, and how long the
/// account's number holds after the last of them: until the next report is due, and some.
async fn windows() -> laravel::Result<(i64, i64)> {
    let counts = super::push_interval().await?.saturating_add(40).max(100);
    Ok((counts, counts.saturating_add(20)))
}

/// Whether an address that two nodes see is one device and not two.
async fn by_address() -> laravel::Result<bool> {
    Ok(settings::get_i64("device_limit_mode", 0).await? == 1)
}

/// A node writes `192.0.2.1_<its tag>`.
fn address(seen: &str) -> &str {
    seen.split_once('_').map_or(seen, |(ip, _)| ip)
}

/// A node's report: the addresses it sees now for each of these accounts.
pub async fn record(node_id: u64, reports: &BTreeMap<u64, Vec<String>>) -> laravel::Result<()> {
    if reports.is_empty() {
        return Ok(());
    }
    let reports = serde_json::to_string(reports)?;
    let now = laravel::now().timestamp();
    let at = now.as_second();
    // Nodes still report accounts that were deleted since they last asked for their users.
    db::query!(
        "INSERT INTO node_alive_users \
             (node_id, user_id, ips_json, alive_count, updated_at_ts, created_at, updated_at) \
         SELECT {node_id}, users.id, report.value, json_array_length(report.value), {at}, {now}, {now} \
         FROM json_each({reports}) AS report JOIN users ON users.id = CAST(report.key AS INTEGER) \
         WHERE true \
         ON CONFLICT (node_id, user_id) DO UPDATE SET \
             ips_json = excluded.ips_json, alive_count = excluded.alive_count, \
             updated_at_ts = excluded.updated_at_ts, updated_at = excluded.updated_at"
    )
    .update()
    .await?;
    Ok(())
}

#[derive(db::FromRow)]
struct Online {
    user_id: u64,
    devices: i64,
    /// The account may connect, and only with so many devices.
    limited: bool,
}

/// Every account a node reported lately.
async fn online() -> laravel::Result<Vec<Online>> {
    let (counts, holds) = windows().await?;
    let by_address = by_address().await?;
    let now = laravel::now().timestamp().as_second();
    let (held, oldest) = (now - holds, now - holds - counts);
    db::query!(
        "WITH recent AS ( \
             SELECT user_id, alive_count, ips_json, updated_at_ts, \
                 MAX(updated_at_ts) OVER (PARTITION BY user_id) AS last \
             FROM node_alive_users WHERE updated_at_ts >= {oldest}), \
         online AS ( \
             SELECT user_id, CASE WHEN {by_address} \
                 THEN COUNT(DISTINCT substr(ip.value, 1, instr(ip.value || '_', '_') - 1)) \
                 ELSE SUM(alive_count) END AS devices \
             FROM recent LEFT JOIN json_each(CASE WHEN {by_address} THEN ips_json ELSE '[]' END) AS ip \
             WHERE last > {held} AND updated_at_ts >= last - {counts} GROUP BY user_id) \
         SELECT online.user_id, online.devices, EXISTS ( \
             SELECT 1 FROM user_profiles AS p JOIN subscriptions AS s ON s.user_id = p.user_id \
             WHERE p.user_id = online.user_id AND p.device_limit > 0 AND NOT p.banned \
                 AND s.used_bytes < s.quota_bytes AND (s.expires = 0 OR s.expires >= {now})) AS limited \
         FROM online"
    )
    .select_as::<Online>()
    .await
}

/// The devices online of each account the nodes hold to a number of them.
pub async fn counts() -> laravel::Result<BTreeMap<String, i64>> {
    Ok(online()
        .await?
        .into_iter()
        .filter(|account| account.limited)
        .map(|account| (account.user_id.to_string(), account.devices))
        .collect())
}

/// How many devices an account has online, and each address with a node that sees it, as
/// `192.0.2.1_vless7`.
pub async fn of_user(user_id: u64) -> laravel::Result<(i64, Vec<String>)> {
    let (counts, holds) = windows().await?;
    let rows = NodeAliveUser::query()
        .filter(NodeAliveUser::user_id.eq(user_id))
        .order_by(NodeAliveUser::node_id.asc())
        .get()
        .await?;
    let last = rows.iter().map(|row| row.updated_at_ts).max().unwrap_or(0);
    if last <= laravel::now().timestamp().as_second() - holds {
        return Ok((0, Vec::new()));
    }
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| row.updated_at_ts >= last - counts)
        .collect();
    let kinds: BTreeMap<u64, String> = Node::query()
        .filter(Node::id.is_in(rows.iter().map(|row| row.node_id).collect::<Vec<_>>()))
        .get()
        .await?
        .into_iter()
        .map(|node| (node.id, normalize_protocol(&node.protocol)))
        .collect();
    let (mut addresses, mut seen) = (Vec::new(), BTreeSet::new());
    for row in &rows {
        let kind = kinds.get(&row.node_id).map_or("", String::as_str);
        for entry in serde_json::from_str::<Vec<String>>(&row.ips_json).unwrap_or_default() {
            let ip = address(&entry);
            if seen.insert(ip.to_owned()) {
                addresses.push(format!("{ip}_{kind}{}", row.node_id));
            }
        }
    }
    let devices = if by_address().await? {
        seen.len() as i64
    } else {
        rows.iter().map(|row| i64::from(row.alive_count)).sum()
    };
    Ok((devices, addresses))
}

/// Note how many devices each account has online now, for the day's peak and average in the app.
/// Returns how many accounts that were. PHP Irboard's `stat:devices`.
pub async fn sample() -> laravel::Result<usize> {
    let devices: BTreeMap<u64, i64> = online()
        .await?
        .into_iter()
        .filter(|account| account.devices > 0)
        .map(|account| (account.user_id, account.devices))
        .collect();
    let today = calendar::today();
    let now = laravel::now().timestamp();
    if !devices.is_empty() {
        let devices = serde_json::to_string(&devices)?;
        db::query!(
            "INSERT INTO stat_user_devices (user_id, day, peak, samples, total_count, created_at, updated_at) \
             SELECT users.id, {today}, online.value, 1, online.value, {now}, {now} \
             FROM json_each({devices}) AS online JOIN users ON users.id = CAST(online.key AS INTEGER) WHERE true \
             ON CONFLICT (user_id, day) DO UPDATE SET \
                 peak = MAX(peak, excluded.peak), samples = samples + 1, \
                 total_count = total_count + excluded.total_count, updated_at = excluded.updated_at"
        )
        .update()
        .await?;
    }
    StatUserDevice::query()
        .filter(StatUserDevice::day.lt(today - KEEP_DAYS * calendar::DAY))
        .delete()
        .await?;
    // What no number is made of any more.
    let (counts, holds) = windows().await?;
    NodeAliveUser::query()
        .filter(NodeAliveUser::updated_at_ts.lt(now.as_second() - holds - counts))
        .delete()
        .await?;
    Ok(devices.len())
}
