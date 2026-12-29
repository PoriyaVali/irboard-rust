use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_groups", |t| {
            t.id();
            t.string("name");
            t.boolean("addon_enabled");
            t.big_integer("price_per_gb");
            t.text("addon_note");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("server_routes", |t| {
            t.id();
            t.string("remarks");
            t.text("match_rules");
            t.string("action");
            t.text("action_value").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("user_groups", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.foreign_id("group_id").references("server_groups");
            t.boolean("is_paid");
            t.big_integer("unbilled_bytes");
            t.big_integer("expired_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX user_groups_pair ON user_groups(user_id, group_id)")
        .statement()
        .await?;

    tx.schema()
        .create("user_group_usages", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.foreign_id("group_id").references("server_groups");
            t.big_integer("day");
            t.big_integer("bytes");
            t.big_integer("charged");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX user_group_usages_day ON user_group_usages(user_id, group_id, day)")
        .statement()
        .await?;

    tx.schema()
        .create("node_extras", |t| {
            t.id();
            t.foreign_id("node_id").unique().constrained();
            t.text("group_ids");
            t.text("route_ids");
            t.big_integer("parent_id").nullable();
            t.string("rate");
            t.text("tags");
            t.integer("server_port");
            t.string("network");
            t.text("network_settings");
            t.integer("tls");
            t.text("tls_settings");
            t.string("encryption");
            t.text("encryption_settings");
            t.string("flow");
            t.string("cipher");
            t.text("protocol_settings");
            t.integer("sort");
            t.boolean("show");
            t.integer("online_count");
            t.text("load_status");
            t.big_integer("last_push_at");
            t.string("reporter_ip");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("node_alive_users", |t| {
            t.id();
            t.foreign_id("node_id").constrained();
            t.foreign_id("user_id").constrained();
            t.text("ips_json");
            t.integer("alive_count");
            t.big_integer("updated_at_ts");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX node_alive_pair ON node_alive_users(node_id, user_id)")
        .statement()
        .await?;

    tx.schema()
        .create("stat_user_devices", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.big_integer("day");
            t.integer("peak");
            t.integer("samples");
            t.big_integer("total_count");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX stat_user_devices_day ON stat_user_devices(user_id, day)")
        .statement()
        .await?;

    tx.schema()
        .create("stat_servers", |t| {
            t.id();
            t.foreign_id("node_id").constrained();
            t.string("protocol");
            t.big_integer("day");
            t.big_integer("uploaded");
            t.big_integer("downloaded");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX stat_servers_day ON stat_servers(node_id, day)")
        .statement()
        .await?;

    tx.schema()
        .create("tunnel_maps", |t| {
            t.id();
            t.foreign_id("node_id").unique().constrained();
            t.string("direct_host");
            t.string("tunnel_ip");
            t.timestamps();
        })
        .await
}
