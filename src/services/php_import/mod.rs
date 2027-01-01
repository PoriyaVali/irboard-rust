//! Moves a panel of PHP Irboard here, out of the file `scripts/export_php_irboard.py` makes of it.
//!
//! Everything keeps the number it has in PHP, so the file goes into an empty panel; nodes alone may get another id
//! (`services::node_numbers`). All of it is one transaction: a file that cannot be brought over completely changes
//! nothing, and a dry run does the same work and takes it back.
//!
//! A row that has no place here, or cannot come over as it is, never stops the import: [`Report`] names it.

/// Brings over the rows of a table that become one row of `$model` each; a row the closure answers None for has to be
/// reported by it.
macro_rules! copy {
    ($dump:expr, $report:expr, $table:expr, $model:ident, |$row:ident| $make:expr) => {{
        let mut rows = $dump.rows($table)?;
        while let Some(batch) = rows.batch()? {
            let new: Vec<_> = batch.iter().filter_map(|$row| $make).collect();
            $report.came($table, new.len());
            $model::insert(new).await?;
        }
    }};
}

mod accounts;
mod catalogue;
mod config;
mod content;
mod dump;
mod gifts;
mod history;
mod nodes;
mod orders;
mod report;
mod seal;

use crate::{
    http::middleware::secure_path::SECURE_PATH_CACHE_KEY,
    services::{payments::proxy, subscription_links},
};
use dump::Dump;
use gifts::FromOrders;
use laravel::{
    cache,
    db::{self, AssertSqlSafe},
};
pub use report::Report;
use seal::Key;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Does everything and takes it back.
    pub dry_run: bool,
    /// Empties this panel first.
    pub replace: bool,
}

/// What is here already, for the rows that refer to it.
struct Known {
    now: i64,
    users: HashSet<u64>,
    /// Who invited an account.
    inviters: HashMap<u64, u64>,
    plans: HashMap<u64, PlanTerms>,
    groups: HashSet<u64>,
    products: HashSet<u64>,
    /// The id of a node by its kind and number.
    nodes: BTreeMap<(String, i64), u64>,
}

struct PlanTerms {
    name: String,
}

const NO_ACCOUNT: &str = "حسابش حذف شده است";

/// Rows that are written together.
const AT_ONCE: usize = 500;

impl Known {
    fn node(&self, kind: &str, number: i64) -> Option<u64> {
        self.nodes.get(&(kind.to_owned(), number)).copied()
    }

    /// How many invitations lie between an account and somebody who earned with its order; commissions go three deep.
    fn level(&self, user_id: u64, inviter: u64) -> i32 {
        let mut of = user_id;
        for level in 1..=3 {
            match self.inviters.get(&of) {
                Some(next) if *next == inviter => return level,
                Some(next) => of = *next,
                None => break,
            }
        }
        1
    }
}

fn parts<T>(rows: Vec<T>) -> impl Iterator<Item = Vec<T>> {
    let mut rows = rows.into_iter();
    std::iter::from_fn(move || {
        let part: Vec<T> = rows.by_ref().take(AT_ONCE).collect();
        (!part.is_empty()).then_some(part)
    })
}

/// Brings the panel in the file over and tells what became of every row.
pub async fn run(path: &Path, options: Options) -> laravel::Result<Report> {
    let dump = Dump::open(path)?;
    let mut all = db::begin().await?;
    let mut report = match all.scope(async |_| bring(&dump, options.replace).await).await {
        Ok(report) if !options.dry_run => report,
        other => {
            all.rollback().await?;
            return other;
        }
    };
    all.commit().await?;
    let folder = laravel::config().app.resource_path("rules");
    put_rules(&folder, dump.head("rules"), &mut report);
    // What a running panel remembers of the settings it had.
    for key in [
        SECURE_PATH_CACHE_KEY,
        subscription_links::PATH_CACHE,
        proxy::KEY_CACHE,
        proxy::HEALTH_CACHE,
    ] {
        let _ = cache::forget(key).await;
    }
    Ok(report)
}

