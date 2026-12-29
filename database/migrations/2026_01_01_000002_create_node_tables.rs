use laravel::db::Transaction;
pub async fn migrate(tx:&mut Transaction<'_>)->laravel::Result<()>{
    tx.query("ALTER TABLE subscriptions ADD COLUMN uploaded BIGINT NOT NULL DEFAULT 0").statement().await?;
    tx.schema().create("nodes",|t|{
        t.id();
        t.foreign_id("plan_id").constrained();
        t.string("name");
        t.string("protocol");
        t.string("host");
        t.integer("port");
        t.string("secret_hash").unique();
        t.boolean("enabled");
        t.big_integer("seen");
        t.timestamps();
    }).await?;
    tx.schema().create("access_keys",|t|{
        t.id();
        t.foreign_id("user_id").unique().constrained();
        t.string("token").unique();
        t.string("uuid").unique();
        t.timestamps();
    }).await?;
    tx.schema().create("traffic_reports",|t|{
        t.id();
        t.foreign_id("node_id").constrained();
        t.string("receipt").unique();
        t.string("digest");
        t.timestamps();
    }).await?;
    tx.schema().create("traffic_logs",|t|{
        t.id();
        t.foreign_id("node_id").constrained();
        t.foreign_id("user_id").constrained();
        t.big_integer("uploaded");
        t.big_integer("downloaded");
        t.big_integer("day");
        t.timestamps();
    }).await?;
    tx.query("CREATE UNIQUE INDEX user_traffic_by_node ON traffic_logs(user_id,node_id,day)").statement().await?;
    tx.query("CREATE INDEX subscriptions_by_plan ON subscriptions(plan_id,expires)").statement().await?;
    Ok(())
}
