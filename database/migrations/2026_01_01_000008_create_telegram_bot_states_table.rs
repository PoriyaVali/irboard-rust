use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("telegram_bot_states", |t| {
            t.id();
            t.big_integer("telegram_id").unique();
            t.big_integer("user_id").nullable().index();
            t.string("step").default("");
            t.text("data_json").default("{}");
            t.integer("test_count").default(0);
            t.timestamps();
        })
        .await?;
    Ok(())
}
