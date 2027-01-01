//! Who may use a node.
//!
//! Every node asks once a minute, and the answer is nearly always the one it already has. So the
//! accounts that may connect are read once and kept, and every list is made from them, until
//! something is written that decides who may use what (triggers count that, whoever writes it), or
//! until somebody's time is over. What a change did to a list is kept too: V2bX says which list it
//! has, and gets the few accounts that are not the same any more.
//!
//! PHP Irboard: `App\Node\{UserList, Changes}`, `ServerService::{nodeUserGroups, availableUserRows}`.

use crate::services::{node_crypto::hex_lower, profiles::outbound, protocols::FullNode};
use axum::body::Bytes;
use laravel::{container::singleton, db};
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write,
    sync::{Arc, OnceLock},
};
use tokio::sync::{Mutex, MutexGuard};

/// Access without an end.
const FOR_EVER: i64 = i64::MAX;
/// After so many seconds everything is read again, whatever the count of changes says: somebody may
/// have put back an older copy of the database.
const READ_AGAIN: i64 = 300;
/// A list no node has asked for in so many seconds is let go: somebody changed a node's groups.
const FORGET: i64 = 3600;
/// How far back a node may be to be told of changes only, in lists and in accounts.
const MOST_STEPS: usize = 120;
const MOST_CHANGES: usize = 4000;

/// An account that may connect, as the nodes get it.
#[derive(Serialize)]
pub struct Account {
    pub id: u64,
    pub uuid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed_limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_limit: Option<i64>,
    #[serde(skip)]
    plan: u64,
    /// The last second it may connect.
    #[serde(skip)]
    until: i64,
    /// Its groups, each with the last second it is in there.
    #[serde(skip)]
    groups: Vec<(u64, i64)>,
}

impl Account {
    /// The last second it may use a node for these customers, `None` if it may not at all.
    fn until(&self, customers: &Customers) -> Option<i64> {
        match customers {
            Customers::OfPlan(plan) => (self.plan == *plan).then_some(self.until),
            Customers::OfGroups(groups) => self
                .groups
                .iter()
                .filter(|(group, _)| groups.contains(group))
                .map(|(_, until)| *until)
                .max(),
        }
    }

    /// What a node is told of it.
    fn shown(&self) -> (u64, &str, Option<i64>, Option<i64>) {
        (self.id, &self.uuid, self.speed_limit, self.device_limit)
    }
}

/// Whom a node is for. Nodes for the same customers share a list.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Customers {
    OfGroups(BTreeSet<u64>),
    /// A node without groups is for its plan.
    OfPlan(u64),
}

/// A node's list, by the accounts' numbers.
pub struct List {
    pub accounts: Vec<Arc<Account>>,
    /// The SHA-1 of a line `id,speed limit,device limit,uuid` for each, 0 for no limit. V2bX works out
    /// the same when it was told of changes, and asks for the whole list if it gets another one.
    pub hash: String,
    /// The lists before this one, each with the accounts that were different in the next.
    steps: VecDeque<(String, Vec<u64>)>,
    json: OnceLock<Bytes>,
    msgpack: OnceLock<Bytes>,
}

impl List {
    fn new(accounts: Vec<Arc<Account>>) -> Self {
        let mut lines = String::with_capacity(accounts.len() * 56);
        for account in &accounts {
            if !lines.is_empty() {
                lines.push('\n');
            }
            let (id, uuid, speed, devices) = account.shown();
            let _ = write!(lines, "{id},{},{},{uuid}", speed.unwrap_or(0), devices.unwrap_or(0));
        }
        Self {
            accounts,
            hash: hex_lower(&Sha1::digest(lines)),
            steps: VecDeque::new(),
            json: OnceLock::new(),
            msgpack: OnceLock::new(),
        }
    }

    /// Note how it came from the list before.
    fn follow(&mut self, before: &Self) {
        self.steps.clone_from(&before.steps);
        self.steps
            .push_back((before.hash.clone(), differences(&before.accounts, &self.accounts)));
        let mut changes: usize = self.steps.iter().map(|(_, changed)| changed.len()).sum();
        while self.steps.len() > MOST_STEPS || changes > MOST_CHANGES {
            changes -= self.steps.pop_front().map_or(0, |(_, changed)| changed.len());
        }
    }