async fn bring(dump: &Dump, replace: bool) -> laravel::Result<Report> {
    let mut report = Report::default();
    make_room(replace, &mut report).await?;
    let mut known = Known {
        now: laravel::now().timestamp().as_second(),
        users: HashSet::new(),
        inviters: HashMap::new(),
        plans: HashMap::new(),
        groups: HashSet::new(),
        products: HashSet::new(),
        nodes: BTreeMap::new(),
    };
    let key = Key::of(dump.head("env")["APP_KEY"].as_str().unwrap_or(""));
    let from_orders = FromOrders::read(dump)?;

    config::bring(dump, known.now, &mut report).await?;
    catalogue::bring_groups(dump, &mut known, &mut report).await?;
    catalogue::bring_plans(dump, &mut known, &mut report).await?;
    raise("plans", from_orders.highest_plan).await?;
    accounts::bring(dump, &mut known, &mut report).await?;
    accounts::bring_belongings(dump, &known, &mut report).await?;
    nodes::bring(dump, &mut known, &mut report).await?;
    catalogue::bring_payments(dump, &mut report).await?;
    catalogue::bring_coupons(dump, &known, &from_orders, &mut report).await?;
    catalogue::bring_gift_cards(dump, &known, &mut report).await?;
    catalogue::bring_products(dump, &mut known, &key, &mut report).await?;
    orders::bring(dump, &known, &mut report).await?;
    orders::bring_payments(dump, &mut report).await?;
    orders::bring_reserved(dump, &known, &mut report).await?;
    orders::bring_deliveries(dump, &known, &key, &mut report).await?;
    orders::bring_ledgers(dump, &known, &mut report).await?;
    orders::cancel_extra_waiting(dump, &known, &mut report).await?;
    content::bring_tickets(dump, &known, &mut report).await?;
    content::bring_texts(dump, &mut report).await?;
    content::bring_bot(dump, &mut report).await?;
    content::bring_music(dump, &known, &mut report).await?;
    content::bring_agents(dump, &mut report).await?;
    content::bring_store(dump, &mut report).await?;
    history::bring_statistics(dump, &known, &mut report).await?;
    history::bring_logs(dump, &mut report).await?;
    for (table, places) in NAMED_IN {
        let highest = AssertSqlSafe(format!("SELECT coalesce(max(number), 0) FROM ({places})"));
        let highest: Option<i64> = db::default_connection()?.query(highest).scalar().await?;
        raise(table, highest.unwrap_or(0).unsigned_abs()).await?;
    }
    for (table, rows) in dump.tables() {
        report.close(table, rows);
    }
    to_do(dump, &mut report);
    Ok(report)
}

/// The count by which running panels notice that somebody's access has changed. It only ever grows.
const CHANGES: &str = "access_changes";

/// Tables a panel writes to before anybody uses it, besides the settings, which the file brings as well.
const OWN: [&str; 17] = [
    CHANGES,
    "api_sessions",
    "audit_logs",
    "cache",
    "cache_locks",
    "daily_stats",
    "failed_jobs",
    "job_batch_jobs",
    "job_batches",
    "jobs",
    "mail_logs",
    "migrations",
    "mirror_exports",
    "node_alive_users",
    "sessions",
    "settings",
    "traffic_reports",
];

/// What an admin knows a panel by; of the other tables only their number is told.
const KNOWN_BY: [(&str, &str); 6] = [
    ("users", "حساب"),
    ("orders", "سفارش"),
    ("plans", "پلن"),
    ("nodes", "نود"),
    ("payments", "روش پرداخت"),
    ("tickets", "تیکت"),
];

