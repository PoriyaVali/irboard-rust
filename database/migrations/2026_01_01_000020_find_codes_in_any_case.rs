use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // People type a code in the letters they like (`services::codes`).
    for table in ["coupons", "giftcards", "invite_codes"] {
        tx.query(laravel::db::AssertSqlSafe(format!(
            "CREATE INDEX IF NOT EXISTS {table}_code_in_any_case ON {table}(code COLLATE NOCASE)"
        )))
        .statement()
        .await?;
    }
    Ok(())
}
