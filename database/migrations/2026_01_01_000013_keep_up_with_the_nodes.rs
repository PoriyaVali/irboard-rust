use laravel::db::{AssertSqlSafe, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // When an account last used a node, 0 for never: `t` in PHP Irboard's v2_user.
    tx.schema()
        .alter("subscriptions", |t| {
            t.big_integer("online_at").default(0);
        })
        .await?;

    // Traffic is kept as the nodes counted it, beside the rate it was counted at, like in
    // v2_stat_user. What is there was multiplied already.
    tx.schema()
        .alter("traffic_logs", |t| {
            t.string("rate").default("1.00");
        })
        .await?;
    // A node repeats a report with the same contents: its name is enough to know it.
    tx.schema()
        .alter("traffic_reports", |t| {
            t.drop_column("digest");
        })
        .await?;
    for sql in [
        "DROP INDEX IF EXISTS user_traffic_by_node",
        "CREATE UNIQUE INDEX user_traffic_by_node ON traffic_logs(user_id, node_id, day, rate)",
        "CREATE INDEX node_extras_parent_id_index ON node_extras(parent_id)",
    ] {
        tx.query(sql).statement().await?;
    }

    count_changes_of_access(tx).await
}

/// One number that goes up whenever something is written that decides who may use a node and with what
/// limits, whoever writes it: the panel keeps the nodes' user lists until then
/// (`services::nodes::users`). Traffic counts only when it uses up a plan, and money only when a wallet
/// somebody pays a bought group from runs dry or is filled again.
async fn count_changes_of_access(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // The number is the last one this table gave out, in `sqlite_sequence`. The row that is refused
    // takes one too, and it is no row written: a statement's count of rows stays what it was. An
    // UPDATE in the triggers would be counted with the rows of every statement that fires them.
    for sql in [
        "CREATE TABLE access_changes (id INTEGER PRIMARY KEY AUTOINCREMENT, one INTEGER NOT NULL UNIQUE)",
        "INSERT INTO access_changes (one) VALUES (1)",
    ] {
        tx.query(sql).statement().await?;
    }
    for (table, columns, when) in [
        (
            "subscriptions",
            "user_id, plan_id, expires, quota_bytes, used_bytes",
            "OLD.user_id <> NEW.user_id OR OLD.plan_id <> NEW.plan_id OR OLD.expires <> NEW.expires \
             OR (OLD.used_bytes < OLD.quota_bytes) <> (NEW.used_bytes < NEW.quota_bytes)",
        ),
        (
            "access_keys",
            "user_id, uuid",
            "OLD.user_id <> NEW.user_id OR OLD.uuid <> NEW.uuid",
        ),
        (
            "user_profiles",
            "user_id, banned, group_id, speed_limit, device_limit",
            "OLD.user_id <> NEW.user_id OR OLD.banned <> NEW.banned OR OLD.group_id IS NOT NEW.group_id \
             OR OLD.speed_limit <> NEW.speed_limit OR OLD.device_limit <> NEW.device_limit",
        ),
        (
            "plan_extras",
            "plan_id, group_id",
            "OLD.plan_id <> NEW.plan_id OR OLD.group_id IS NOT NEW.group_id",
        ),
        (
            "user_groups",
            "user_id, group_id, is_paid, expired_at",
            "OLD.user_id <> NEW.user_id OR OLD.group_id <> NEW.group_id OR OLD.is_paid <> NEW.is_paid \
             OR OLD.expired_at IS NOT NEW.expired_at",
        ),
        (
            "server_groups",
            "addon_enabled, price_per_gb",
            "(OLD.addon_enabled AND OLD.price_per_gb > 0) <> (NEW.addon_enabled AND NEW.price_per_gb > 0)",
        ),
        (
            "postings",
            "user_id, amount",
            "EXISTS (SELECT 1 FROM user_groups WHERE user_id IN (OLD.user_id, NEW.user_id) AND is_paid) \
             AND (OLD.user_id <> NEW.user_id OR (SELECT (SUM(amount) > 0) <> (SUM(amount) - NEW.amount + OLD.amount > 0) \
                 FROM postings WHERE user_id = NEW.user_id))",
        ),
    ] {
        watch(tx, table, &format!("UPDATE OF {columns}"), when).await?;
        let (added, gone) = match table {
            "postings" => (
                "EXISTS (SELECT 1 FROM user_groups WHERE user_id = NEW.user_id AND is_paid) \
                 AND (SELECT (SUM(amount) > 0) <> (SUM(amount) - NEW.amount > 0) \
                     FROM postings WHERE user_id = NEW.user_id)",
                "EXISTS (SELECT 1 FROM user_groups WHERE user_id = OLD.user_id AND is_paid)",
            ),
            _ => ("true", "true"),
        };
        watch(tx, table, "INSERT", added).await?;
        watch(tx, table, "DELETE", gone).await?;
    }
    Ok(())
}

async fn watch(tx: &mut Transaction<'_>, table: &str, event: &str, when: &str) -> laravel::Result<()> {
    let name = event.split(' ').next().unwrap_or_default().to_lowercase();
    let sql = format!(
        "CREATE TRIGGER access_changes_by_{name}_of_{table} AFTER {event} ON {table} WHEN {when} \
         BEGIN INSERT INTO access_changes (one) VALUES (1) ON CONFLICT (one) DO NOTHING; END"
    );
    tx.query(AssertSqlSafe(sql)).statement().await?;
    Ok(())
}
