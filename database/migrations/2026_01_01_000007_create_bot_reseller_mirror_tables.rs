use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("telegram_link_codes", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.string("code_hash").unique();
            t.big_integer("expires_at");
            t.big_integer("used_at").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("bot_channels", |t| {
            t.id();
            t.string("chat_id").unique();
            t.string("title");
            t.text("invite_link");
            t.boolean("enabled");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("bot_texts", |t| {
            t.id();
            t.string("platform").unique();
            t.string("title");
            t.text("body");
            t.text("image_url").nullable();
            t.string("file_id").nullable();
            t.text("download_url").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("reseller_logs", |t| {
            t.id();
            t.foreign_id("staff_id").references("users");
            t.foreign_id("user_id").constrained();
            t.big_integer("plan_id");
            t.string("period");
            t.big_integer("original_price");
            t.big_integer("paid_price");
            t.integer("discount_percent");
            t.string("action");
            t.text("note");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("mirror_exports", |t| {
            t.id();
            t.foreign_id("user_id").unique().constrained();
            t.string("token_sha256");
            t.text("payload_json");
            t.big_integer("built_at");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("daily_stats", |t| {
            t.id();
            t.big_integer("day").unique();
            t.big_integer("order_count");
            t.big_integer("order_total");
            t.big_integer("commission_count");
            t.big_integer("commission_total");
            t.big_integer("paid_count");
            t.big_integer("paid_total");
            t.big_integer("register_count");
            t.big_integer("invite_count");
            t.big_integer("transfer_used_total");
            t.timestamps();
        })
        .await
}
