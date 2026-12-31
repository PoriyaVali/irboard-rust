use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // The gateway fee checkout added to the order; the bank is asked for both.
    tx.schema()
        .alter("order_extras", |t| {
            t.big_integer("handling_amount").nullable();
            t.index(["payment_id"]);
        })
        .await?;

    tx.schema()
        .alter("card_payments", |t| {
            // What an unequal transfer put into the customer's wallet.
            t.big_integer("wallet_amount").nullable();
            t.string("claim_ip").nullable();
            t.text("claim_user_agent").nullable();
            t.index(["order_id"]);
        })
        .await?;
    // A verified transfer now says whether its amount was the order's, as in PHP Irboard.
    tx.query(
        "UPDATE card_payments SET status = CASE \
             WHEN paid_amount < expected_amount THEN 'verified_partial' \
             WHEN paid_amount > expected_amount THEN 'verified_excess' \
             ELSE 'verified_full' END \
         WHERE status = 'verified'",
    )
    .statement()
    .await?;

    // The card used to be two settings, with a made-up one for a panel that had none, whatever the
    // payment method said. It is the method's now, as in PHP Irboard: a method without a card gets
    // the one of the settings, and a panel without a method gets one, which waits for the admin when
    // the holder's name is missing.
    tx.query(
        "UPDATE payments SET config_json = json_set( \
             CASE WHEN json_valid(config_json) THEN config_json ELSE '{}' END, \
             '$.card_number', (SELECT trim(value) FROM settings WHERE key = 'card_number'), \
             '$.card_holder', COALESCE((SELECT trim(value) FROM settings WHERE key = 'card_holder'), '')) \
         WHERE lower(payment) = 'card2card' \
             AND COALESCE(CASE WHEN json_valid(config_json) THEN config_json ->> '$.card_number' END, '') = '' \
             AND EXISTS (SELECT 1 FROM settings WHERE key = 'card_number' AND trim(value) <> '')",
    )
    .statement()
    .await?;
    tx.query(
        "INSERT INTO payments (uuid, payment, name, config_json, enable, sort, created_at, updated_at) \
         SELECT lower(hex(randomblob(16))), 'Card2Card', 'کارت به کارت', \
             json_object('card_number', trim(number.value), 'card_holder', trim(COALESCE(holder.value, ''))), \
             trim(COALESCE(holder.value, '')) <> '' AND COALESCE(switch.value, '1') <> '0', \
             (SELECT COALESCE(MAX(sort), 0) + 1 FROM payments), CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
         FROM settings AS number \
         LEFT JOIN settings AS holder ON holder.key = 'card_holder' \
         LEFT JOIN settings AS switch ON switch.key = 'card_to_card_enable' \
         WHERE number.key = 'card_number' AND trim(number.value) <> '' \
             AND NOT EXISTS (SELECT 1 FROM payments WHERE lower(payment) = 'card2card')",
    )
    .statement()
    .await?;
    tx.query("DELETE FROM settings WHERE key IN ('card_number', 'card_holder', 'card_to_card_enable')")
        .statement()
        .await?;

    tx.schema()
        .alter("payment_tracks", |t| {
            // The method the link was asked from: a second Zibal merchant knows nothing of it.
            t.big_integer("payment_id").nullable();
            t.index(["trade_no", "is_used"]);
            t.index(["is_used", "created_at"]);
        })
        .await?;

    Ok(())
}