/// PHP's numbers have to be free here: only an empty panel can take them, or one that is emptied for it.
async fn make_room(replace: bool, report: &mut Report) -> laravel::Result<()> {
    let tables: Vec<(String,)> = db::query!(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name <> 'migrations' \
         ORDER BY name"
    )
    .select_as()
    .await?;
    let (mut filled, mut others) = (Vec::new(), 0);
    for (table,) in tables.iter().filter(|(table,)| !OWN.contains(&table.as_str())) {
        let rows = db::table(table.as_str()).count().await?;
        match KNOWN_BY.iter().position(|(known, _)| known == table) {
            _ if rows == 0 => {}
            Some(at) => filled.push((at, format!("{rows} {}", KNOWN_BY[at].1))),
            None => others += 1,
        }
    }
    filled.sort();
    let mut filled: Vec<String> = filled.into_iter().map(|(_, what)| what).collect();
    if others > 0 {
        filled.push(format!("{others} جدول دیگر"));
    }
    if !filled.is_empty() {
        let filled = filled.join("، ");
        if !replace {
            return Err(laravel::abort_with(
                422,
                format!(
                    "این پنل خالی نیست ({filled}). شماره‌های نسخهٔ PHP فقط در پنل خالی سر جای خود می‌مانند. اگر \
                     همهٔ اطلاعات این پنل باید پاک شود و اطلاعات فایل جای آن را بگیرد، دستور را با --replace اجرا کنید."
                ),
            ));
        }
        report.note(format!("اطلاعات پیشین این پنل پاک شد ({filled})."));
    }
    if replace {
        db::query!("PRAGMA defer_foreign_keys = ON").statement().await?;
        for (table,) in tables.iter().filter(|(table,)| table != CHANGES) {
            db::table(table.as_str()).delete().await?;
        }
        db::query!("DELETE FROM sqlite_sequence WHERE name NOT IN ('migrations', {CHANGES})")
            .delete()
            .await?;
    } else {
        // The days PHP has are more than those a panel nobody used has counted.
        db::table("daily_stats").delete().await?;
    }
    Ok(())
}

/// Where rows name others that may be gone: a new account, say, must not get the number of a deleted one, whose
/// payments and messages are still here.
const NAMED_IN: [(&str, &str); 7] = [
    (
        "users",
        "SELECT max(user_id) AS number FROM card_payments UNION ALL SELECT max(user_id) FROM commission_logs \
         UNION ALL SELECT max(invite_user_id) FROM commission_logs UNION ALL SELECT max(user_id) FROM payment_tracks \
         UNION ALL SELECT max(user_id) FROM product_deliveries UNION ALL SELECT max(staff_id) FROM reseller_logs \
         UNION ALL SELECT max(user_id) FROM reseller_logs UNION ALL SELECT max(user_id) FROM ticket_messages \
         UNION ALL SELECT max(user_id) FROM traffic_logs UNION ALL SELECT max(user_id) FROM user_group_usages \
         UNION ALL SELECT max(invite_user_id) FROM user_profiles UNION ALL SELECT max(invite_user_id) FROM order_extras \
         UNION ALL SELECT max(owner_user_id) FROM coupons \
         UNION ALL SELECT max(value) FROM device_bans, json_each(banned_user_ids)",
    ),
    (
        "orders",
        "SELECT max(order_id) AS number FROM card_payments UNION ALL SELECT max(order_id) FROM payment_tracks \
         UNION ALL SELECT max(order_id) FROM product_deliveries UNION ALL SELECT max(order_id) FROM product_items \
         UNION ALL SELECT max(order_id) FROM loyalty_logs UNION ALL SELECT max(order_id) FROM reserved_plans",
    ),
    (
        "server_groups",
        "SELECT max(group_id) AS number FROM plan_extras UNION ALL SELECT max(group_id) FROM user_profiles \
         UNION ALL SELECT max(CAST(value AS INTEGER)) FROM node_extras, json_each(group_ids)",
    ),
    (
        "server_routes",
        "SELECT max(CAST(value AS INTEGER)) AS number FROM node_extras, json_each(route_ids)",
    ),
    (
        "coupons",
        "SELECT max(coupon_id) AS number FROM order_extras UNION ALL SELECT max(gift_coupon_id) FROM order_extras",
    ),
    ("payments", "SELECT max(payment_id) AS number FROM order_extras"),
    ("products", "SELECT max(product_id) AS number FROM order_extras"),
];

