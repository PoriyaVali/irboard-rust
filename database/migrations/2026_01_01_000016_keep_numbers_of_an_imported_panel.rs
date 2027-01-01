use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // PHP Irboard counts the nodes of every kind by themselves: V2bX asks for the trojan node 1 and for the
    // vmess node 1. Here all nodes share one count, so one that was brought over keeps its old number beside it.
    tx.schema()
        .alter("nodes", |t| {
            t.big_integer("number").nullable();
        })
        .await?;
    tx.query("CREATE UNIQUE INDEX nodes_number ON nodes(protocol, number) WHERE number IS NOT NULL")
        .statement()
        .await?;

    // PHP Irboard keeps the traffic of an account per day, not per node: what is brought over stands under no node.
    tx.schema()
        .alter("traffic_logs", |t| t.drop_foreign(["node_id"]))
        .await?;

    // An account may have several open tickets in PHP: an answer opens a closed one again, and so does a withdrawal.
    tx.query("DROP INDEX IF EXISTS tickets_one_open").statement().await?;
    Ok(())
}
