use laravel::db::Transaction;

/// What PHP Irboard's store has beside the columns of 000006: the number of units from which the
/// store says how few are left, and what an administrator writes to the buyer.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("products", |t| {
            t.integer("low_stock").default(3);
        })
        .await?;
    tx.schema()
        .alter("product_deliveries", |t| {
            t.text("note").nullable();
            t.index(["status"]);
        })
        .await?;
    Ok(())
}
