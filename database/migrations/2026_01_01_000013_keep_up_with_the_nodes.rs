use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // When an account last used a node, 0 for never: `t` in PHP Irboard's v2_user.
    tx.schema()
        .alter("subscriptions", |t| {
            t.big_integer("online_at").default(0);
        })
        .await?;

    Ok(())
}
