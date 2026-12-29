use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema().create("plans", |t| {
        t.id();
        t.string("name");
        t.big_integer("quota_gib");
        t.integer("months");
        t.big_integer("price");
        t.boolean("enabled");
        t.timestamps();
    }).await?;
    tx.schema().create("orders", |t| {
        t.id();
        t.foreign_id("user_id").constrained();
        t.foreign_id("plan_id").constrained();
        t.string("name");
        t.big_integer("amount");
        t.string("status");
        t.timestamps();
    }).await?;
    tx.query("CREATE UNIQUE INDEX orders_pending ON orders(user_id) WHERE status='pending'").statement().await?;
    tx.schema().create("postings", |t| {
        t.id();
        t.foreign_id("user_id").constrained();
        t.big_integer("amount");
        t.string("reference").unique();
        t.timestamps();
    }).await?;
    tx.query("CREATE INDEX wallet_history ON postings(user_id,id)").statement().await?;
    tx.schema().create("subscriptions",|t|{
        t.id();
        t.foreign_id("user_id").unique().constrained();
        t.foreign_id("plan_id").constrained();
        t.big_integer("expires");
        t.big_integer("quota_bytes");
        t.big_integer("used_bytes");
        t.timestamps();
    }).await
}
