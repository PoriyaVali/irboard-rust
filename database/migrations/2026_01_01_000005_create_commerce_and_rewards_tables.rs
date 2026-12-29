use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("plan_extras", |t| {
            t.id();
            t.foreign_id("plan_id").unique().constrained();
            t.big_integer("group_id").nullable();
            t.text("content");
            t.integer("sort");
            t.integer("capacity_limit").nullable();
            t.integer("speed_limit").nullable();
            t.integer("device_limit").nullable();
            t.integer("reset_traffic_method").nullable();
            t.boolean("renew");
            t.boolean("show");
            t.boolean("carry_over_days");
            t.big_integer("month_price").nullable();
            t.big_integer("quarter_price").nullable();
            t.big_integer("half_year_price").nullable();
            t.big_integer("year_price").nullable();
            t.big_integer("two_year_price").nullable();
            t.big_integer("three_year_price").nullable();
            t.big_integer("onetime_price").nullable();
            t.big_integer("reset_price").nullable();
            t.text("usd_prices_json");
            t.big_integer("last_exchange_rate");
            t.string("custom_key").nullable().unique();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("order_extras", |t| {
            t.id();
            t.foreign_id("order_id").unique().constrained();
            t.string("trade_no").unique();
            t.string("period");
            t.integer("order_type");
            t.big_integer("coupon_id").nullable();
            t.big_integer("discount_amount");
            t.big_integer("balance_amount");
            t.big_integer("surplus_amount");
            t.big_integer("refund_amount");
            t.big_integer("loyalty_points");
            t.big_integer("loyalty_amount");
            t.big_integer("payment_id").nullable();
            t.string("callback_no").nullable();
            t.boolean("is_gift");
            t.big_integer("gift_coupon_id").nullable();
            t.string("gift_code").nullable();
            t.text("custom_snapshot").nullable();
            t.big_integer("product_id").nullable();
            t.text("product_snapshot").nullable();
            t.big_integer("exchange_rate");
            t.string("source");
            t.big_integer("paid_at").nullable();
            t.integer("commission_status");
            t.big_integer("commission_balance");
            t.big_integer("invite_user_id").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("reserved_plans", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.big_integer("order_id").nullable();
            t.big_integer("plan_id");
            t.string("period");
            t.big_integer("quota_bytes");
            t.integer("duration_days");
            t.text("custom_snapshot").nullable();
            t.integer("status");
            t.big_integer("activated_at").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX reserved_plans_user ON reserved_plans(user_id, status, id)")
        .statement()
        .await?;

    tx.schema()
        .create("payments", |t| {
            t.id();
            t.string("uuid").unique();
            t.string("payment");
            t.string("name");
            t.string("icon").nullable();
            t.text("config_json");
            t.string("notify_domain").nullable();
            t.big_integer("handling_fee_fixed").nullable();
            t.string("handling_fee_percent").nullable();
            t.boolean("enable");
            t.integer("sort");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("payment_tracks", |t| {
            t.id();
            t.string("track_id").unique();
            t.big_integer("order_id");
            t.big_integer("user_id");
            t.string("trade_no");
            t.big_integer("amount");
            t.string("method");
            t.boolean("is_used");
            t.big_integer("used_at").nullable();
            t.string("status");
            t.integer("inquiry_fails");
            t.big_integer("last_checked_at").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("card_payments", |t| {
            t.id();
            t.big_integer("order_id");
            t.foreign_id("user_id").constrained();
            t.string("trade_no").unique();
            t.big_integer("expected_amount");
            t.big_integer("paid_amount").nullable();
            t.string("card_number");
            t.string("card_holder");
            t.string("tracking_number").nullable();
            t.string("tracking_fingerprint").nullable();
            t.string("amount_fingerprint").nullable();
            t.string("receipt_path").nullable();
            t.string("receipt_file_id").nullable();
            t.string("status");
            t.boolean("duplicate_warning");
            t.text("reject_reason").nullable();
            t.big_integer("claimed_at").nullable();
            t.big_integer("verified_at").nullable();
            t.big_integer("verified_by").nullable();
            t.big_integer("expires_at");
            t.big_integer("telegram_message_id").nullable();
            t.string("telegram_chat_id").nullable();
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX card_payments_status ON card_payments(status, created_at)")
        .statement()
        .await?;

    tx.schema()
        .create("coupons", |t| {
            t.id();
            t.string("code").unique();
            t.string("name");
            t.integer("coupon_type");
            t.big_integer("value");
            t.boolean("show");
            t.integer("limit_use").nullable();
            t.integer("limit_use_with_user").nullable();
            t.text("limit_plan_ids");
            t.text("limit_period");
            t.big_integer("owner_user_id").nullable();
            t.boolean("is_gift");
            t.big_integer("gift_plan_id").nullable();
            t.string("gift_period").nullable();
            t.text("gift_custom_snapshot").nullable();
            t.integer("used_count");
            t.big_integer("started_at");
            t.big_integer("ended_at");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("coupon_usages", |t| {
            t.id();
            t.foreign_id("coupon_id").constrained();
            t.foreign_id("user_id").constrained();
            t.big_integer("order_id").nullable();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("giftcards", |t| {
            t.id();
            t.string("code").unique();
            t.string("name");
            t.integer("card_type");
            t.big_integer("value");
            t.big_integer("plan_id").nullable();
            t.integer("limit_use");
            t.integer("used_count");
            t.big_integer("started_at");
            t.big_integer("ended_at");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("giftcard_usages", |t| {
            t.id();
            t.foreign_id("giftcard_id").constrained();
            t.foreign_id("user_id").constrained();
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("invite_codes", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.string("code").unique();
            t.integer("status");
            t.big_integer("pv");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("commission_logs", |t| {
            t.id();
            t.foreign_id("invite_user_id").references("users");
            t.foreign_id("user_id").constrained();
            t.string("trade_no");
            t.big_integer("order_amount");
            t.big_integer("get_amount");
            t.integer("level");
            t.timestamps();
        })
        .await?;

    tx.schema()
        .create("loyalty_logs", |t| {
            t.id();
            t.foreign_id("user_id").constrained();
            t.big_integer("points");
            t.big_integer("balance_after");
            t.string("reason");
            t.string("reference");
            t.big_integer("order_id").nullable();
            t.text("meta_json");
            t.timestamps();
        })
        .await?;
    tx.query("CREATE INDEX loyalty_logs_user ON loyalty_logs(user_id, id)")
        .statement()
        .await?;
    Ok(())
}
