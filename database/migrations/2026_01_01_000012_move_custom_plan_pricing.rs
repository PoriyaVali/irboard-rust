use laravel::db::Transaction;

/// Tailored packages take their price from approved plans now, as in PHP Irboard, no longer from a
/// base price that was typed in. What an admin had marked and approved is kept, but not on sale:
/// the price that comes of it is another one, and somebody has to see it first.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "INSERT INTO settings (key, value, created_at, updated_at) \
         SELECT 'custom_plan_pricing', json_object( \
                 'version', 1, \
                 'generation', lower(hex(randomblob(16))), \
                 'configuration', json_object( \
                     'enabled', json('false'), \
                     'classifications', json(( \
                         SELECT json_group_array(json_object('plan_id', plan, 'quota_type', quota)) \
                         FROM (SELECT CAST(row.value ->> '$.plan_id' AS INTEGER) AS plan, \
                                 MAX(row.value ->> '$.quota_type') AS quota \
                             FROM settings, \
                                 json_each(CASE WHEN json_valid(settings.value) THEN settings.value END) AS row \
                             WHERE settings.key = 'custom_plan_classifications' \
                                 AND row.type = 'object' \
                                 AND row.value ->> '$.quota_type' IN ('unknown', 'finite_total', 'unlimited_fup') \
                             GROUP BY plan HAVING plan > 0))), \
                     'references', json(( \
                         SELECT json_group_array(json_object('plan_id', plan, 'period', period)) \
                         FROM (SELECT DISTINCT CAST(row.value ->> '$.plan_id' AS INTEGER) AS plan, \
                                 row.value ->> '$.period' AS period \
                             FROM settings, \
                                 json_each(CASE WHEN json_valid(settings.value) THEN settings.value END) AS row \
                             WHERE settings.key = 'custom_plan_references' \
                                 AND row.type = 'object' \
                                 AND row.value ->> '$.period' IN \
                                     ('month_price', 'quarter_price', 'half_year_price', 'year_price')) \
                         WHERE plan > 0)))), \
             CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
         WHERE NOT EXISTS (SELECT 1 FROM settings WHERE key = 'custom_plan_pricing') \
             AND EXISTS (SELECT 1 FROM settings \
                 WHERE key IN ('custom_plan_classifications', 'custom_plan_references'))",
    )
    .statement()
    .await?;
    tx.query(
        "DELETE FROM settings WHERE key IN ( \
             'custom_plan_enable', 'custom_plan_enabled', 'custom_plan_base_usd', 'custom_plan_min_gb', \
             'custom_plan_max_gb', 'custom_plan_min_days', 'custom_plan_max_days', 'custom_plan_group_id', \
             'custom_plan_device_limit', 'custom_plan_speed_limit', 'custom_plan_classifications', \
             'custom_plan_references')",
    )
    .statement()
    .await?;
    Ok(())
}