    fn whole(&self) -> Whole<'_> {
        Whole {
            users: self.accounts.iter().map(|account| &**account).collect(),
        }
    }

    /// The whole list: `{"users": [{"id": 1, "uuid": "…", "speed_limit": 10}, …]}`.
    pub fn json(&self) -> Bytes {
        self.json
            .get_or_init(|| serde_json::to_vec(&self.whole()).unwrap_or_default().into())
            .clone()
    }

    /// The same as MessagePack.
    pub fn msgpack(&self) -> Bytes {
        self.msgpack
            .get_or_init(|| rmp_serde::to_vec_named(&self.whole()).unwrap_or_default().into())
            .clone()
    }

    /// What turns the list a node has into this one, as MessagePack. `None` when that is not known or
    /// not worth it, and the node needs the whole list.
    pub fn changes_since(&self, base: &str) -> Option<Vec<u8>> {
        let from = self.steps.iter().rposition(|(hash, _)| hash == base)?;
        let changed: BTreeSet<u64> = self
            .steps
            .range(from..)
            .flat_map(|(_, changed)| changed.iter().copied())
            .collect();
        if changed.len() > (self.accounts.len() / 2).max(100) {
            return None;
        }
        let (mut set, mut del) = (Vec::new(), Vec::new());
        for id in changed {
            match self.accounts.binary_search_by_key(&id, |account| account.id) {
                Ok(at) => set.push(&*self.accounts[at]),
                Err(_) => del.push(id),
            }
        }
        rmp_serde::to_vec_named(&Changes {
            base,
            set,
            del,
            hash: &self.hash,
        })
        .ok()
    }
}

#[derive(Serialize)]
struct Whole<'a> {
    users: Vec<&'a Account>,
}

/// `del` may name accounts a node never heard of: they came and went in between.
#[derive(Serialize)]
struct Changes<'a> {
    base: &'a str,
    set: Vec<&'a Account>,
    del: Vec<u64>,
    hash: &'a str,
}

/// The accounts that are in one of two lists only, or not the same in both.
fn differences(before: &[Arc<Account>], after: &[Arc<Account>]) -> Vec<u64> {
    let (mut before, mut after) = (before.iter().peekable(), after.iter().peekable());
    let mut changed = Vec::new();
    loop {
        let order = match (before.peek(), after.peek()) {
            (Some(was), Some(is)) => was.id.cmp(&is.id),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => return changed,
        };
        let was = if order.is_le() { before.next() } else { None };
        let is = if order.is_ge() { after.next() } else { None };
        if was.map(|one| one.shown()) != is.map(|one| one.shown()) {
            changed.extend(was.or(is).map(|one| one.id));
        }
    }
}

/// What this process knows of the accounts and the nodes' lists.
#[derive(Default)]
struct Lists(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// How much had changed when the accounts were read, and when that was; `None` before the first time.
    read: Option<(i64, i64)>,
    /// All that could connect then, by their numbers.
    accounts: Vec<Arc<Account>>,
    lists: BTreeMap<Customers, Made>,
}

impl Lists {
    /// What is known, after reading the accounts again if something was written since that decides
    /// about them.
    async fn known(&self, now: i64) -> laravel::Result<MutexGuard<'_, Known>> {
        // First the count and then the accounts: after a change in between the next request reads again.
        let changes = db::query!("SELECT seq FROM sqlite_sequence WHERE name = 'access_changes'")
            .scalar::<i64>()
            .await?
            .unwrap_or(0);
        // One request reads while the others wait for what it finds.
        let mut known = self.0.lock().await;
        let is_right = known
            .read
            .is_some_and(|(then, at)| then >= changes && (at..at + READ_AGAIN).contains(&now));
        if !is_right {
            known.accounts = connectable(now).await?;
            known.read = Some((changes, now));
            known.lists.retain(|_, made| now - made.at < FORGET);
        }
        Ok(known)
    }
}

