use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("audit_logs", |t| {
            t.string("level").default("INFO");
            t.text("title").default("");
            t.string("host").default("");
            t.text("data").default("");
            t.text("context").default("");
            t.string("channel").default("app");
            t.index(["created_at"]);
            t.index(["level", "created_at"]);
            t.index(["channel", "created_at"]);
        })
        .await?;

    tx.schema()
        .alter("mail_logs", |t| {
            t.index(["created_at"]);
        })
        .await?;

    tx.schema()
        .alter("commission_logs", |t| {
            t.index(["invite_user_id"]);
            t.index(["created_at"]);
        })
        .await?;

    tx.schema()
        .alter("reseller_logs", |t| {
            t.index(["staff_id"]);
            t.index(["user_id"]);
        })
        .await?;

    tx.schema()
        .alter("traffic_logs", |t| {
            t.index(["day"]);
        })
        .await?;

    Ok(())
}
