use crate::{
    models::{Node, Plan},
    services::{access, protocols},
};
use laravel::{
    console::{Console, command},
    model::update,
};
use serde_json::json;

/// Register a node for any supported Irboard protocol (26 protocols) and print its token once.
#[command("node:add")]
async fn add(
    plan_id: u64,
    protocol: String,
    name: String,
    host: String,
    port: u16,
    console: &mut Console,
) -> laravel::Result<()> {
    Plan::find_or_fail(plan_id).await?;
    let valid_host = host.len() <= 253
        && host.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    let proto = protocol.trim().to_ascii_lowercase();
    if !valid_host
        || port == 0
        || !protocols::is_supported_protocol(&proto)
        || name.trim().is_empty()
        || name.len() > 120
    {
        return Err(laravel::abort_with(
            422,
            "Expected a supported protocol name, display name, valid hostname, and valid TCP port.",
        ));
    }
    let token = access::secret();
    let digest = access::hash(&token);
    let saved = protocols::save_node(
        &proto,
        &json!({
            "plan_id": plan_id,
            "name": name.trim(),
            "host": host.trim(),
            "port": i32::from(port),
            "show": true,
        }),
    )
    .await?;
    let mut node = Node::find_or_fail(saved.node.id).await?;
    update!(node { secret_hash: &digest }).await?;
    console.line(format!("node_id={} protocol={} token={token}", node.id, proto));
    Ok(())
}

/// Revoke the existing token and optionally disable the node.
#[command("node:key")]
async fn key(id: u64, #[arg(long)] disable: bool, console: &mut Console) -> laravel::Result<()> {
    let mut node = Node::find_or_fail(id).await?;
    let token = access::secret();
    let digest = access::hash(&token);
    update!(node {
        secret_hash: &digest,
        enabled: !disable
    })
    .await?;
    if !disable {
        console.line(format!("node_id={id} token={token}"));
    }
    Ok(())
}
