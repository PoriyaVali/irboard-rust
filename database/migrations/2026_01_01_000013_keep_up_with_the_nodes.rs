use laravel::db::Transaction;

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

    Ok(())
}
