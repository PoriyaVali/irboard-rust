use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema().create("tickets", |t| {
        t.id();
        t.foreign_id("user_id").constrained();
        t.string("subject");
        t.integer("level");
        t.boolean("closed");
        t.timestamps();
    }).await?;
    tx.query("CREATE UNIQUE INDEX tickets_one_open ON tickets(user_id) WHERE closed = 0").statement().await?;
    tx.schema().create("ticket_messages", |t| {
        t.id();
        t.foreign_id("ticket_id").constrained();
        t.foreign_id("user_id").constrained();
        t.text("message");
        t.timestamps();
    }).await?;
    tx.query("CREATE INDEX messages_thread ON ticket_messages(ticket_id, id)").statement().await?;
    tx.schema().create("administrators", |t| {
        t.id();
        t.foreign_id("user_id").unique().constrained();
        t.timestamps();
    }).await
}
