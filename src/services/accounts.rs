//! The accounts an administrator looks for: the list with its filters, order and pages, and the same
//! filters for blocking, deleting, writing to and exporting accounts.
//!
//! An account is a user, a profile, a subscription and a key here and one row of `v2_user` in PHP
//! Irboard. Its columns keep the names and meanings they have there, because the admin page was
//! written for them. The database does the searching: a page shows ten of tens of thousands.

use crate::{
    models::AccessKey,
    services::{
        auth_api, calendar,
        filters::{self, Column, Filter, Kind},
        settings,
        subscription_links::Links,
    },
};
use laravel::db::{self, AssertSqlSafe, Builder, Condition, col};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What accounts can be searched and sorted by. Nothing in a number is as in PHP: no end date is
/// "never", no limit is "unlimited", and an account without a subscription ended at 0.
const COLUMNS: [Column; 25] = [
    Column::new("id", Kind::Number, "users.id"),
    Column::new("name", Kind::Text, "users.name"),
    Column::new("email", Kind::Text, "users.email"),
    Column::new("uuid", Kind::Text, "access_keys.uuid"),
    Column::new("token", Kind::Text, "access_keys.token"),
    Column::new("remarks", Kind::Text, "nullif(user_profiles.remarks, '')"),
    Column::new(
        "transfer_enable",
        Kind::Gigabytes,
        "coalesce(subscriptions.quota_bytes, 0)",
    ),
    Column::new("u", Kind::Number, "coalesce(subscriptions.uploaded, 0)"),
    Column::new(
        "d",
        Kind::Gigabytes,
        "coalesce(max(subscriptions.used_bytes - subscriptions.uploaded, 0), 0)",
    ),
    Column::new("total_used", Kind::Number, "coalesce(subscriptions.used_bytes, 0)"),
    Column::new(
        "expired_at",
        Kind::Number,
        "iif(subscriptions.id IS NULL, 0, nullif(subscriptions.expires, 0))",
    ),
    Column::new("plan_id", Kind::Number, "subscriptions.plan_id"),
    Column::new("invite_user_id", Kind::Number, "user_profiles.invite_user_id"),
    Column::new("telegram_id", Kind::Number, "user_profiles.telegram_id"),
    Column::new("banned", Kind::Number, "coalesce(user_profiles.banned, 0)"),
    Column::new("is_staff", Kind::Number, "coalesce(user_profiles.is_staff, 0)"),
    Column::new("is_admin", Kind::Number, "(administrators.id IS NOT NULL)"),
    Column::new(
        "balance",
        Kind::Number,
        "coalesce((SELECT sum(amount) FROM postings WHERE postings.user_id = users.id), 0)",
    ),
    Column::new(
        "commission_balance",
        Kind::Number,
        "coalesce(user_profiles.commission_balance, 0)",
    ),
    Column::new("device_limit", Kind::Number, "nullif(user_profiles.device_limit, 0)"),
    Column::new("speed_limit", Kind::Number, "nullif(user_profiles.speed_limit, 0)"),
    Column::new("created_at", Kind::Number, "unixepoch(users.created_at)"),
    Column::new(
        "updated_at",
        Kind::Number,
        "unixepoch(max(users.updated_at, coalesce(user_profiles.updated_at, ''), coalesce(subscriptions.updated_at, '')))",
    ),
    Column::new("t", Kind::Number, "0"),
    Column::new(
        "last_login_at",
        Kind::Number,
        "(SELECT max(login_at) FROM api_sessions WHERE api_sessions.user_id = users.id)",
    ),
];

/// What an account has beside the columns it can be searched by.
const DETAILS: [(&str, &str); 16] = [
    ("google_id", "user_profiles.google_id"),
    ("discount", "nullif(user_profiles.discount, 0)"),
    ("commission_type", "coalesce(user_profiles.commission_type, 0)"),
    ("commission_rate", "user_profiles.commission_rate"),
    ("loyalty_points", "coalesce(user_profiles.loyalty_points, 0)"),
    ("loyalty_streak", "coalesce(user_profiles.loyalty_streak, 0)"),
    (
        "loyalty_streak_order",
        "coalesce(user_profiles.loyalty_streak_order, 0)",
    ),
    ("device_ids", "nullif(user_profiles.device_ids, '[]')"),
    ("device_count", "coalesce(user_profiles.device_count, 0)"),
    ("auto_renewal", "coalesce(user_profiles.auto_renewal, 0)"),
    ("remind_expire", "coalesce(user_profiles.remind_expire, 1)"),
    ("remind_traffic", "coalesce(user_profiles.remind_traffic, 1)"),
    (
        "group_id",
        "coalesce(user_profiles.group_id, \
         (SELECT group_id FROM plan_extras WHERE plan_extras.plan_id = subscriptions.plan_id))",
    ),
    (
        "plan_name",
        "(SELECT name FROM plans WHERE plans.id = subscriptions.plan_id)",
    ),
    (
        "last_login_ip",
        "(SELECT ip FROM api_sessions WHERE api_sessions.user_id = users.id ORDER BY login_at DESC, id DESC LIMIT 1)",
    ),
    ("email_verified", "(users.email_verified_at IS NOT NULL)"),
];