struct Made {
    list: Arc<List>,
    /// The reading it was made from, and when.
    read: Option<(i64, i64)>,
    at: i64,
    /// The last second it is right for.
    until: i64,
}

#[singleton]
async fn lists() -> laravel::Result<Lists> {
    Ok(Lists::default())
}

/// The accounts that may use this node now.
pub async fn of(full: &FullNode) -> laravel::Result<Arc<List>> {
    let groups = served_groups(full).await?;
    let customers = if groups.is_empty() {
        Customers::OfPlan(full.node.plan_id)
    } else {
        Customers::OfGroups(groups)
    };
    let lists = laravel::resolve::<Lists>().await?;
    let now = laravel::now().timestamp().as_second();
    let mut known = lists.known(now).await?;
    let read = known.read;
    if let Some(made) = known.lists.get(&customers)
        && made.read == read
        && now <= made.until
    {
        return Ok(Arc::clone(&made.list));
    }
    let mut until = FOR_EVER;
    let accounts = known
        .accounts
        .iter()
        .filter(|account| {
            let ends = account.until(&customers).filter(|ends| *ends >= now);
            until = until.min(ends.unwrap_or(FOR_EVER));
            ends.is_some()
        })
        .cloned()
        .collect();
    let mut list = List::new(accounts);
    let list = match known.lists.get(&customers) {
        Some(before) if before.list.hash == list.hash => Arc::clone(&before.list),
        before => {
            if let Some(before) = before {
                list.follow(&before.list);
            }
            Arc::new(list)
        }
    };
    let made = Made {
        list: Arc::clone(&list),
        read,
        at: now,
        until,
    };
    known.lists.insert(customers, made);
    Ok(list)
}

/// The accounts that may connect now, and only with so many devices.
pub async fn with_device_limit() -> laravel::Result<BTreeSet<u64>> {
    let lists = laravel::resolve::<Lists>().await?;
    let now = laravel::now().timestamp().as_second();
    let known = lists.known(now).await?;
    let limited = known
        .accounts
        .iter()
        .filter(|account| account.device_limit.is_some() && account.until >= now);
    Ok(limited.map(|account| account.id).collect())
}

/// Everybody who may connect to some node, by number. SQLite hands over one text much faster than a
/// row for each.
async fn connectable(now: i64) -> laravel::Result<Vec<Arc<Account>>> {
    let accounts = db::query!(
        "SELECT json_group_array(json_array(plan.user_id, key.uuid, profile.speed_limit, profile.device_limit, \
             plan.plan_id, plan.expires, COALESCE(profile.group_id, extra.group_id, 0))) \
         FROM subscriptions AS plan JOIN access_keys AS key ON key.user_id = plan.user_id \
         LEFT JOIN user_profiles AS profile ON profile.user_id = plan.user_id \
         LEFT JOIN plan_extras AS extra ON extra.plan_id = plan.plan_id \
         WHERE plan.used_bytes < plan.quota_bytes AND (plan.expires = 0 OR plan.expires >= {now}) \
             AND NOT COALESCE(profile.banned, 0) AND trim(key.uuid) <> ''"
    )
    .scalar::<String>()
    .await?
    .unwrap_or_default();
    type Row = (u64, String, Option<i64>, Option<i64>, u64, i64, i64);
    let limit = |limit: Option<i64>| limit.filter(|limit| *limit > 0);
    let mut accounts: BTreeMap<u64, Account> = serde_json::from_str::<Vec<Row>>(&accounts)?
        .into_iter()
        .map(|(id, uuid, speed, devices, plan, expires, group)| {
            let until = if expires == 0 { FOR_EVER } else { expires };
            let account = Account {
                id,
                uuid,
                speed_limit: limit(speed),
                device_limit: limit(devices),
                plan,
                until,
                groups: u64::try_from(group)
                    .ok()
                    .filter(|group| *group > 0)
                    .map(|group| (group, until))
                    .into_iter()
                    .collect(),
            };
            (id, account)
        })
        .collect();
    // A bought group that has a price now is open as long as there is money to pay it from.
    let grants = db::query!(
        "SELECT json_group_array(json_array(granted.user_id, granted.group_id, granted.expired_at)) \
         FROM user_groups AS granted JOIN server_groups AS tier ON tier.id = granted.group_id \
         WHERE (granted.expired_at IS NULL OR granted.expired_at > {now}) \
             AND (NOT (granted.is_paid AND tier.addon_enabled AND tier.price_per_gb > 0) \
                 OR (SELECT SUM(amount) FROM postings WHERE postings.user_id = granted.user_id) > 0)"
    )
    .scalar::<String>()
    .await?
    .unwrap_or_default();
    for (user, group, expires) in serde_json::from_str::<Vec<(u64, u64, Option<i64>)>>(&grants)? {
        if let Some(account) = accounts.get_mut(&user) {
            let until = expires.map_or(FOR_EVER, |at| at - 1).min(account.until);
            account.groups.push((group, until));
        }
    }
    Ok(accounts.into_values().map(Arc::new).collect())
}

