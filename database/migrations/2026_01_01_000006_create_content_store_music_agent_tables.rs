use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("notices", |t| {
            t.id();
            t.string("title");
            t.text("content");
            t.string("img_url").nullable();
            t.text("tags");
            t.boolean("show");
            t.string("target_email").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("knowledge_articles", |t| {
            t.id();
            t.string("language");
            t.string("category");
            t.string("title");
            t.text("body");
            t.integer("sort");
            t.boolean("show");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("products", |t| {
            t.id();
            t.string("name");
            t.string("category");
            t.text("description");
            t.string("icon").nullable();
            t.big_integer("price");
            t.string("delivery_mode");
            t.text("fields_json");
            t.text("unlimited_sealed").nullable();
            t.boolean("show");
            t.integer("sort");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("product_items", |t| {
            t.id();
            t.foreign_id("product_id").constrained();
            t.text("sealed_data");
            t.integer("status");
            t.big_integer("order_id").nullable();
            t.big_integer("reserved_at").nullable();
            t.big_integer("sold_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX product_items_stock ON product_items(product_id, status, id)")
        .statement()
        .await?;

    tx.schema()
        .create("product_deliveries", |t| {
            t.id();
            t.big_integer("order_id").unique();
            t.foreign_id("user_id").constrained();
            t.foreign_id("product_id").constrained();
            t.big_integer("item_id").nullable();
            t.text("sealed_data").nullable();
            t.integer("status");
            t.big_integer("delivered_at").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("app_catalog_items", |t| {
            t.id();
            t.string("slug").unique();
            t.string("category");
            t.string("category_title");
            t.string("name");
            t.text("description");
            t.string("icon").nullable();
            t.text("download_url");
            t.text("urls_json");
            t.string("version");
            t.string("size");
            t.text("platforms_json");
            t.boolean("external");
            t.boolean("show");
            t.integer("sort");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("app_banners", |t| {
            t.id();
            t.string("title");
            t.text("image_url");
            t.text("link_url").nullable();
            t.boolean("show");
            t.integer("sort");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("music_sections", |t| {
            t.id();
            t.string("name");
            t.string("icon");
            t.text("image").nullable();
            t.string("color").nullable();
            t.boolean("show");
            t.integer("sort");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("music_tracks", |t| {
            t.id();
            t.string("title");
            t.string("artist");
            t.string("album");
            t.string("hash").unique();
            t.string("format");
            t.big_integer("size");
            t.integer("duration");
            t.text("cover").nullable();
            t.string("color").nullable();
            t.text("lyrics").nullable();
            t.text("stream_url").nullable();
            t.boolean("show");
            t.big_integer("play_count");
            t.big_integer("like_count");
            t.big_integer("download_count");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("music_section_tracks", |t| {
            t.id();
            t.foreign_id("section_id").references("music_sections");
            t.foreign_id("track_id").references("music_tracks");
            t.integer("sort");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX music_section_track_pair ON music_section_tracks(section_id, track_id)")
        .statement()
        .await?;

    tx.schema()
        .create("music_downloads", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.foreign_id("track_id").references("music_tracks");
            t.big_integer("day");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX music_downloads_user_day ON music_downloads(user_id, day)")
        .statement()
        .await?;

    tx.schema()
        .create("music_likes", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.foreign_id("track_id").references("music_tracks");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX music_likes_pair ON music_likes(user_id, track_id)")
        .statement()
        .await?;

    tx.schema()
        .create("music_uploads", |t| {
            t.id();
            t.string("upload_id").unique();
            t.foreign_id("user_id").constrained();
            t.string("filename");
            t.string("format");
            t.big_integer("total_size");
            t.big_integer("received_size");
            t.string("status");
            t.text("temp_path");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("agent_sources", |t| {
            t.id();
            t.string("kind");
            t.string("name");
            t.text("address");
            t.text("wanted");
            t.boolean("enabled");
            t.boolean("auto");
            t.integer("every");
            t.integer("per_day");
            t.text("options_json");
            t.big_integer("last_run_at").nullable();
            t.text("last_error").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("agent_items", |t| {
            t.id();
            t.foreign_id("source_id").references("agent_sources");
            t.string("kind");
            t.text("url");
            t.string("name");
            t.string("artist_or_pkg");
            t.string("version");
            t.string("state");
            t.integer("score");
            t.text("note");
            t.text("meta_json");
            t.string("published_ref").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX agent_items_kind_state ON agent_items(kind, state, id)")
        .statement()
        .await?;
    Ok(())
}