/// An account as the admin page knows it: PHP's row of `v2_user` without the password's hash.
#[derive(Clone, Debug, db::FromRow, Serialize)]
pub struct Account {
    pub id: u64,
    pub name: String,
    pub email: String,
    pub email_verified: i64,
    pub invite_user_id: Option<i64>,
    pub telegram_id: Option<i64>,
    pub google_id: Option<String>,
    pub balance: i64,
    pub discount: Option<i64>,
    pub commission_type: i64,
    pub commission_rate: Option<i64>,
    pub commission_balance: i64,
    pub loyalty_points: i64,
    pub loyalty_streak: i64,
    pub loyalty_streak_order: i64,
    pub t: i64,
    pub u: i64,
    pub d: i64,
    pub total_used: i64,
    pub transfer_enable: i64,
    pub device_limit: Option<i64>,
    pub device_ids: Option<String>,
    pub device_count: i64,
    pub speed_limit: Option<i64>,
    pub banned: i64,
    pub is_admin: i64,
    pub is_staff: i64,
    pub last_login_at: Option<i64>,
    pub last_login_ip: Option<String>,
    pub uuid: Option<String>,
    pub token: Option<String>,
    pub group_id: Option<i64>,
    pub plan_id: Option<i64>,
    pub plan_name: Option<String>,
    pub auto_renewal: i64,
    pub remind_expire: i64,
    pub remind_traffic: i64,
    /// Nothing is "never".
    pub expired_at: Option<i64>,
    pub remarks: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Accounts to look for. Nothing is read before one of the asking methods.
#[derive(Clone)]
pub struct Search {
    rows: Builder,
    order: (&'static str, bool),
}

impl Search {
    pub fn everyone() -> Self {
        let owner = |table: &str| col(format!("{table}.user_id")).eq(col("users.id"));
        Self {
            rows: db::table("users")
                .left_join("user_profiles", owner("user_profiles"))
                .left_join("subscriptions", owner("subscriptions"))
                .left_join("access_keys", owner("access_keys"))
                .left_join("administrators", owner("administrators")),
            order: ("created_at", false),
        }
    }