/// The groups whose customers come in through this node. V2bX serves the customers of the published
/// relays of a mihomo node too.
pub async fn served_groups(full: &FullNode) -> laravel::Result<BTreeSet<u64>> {
    let mut groups: BTreeSet<u64> = full.group_ids().into_iter().collect();
    let is_root = full
        .extra
        .as_ref()
        .is_some_and(|extra| extra.parent_id.is_none_or(|id| id == 0));
    let settings = full.protocol_settings();
    if is_root
        && settings
            .as_object()
            .is_some_and(|settings| outbound::is_managed(&full.node.protocol, settings))
    {
        let root = full.node.id;
        // A relay of a hidden relay is published all the same.
        let of_relays = db::query!(
            "WITH RECURSIVE relays (id, show, group_ids) AS ( \
                 SELECT node_id, show, group_ids FROM node_extras WHERE parent_id = {root} \
                 UNION \
                 SELECT extra.node_id, extra.show, extra.group_ids \
                 FROM node_extras AS extra JOIN relays ON extra.parent_id = relays.id) \
             SELECT DISTINCT CAST(one.value AS INTEGER) FROM relays, json_each(relays.group_ids) AS one \
             WHERE relays.show"
        )
        .select_as::<u64>()
        .await?;
        groups.extend(of_relays);
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn account(id: u64, speed: i64) -> Arc<Account> {
        Arc::new(Account {
            id,
            uuid: format!("uuid-{id}"),
            speed_limit: Some(speed).filter(|speed| *speed > 0),
            device_limit: None,
            plan: 1,
            until: FOR_EVER,
            groups: Vec::new(),
        })
    }

    #[test]
    fn a_node_that_is_far_behind_gets_the_whole_list() {
        let list =
            |speed: i64, last: u64| List::new((1..=last).map(|id| account(id, speed * i64::from(id == 7))).collect());
        let first = list(0, 300);
        assert_eq!(first.changes_since(&first.hash), None);
        let mut second = list(1, 300);
        second.follow(&first);
        let changes: serde_json::Value = rmp_serde::from_slice(&second.changes_since(&first.hash).unwrap()).unwrap();
        assert_eq!(
            changes,
            json!({"base": first.hash, "set": [{"id": 7, "uuid": "uuid-7", "speed_limit": 1}], "del": [], "hash": second.hash})
        );
        // More than half of the accounts: the whole list is no more to send.
        let mut third = list(1, 100);
        third.follow(&second);
        assert_eq!(third.changes_since(&second.hash), None);
        // Back where it was, and off again: the last time it was so is what counts.
        let mut list_before = second;
        for speed in 2..130 {
            let mut next = list(speed, 300);
            next.follow(&list_before);
            list_before = next;
        }
        assert_eq!(list_before.steps.len(), MOST_STEPS);
        assert_eq!(list_before.changes_since(&first.hash), None);
        assert!(list_before.changes_since(&list(40, 300).hash).is_some());
    }
}
