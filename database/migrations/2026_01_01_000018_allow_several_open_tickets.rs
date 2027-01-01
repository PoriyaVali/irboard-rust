use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // An answer opens a closed ticket again and a withdrawal of commission opens one of its own,
    // whether or not another is open. Customers still open one at a time (`services::tickets`).
    tx.query("DROP INDEX IF EXISTS tickets_one_open").statement().await?;
    // The admin's list is in the order of what happened last.
    tx.query("CREATE INDEX IF NOT EXISTS tickets_updated_at_index ON tickets(updated_at)")
        .statement()
        .await?;
    Ok(())
}