    /// Those that every filter lets through.
    pub fn filtered(filters: &[Filter]) -> laravel::Result<Self> {
        let mut found = Self::everyone();
        for filter in filters {
            found = found.only(if filter.key == "invite_by_email" {
                invited_by(filter)?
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

    /// Those with this text in the address, the name or the number.
    pub fn containing(self, text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return self;
        }
        self.only(
            col("users.email").contains(text)
                | col("users.name").contains(text)
                | db::expr(db::raw!("CAST(users.id AS TEXT)")).contains(text),
        )
    }

    pub fn without_administrators(self) -> Self {
        self.only(col("administrators.id").is_null())
    }

    /// A reseller's customers: whom it invited, never staff.
    pub fn customers_of(self, reseller: u64) -> Self {
        self.without_administrators()
            .only(col("user_profiles.invite_user_id").eq(reseller as i64) & col("user_profiles.is_staff").eq(false))
    }

    /// In the order of this column; the newest first when nobody can sort by it.
    pub fn sorted(mut self, by: &str, ascending: bool) -> Self {
        self.order = match filters::find(&COLUMNS, by) {
            Some(column) => (column.name, ascending),
            None => ("created_at", ascending),
        };
        self
    }

    /// The accounts themselves, in order. Accounts that are equal in it go by their number, so that
    /// none is on two pages or on none.
    fn ordered(&self) -> Builder {
        let (name, ascending) = self.order;
        let column = filters::find(&COLUMNS, name).map_or_else(|| col("users.id"), Column::expr);
        let rows = self.rows.clone();
        if ascending {
            rows.order_by(column.asc()).order_by(col("users.id").asc())
        } else {
            rows.order_by(column.desc()).order_by(col("users.id").desc())
        }
    }

    pub async fn count(&self) -> laravel::Result<u64> {
        self.rows.count().await
    }

    pub async fn ids(&self) -> laravel::Result<Vec<u64>> {
        self.ordered().pluck("users.id").await
    }

    pub async fn emails(&self) -> laravel::Result<Vec<String>> {
        self.ordered().pluck("users.email").await
    }

    pub async fn get(&self) -> laravel::Result<Vec<Account>> {
        self.ordered().select(everything()).get().await
    }

    /// The accounts of one page, counted from 1.
    pub async fn page(&self, page: u64, size: u64) -> laravel::Result<Vec<Account>> {
        // Their numbers first: sorting everything about every account costs as much as the search.
        let ids: Vec<u64> = self
            .ordered()
            .offset(page.max(1).saturating_sub(1).saturating_mul(size))
            .limit(size)
            .pluck("users.id")
            .await?;
        let mut rows: HashMap<u64, Account> = Self::everyone()
            .only(col("users.id").is_in(ids.iter().map(|id| *id as i64).collect::<Vec<_>>()))
            .rows
            .select(everything())
            .get::<Account>()
            .await?
            .into_iter()
            .map(|account| (account.id, account))
            .collect();
        Ok(ids.iter().filter_map(|id| rows.remove(id)).collect())
    }

    /// Block every account found and sign it out everywhere. Administrators are not blocked with
    /// others, whatever the filter says. Returns how many were not blocked before.
    pub async fn block(&self) -> laravel::Result<u64> {
        let found = self.clone().without_administrators();
        let now = laravel::now().timestamp();
        let second = now.as_second();
        db::transaction(async |_| {
            let bare = found.clone().only(col("user_profiles.id").is_null()).ids().await?;
            for id in bare {
                auth_api::ensure_profile(id).await?;
            }
            let ids = serde_json::to_string(&found.ids().await?)?;
            let blocked = db::query!(
                "UPDATE user_profiles SET banned = 1, updated_at = {now} \
                 WHERE banned = 0 AND user_id IN (SELECT value FROM json_each({ids}))"
            )
            .update()
            .await?;
            db::query!(
                "UPDATE api_sessions SET revoked_at = {second} \
                 WHERE revoked_at IS NULL AND user_id IN (SELECT value FROM json_each({ids}))"
            )
            .update()
            .await?;
            Ok(blocked)
        })
        .await
    }
}

fn everything() -> Vec<db::Selection> {
    let searched = COLUMNS.iter().map(|column| column.expr().alias(column.name));
    let details = DETAILS
        .iter()
        .map(|(name, sql)| db::expr(db::raw!(AssertSqlSafe(*sql))).alias(*name));
    searched.chain(details).collect()
}

/// Those invited by the first account whose address is the one asked for, as in PHP.
fn invited_by(filter: &Filter) -> laravel::Result<Condition> {
    let inviter = db::table("users as inviters")
        .filter(filter.compare(col("inviters.email"), Kind::Text)?)
        .order_by("inviters.id")
        .limit(1)
        .select(["inviters.id"]);
    Ok(db::raw!("user_profiles.invite_user_id = ({inviter})").into())
}

pub async fn find(id: u64) -> laravel::Result<Option<Account>> {
    Search::everyone()
        .only(col("users.id").eq(id as i64))
        .rows
        .select(everything())
        .first()
        .await
}

/// Accounts as rows of the admin page's list, with their devices online and their links.
pub async fn rows(accounts: &[Account]) -> laravel::Result<Vec<Value>> {
    let links = Links::load().await?;
    let mut online = online(accounts).await?;
    let mut rows = Vec::with_capacity(accounts.len());
    for account in accounts {
        let (count, places) = online.remove(&account.id).unwrap_or_default();
        let mut row = json!(account);
        row["alive_ip"] = json!(count);
        row["ips"] = json!(places);
        row["subscribe_url"] = json!(match &account.token {
            Some(token) => Some(links.url(account.id, token).await?),
            None => None,
        });
        rows.push(row);
    }
    Ok(rows)
}

/// How many devices each account has online, and where from: `address_kindNode`, as PHP writes it.
async fn online(accounts: &[Account]) -> laravel::Result<HashMap<u64, (usize, String)>> {
    let ids: Vec<i64> = accounts.iter().map(|account| account.id as i64).collect();
    // A node reports every `server_push_interval` seconds; what it has not repeated is over.
    let interval = settings::get_i64("server_push_interval", 60).await?.max(10);
    let since = laravel::now().timestamp().as_second() - interval.saturating_add(40).max(100);
    let by_address = settings::get_i64("device_limit_mode", 0).await? == 1;
    let reports: Vec<(u64, u64, String, String)> = db::table("node_alive_users")
        .join("nodes", col("nodes.id").eq(col("node_alive_users.node_id")))
        .filter(col("node_alive_users.user_id").is_in(ids) & col("node_alive_users.updated_at_ts").ge(since))
        .order_by("node_alive_users.node_id")
        .select([
            "node_alive_users.user_id",
            "nodes.id",
            "nodes.protocol",
            "node_alive_users.ips_json",
        ])
        .get()
        .await?;
    let mut places: BTreeMap<u64, Vec<(String, String)>> = BTreeMap::new();
    for (user, node, kind, addresses) in reports {
        let addresses: Vec<String> = serde_json::from_str(&addresses).unwrap_or_default();
        for address in addresses {
            let address = address.split('_').next().unwrap_or_default().to_owned();
            places.entry(user).or_default().push((address, format!("{kind}{node}")));
        }
    }
    Ok(places
        .into_iter()
        .map(|(user, places)| {
            let count = if by_address {
                places.iter().map(|(address, _)| address).collect::<BTreeSet<_>>().len()
            } else {
                places.len()
            };
            let text = places
                .iter()
                .map(|(address, node)| format!("{address}_{node}"))
                .collect::<Vec<_>>();
            (user, (count, text.join(", ")))
        })
        .collect())
}

/// What a spreadsheet opens as Persian text and not as gibberish.
const BOM: char = '\u{feff}';

/// The accounts as a file for a spreadsheet, with PHP's columns.
pub async fn csv(accounts: &[Account]) -> laravel::Result<String> {
    let links = Links::load().await?;
    let mut file = String::from(BOM);
    file.push_str(
        "ایمیل,موجودی,پورسانت معرفی,کل ترافیک,محدودیت دستگاه,ترافیک باقی‌مانده,زمان انقضای بسته,پلن اشتراک,آدرس اشتراک\r\n",
    );
    for account in accounts {
        let link = match &account.token {
            Some(token) => links.url(account.id, token).await?,
            None => String::new(),
        };
        let fields = [
            cell(&account.email),
            account.balance.to_string(),
            account.commission_balance.to_string(),
            gigabytes(account.transfer_enable),
            account.device_limit.map(|limit| limit.to_string()).unwrap_or_default(),
            gigabytes(account.transfer_enable - account.total_used),
            end(account.expired_at),
            cell(account.plan_name.as_deref().unwrap_or("بدون اشتراک")),
            cell(&link),
        ];
        file.push_str(&fields.join(","));
        file.push_str("\r\n");
    }
    Ok(file)
}

/// An account that was just made, for the file the administrator keeps: the password is nowhere else.
pub struct Made {
    pub email: String,
    pub password: String,
    pub expired_at: Option<i64>,
    pub created_at: i64,
    pub key: AccessKey,
}

pub async fn csv_of_made(made: &[Made]) -> laravel::Result<String> {
    let links = Links::load().await?;
    let mut file = String::from(BOM);
    file.push_str("نام کاربری,رمز عبور,زمان انقضا,UUID,زمان ساخت,آدرس اشتراک\r\n");
    for account in made {
        let fields = [
            cell(&account.email),
            cell(&account.password),
            end(account.expired_at),
            account.key.uuid.clone(),
            calendar::date_time(account.created_at),
            cell(&links.url(account.key.user_id, &account.key.token).await?),
        ];
        file.push_str(&fields.join(","));
        file.push_str("\r\n");
    }
    Ok(file)
}

fn end(expired_at: Option<i64>) -> String {
    expired_at.map_or_else(|| "دائمی".to_owned(), calendar::date_time)
}

fn gigabytes(bytes: i64) -> String {
    let text = format!("{:.6}", bytes as f64 / 1_073_741_824.0);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}

/// A text as one cell. People choose their own addresses, and a spreadsheet runs what starts like a
/// formula.
pub fn cell(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ");
    let text = if text.starts_with(['=', '+', '-', '@', '\t']) {
        format!("'{text}")
    } else {
        text
    };
    if text.contains([',', '"', ';']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}
