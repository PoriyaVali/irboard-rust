use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // Rows other accounts, or the panel's totals, still read when an account is deleted: they stay
    // under its number (`services::user_removal`), so they must not insist on the account.
    tx.schema()
        .alter("card_payments", |t| t.drop_foreign(["user_id"]))
        .await?;
    tx.schema()
        .alter("commission_logs", |t| {
            t.drop_foreign(["invite_user_id"]);
            t.drop_foreign(["user_id"]);
        })
        .await?;
    tx.schema()
        .alter("product_deliveries", |t| t.drop_foreign(["user_id"]))
        .await?;
    tx.schema()
        .alter("reseller_logs", |t| {
            t.drop_foreign(["staff_id"]);
            t.drop_foreign(["user_id"]);
        })
        .await?;
    tx.schema()
        .alter("ticket_messages", |t| t.drop_foreign(["user_id"]))
        .await?;
    tx.schema()
        .alter("traffic_logs", |t| t.drop_foreign(["user_id"]))
        .await?;
    tx.schema()
        .alter("user_group_usages", |t| t.drop_foreign(["user_id"]))
        .await?;

    // An account's rows are looked up by its number, by its pages and when it is deleted: SQLite
    // read these tables from end to end for each of them.
    for sql in [
        "CREATE INDEX IF NOT EXISTS card_payments_user_id_index ON card_payments(user_id)",
        "CREATE INDEX IF NOT EXISTS coupon_usages_user_id_index ON coupon_usages(user_id)",
        "CREATE INDEX IF NOT EXISTS giftcard_usages_user_id_index ON giftcard_usages(user_id)",
        "CREATE INDEX IF NOT EXISTS invite_codes_user_id_index ON invite_codes(user_id)",
        "CREATE INDEX IF NOT EXISTS music_uploads_user_id_index ON music_uploads(user_id)",
        "CREATE INDEX IF NOT EXISTS node_alive_users_user_id_index ON node_alive_users(user_id)",
        "CREATE INDEX IF NOT EXISTS orders_user_id_index ON orders(user_id)",
        "CREATE INDEX IF NOT EXISTS product_deliveries_user_id_index ON product_deliveries(user_id)",
        "CREATE INDEX IF NOT EXISTS quick_login_tokens_user_id_index ON quick_login_tokens(user_id)",
        "CREATE INDEX IF NOT EXISTS telegram_link_codes_user_id_index ON telegram_link_codes(user_id)",
        "CREATE INDEX IF NOT EXISTS tickets_user_id_index ON tickets(user_id)",
    ] {
        tx.query(sql).statement().await?;
    }

    Ok(())
}