/// The next row of a table gets a number above this one.
async fn raise(table: &str, number: u64) -> laravel::Result<()> {
    let number = i64::try_from(number).unwrap_or(0);
    db::query!(
        "INSERT INTO sqlite_sequence (name, seq) SELECT {table}, 0 \
         WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = {table})"
    )
    .insert()
    .await?;
    db::query!("UPDATE sqlite_sequence SET seq = max(seq, {number}) WHERE name = {table}")
        .update()
        .await?;
    Ok(())
}

/// What lies outside the database and has to be seen to by hand.
fn to_do(dump: &Dump, report: &mut Report) {
    for (table, files) in [
        (
            "v2_music_track",
            "پوشه‌های public/music/t و public/music/c نسخهٔ PHP (آهنگ‌ها و تصویرها) را در همان مسیر این پنل کپی کنید.",
        ),
        (
            "store",
            "پوشهٔ public/app-files نسخهٔ PHP (فایل‌ها و تصویرهای فروشگاه) را در همان مسیر این پنل کپی کنید.",
        ),
        (
            "v2_card_payments",
            "پوشهٔ storage/app/card-receipts نسخهٔ PHP (رسیدهای کارت‌به‌کارت) را در storage/app/private/card-receipts \
             این پنل کپی کنید.",
        ),
    ] {
        if report.count(table) > 0 {
            report.note(files);
        }
    }
    if let Some(rules) = dump.head("rules").as_object()
        && !rules.is_empty()
    {
        report.came("rules", rules.len());
    }
    if dump.head("config")["telegram_bot_token"]
        .as_str()
        .is_some_and(|token| !token.is_empty())
    {
        report.note("وب‌هوک ربات تلگرام را پس از انتقال دامنه، از تنظیمات تلگرام همین پنل دوباره ثبت کنید.");
    }
    if let Some(left) = dump.head("left_out").as_array()
        && !left.is_empty()
    {
        let left: Vec<&str> = left.iter().filter_map(Value::as_str).collect();
        report.note(format!("این جدول‌ها در فایل خروجی نیستند: {}", left.join("، ")));
    }
}

/// The admin's own templates for what clients get, which PHP has beside its own. A file of the same name that says
/// something else stays as `….old`.
fn put_rules(folder: &Path, rules: &Value, report: &mut Report) {
    for (name, text) in rules.as_object().into_iter().flatten() {
        let (Some(text), false) = (text.as_str(), name.contains(['/', '\\'])) else {
            continue;
        };
        let path = folder.join(name);
        let written = match std::fs::read(&path) {
            Ok(present) if present == text.as_bytes() => Ok(()),
            Ok(_) => {
                std::fs::rename(&path, folder.join(format!("{name}.old"))).and_then(|()| std::fs::write(&path, text))
            }
            Err(_) => std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, text)),
        };
        if let Err(error) = written {
            report.note(format!(
                "فایل {} نوشته نشد ({error})؛ آن را خودتان کپی کنید.",
                path.display()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn templates_of_the_admin_replace_ours_and_keep_them() -> std::io::Result<()> {
        let folder = std::env::temp_dir().join(format!("irboard-rules-{}", uuid::Uuid::new_v4()));
        let rules = json!({"custom.clash.yaml": "theirs", "../outside.yaml": "x", "no text": 7});
        let mut report = Report::default();
        put_rules(&folder, &rules, &mut report);
        let read = |name: &str| std::fs::read_to_string(folder.join(name));
        assert_eq!(read("custom.clash.yaml")?, "theirs");
        // The same once more changes nothing; something else than what is there puts that aside.
        put_rules(&folder, &rules, &mut report);
        assert!(read("custom.clash.yaml.old").is_err());
        std::fs::write(folder.join("custom.clash.yaml"), "ours")?;
        put_rules(&folder, &rules, &mut report);
        assert_eq!(
            (read("custom.clash.yaml")?, read("custom.clash.yaml.old")?),
            ("theirs".into(), "ours".into())
        );
        assert_eq!(std::fs::read_dir(&folder)?.count(), 2);
        assert!(!folder.join("../outside.yaml").exists());
        assert_eq!(
            report.lines().len(),
            Report::default().lines().len(),
            "nothing went wrong"
        );
        std::fs::remove_dir_all(&folder)
    }
}
