use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("settings", |t| {
            t.id();
            t.string("key").unique();
            t.text("value");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("api_sessions", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.string("guid").unique();
            t.string("token_hash").unique();
            t.string("ip");
            t.text("ua");
            t.string("device");
            t.big_integer("login_at");
            t.big_integer("last_used_at");
            t.big_integer("revoked_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX api_sessions_user ON api_sessions(user_id, revoked_at)")
        .statement()
        .await?;

    tx.schema()
        .create("verification_codes", |t| {
            t.id();
            t.string("email");
            t.string("scope");
            t.string("code_hash");
            t.integer("attempts");
            t.big_integer("expires_at");
            t.big_integer("used_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX verification_codes_lookup ON verification_codes(email, scope, id)")
        .statement()
        .await?;

    tx.schema()
        .create("quick_login_tokens", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.string("token_hash").unique();
            t.string("redirect");
            t.big_integer("expires_at");
            t.big_integer("used_at").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("user_profiles", |t| {
            t.id();
            t.foreign_id("user_id").unique().constrained();
            t.boolean("banned");
            t.boolean("is_staff");
            t.integer("discount");
            t.big_integer("invite_user_id").nullable();
            t.integer("commission_rate").nullable();
            t.big_integer("commission_balance");
            t.big_integer("telegram_id").nullable().unique();
            t.string("google_id").nullable();
            t.text("remarks");
            t.integer("device_limit");
            t.integer("speed_limit");
            t.boolean("auto_renewal");
            t.boolean("remind_expire");
            t.boolean("remind_traffic");
            t.big_integer("loyalty_points");
            t.integer("loyalty_streak");
            t.big_integer("loyalty_streak_order");
            t.text("device_ids");
            t.integer("device_count");
            t.big_integer("group_id").nullable();
            t.string("bot_step").nullable();
            t.text("bot_data");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX user_profiles_inviter ON user_profiles(invite_user_id)")
        .statement()
        .await?;
    tx.query("CREATE INDEX user_profiles_staff ON user_profiles(is_staff)")
        .statement()
        .await?;

    tx.schema()
        .create("device_bans", |t| {
            t.id();
            t.string("hash");
            t.string("batch_id");
            t.text("reason");
            t.text("banned_user_ids");
            t.text("prior_banned_ids");
            t.big_integer("admin_user_id");
            t.big_integer("reverted_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX device_bans_hash ON device_bans(hash, reverted_at)")
        .statement()
        .await?;

    tx.schema()
        .create("user_networks", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.string("device_hash");
            t.string("transport");
            t.string("operator");
            t.string("mnc");
            t.string("asn");
            t.string("network_name");
            t.big_integer("seen_at");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX user_networks_unique ON user_networks(user_id, device_hash)")
        .statement()
        .await?;

    tx.schema()
        .create("audit_logs", |t| {
            t.id();
            t.big_integer("user_id").nullable();
            t.string("method");
            t.string("uri");
            t.string("ip");
            t.integer("status");
            t.text("detail");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("mail_logs", |t| {
            t.id();
            t.string("email");
            t.string("subject");
            t.string("template");
            t.text("error").nullable();
            t.timestamps();
        })
        .await
}
