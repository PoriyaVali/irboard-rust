use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("order_extras", |t| {
            t.text("surplus_order_ids").nullable();
            t.big_integer("actual_commission_balance").nullable();
            t.index(["commission_status", "invite_user_id"]);
        })
        .await?;
    tx.schema()
        .alter("user_profiles", |t| {
            t.integer("commission_type").nullable();
        })
        .await?;
    tx.schema()
        .alter("products", |t| {
            t.big_integer("per_user_limit").nullable();
        })
        .await?;

    // An order paid with the "pay from wallet" button kept its amount and counted it as the wallet's
    // part too. What the wallet paid is no longer due, as in PHP Irboard: `amount` is money that came
    // in from outside.
    tx.query(
        "UPDATE orders SET amount = 0 \
         WHERE status = 'paid' AND amount > 0 \
             AND EXISTS (SELECT 1 FROM postings \
                 WHERE postings.reference = 'order:' || orders.id AND postings.amount = -orders.amount) \
             AND EXISTS (SELECT 1 FROM order_extras \
                 WHERE order_extras.order_id = orders.id AND order_extras.balance_amount >= orders.amount)",
    )
    .statement()
    .await?;

    tx.schema()
        .alter("commission_logs", |t| {
            t.index(["trade_no"]);
        })
        .await?;
    // Commissions were paid the moment an order was. They are worked out when an order is placed now
    // and paid once it is three days old: an order that has already earned one is settled.
    tx.query(
        "UPDATE order_extras SET commission_status = 2, actual_commission_balance = ( \
             SELECT SUM(get_amount) FROM commission_logs WHERE commission_logs.trade_no = order_extras.trade_no) \
         WHERE commission_status < 2 \
             AND EXISTS (SELECT 1 FROM commission_logs WHERE commission_logs.trade_no = order_extras.trade_no)",
    )
    .statement()
    .await?;

    // The kinds of loyalty entries PHP Irboard and the apps know.
    tx.query(
        "UPDATE loyalty_logs SET reason = CASE reason \
             WHEN 'order_pay' THEN 'pay' \
             WHEN 'order_unpay' THEN 'unpay' \
             WHEN 'order_cancel' THEN 'refund' \
             WHEN 'redeem_gb' THEN 'gb' \
             WHEN 'redeem_day' THEN 'day' \
             WHEN 'redeem_coupon' THEN 'coupon' \
             WHEN 'admin_adjust' THEN 'admin' \
             ELSE reason END",
    )
    .statement()
    .await?;
    // Only an order's own points name the order, and only one row does.
    tx.query(
        "UPDATE loyalty_logs SET order_id = NULL \
         WHERE order_id IS NOT NULL AND id NOT IN ( \
             SELECT MIN(id) FROM loyalty_logs \
             WHERE order_id IS NOT NULL AND reason IN ('order', 'history') GROUP BY order_id)",
    )
    .statement()
    .await?;
    tx.query("CREATE UNIQUE INDEX loyalty_logs_order ON loyalty_logs(order_id) WHERE order_id IS NOT NULL")
        .statement()
        .await?;

    // The code of a gift that was paid for works until it has been used, whoever uses it. Hiding a
    // code now switches it off, a gift's too.
    tx.query("UPDATE coupons SET show = 1, ended_at = 2147483647, limit_use_with_user = NULL WHERE is_gift = 1")
        .statement()
        .await?;

    // The levels of the deposit bonus are in hundreds of tomans, as in PHP Irboard and on the page
    // they are typed into. They were read as tomans: keep what they have been giving.
    tx.query(
        "UPDATE settings SET value = ( \
             SELECT json_group_array(CASE WHEN instr(level.value, ':') > 0 THEN \
                 printf('%.12g:%.12g', \
                     CAST(substr(level.value, 1, instr(level.value, ':') - 1) AS REAL) / 100, \
                     CAST(substr(level.value, instr(level.value, ':') + 1) AS REAL) / 100) \
                 ELSE level.value END) \
             FROM json_each(settings.value) AS level) \
         WHERE key = 'deposit_bounus' AND CASE WHEN json_valid(value) THEN json_type(value) = 'array' END",
    )
    .statement()
    .await?;

    Ok(())
}
