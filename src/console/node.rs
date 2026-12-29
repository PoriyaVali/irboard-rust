use crate::{
    models::{Node, Plan},
    services::access,
};
use laravel::{
    console::{Console, command},
    model::{create, update},
};

/// Register a TCP/TLS endpoint and print its node-specific token once.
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
    if !valid_host
        || port == 0
        || !matches!(protocol.as_str(), "vmess" | "vless" | "trojan")
        || name.trim().is_empty()
        || name.len() > 120
    {
        return Err(laravel::abort_with(
            422,
            "Expected vmess, vless or trojan, a display name, hostname and valid TCP port.",
        ));
    }
    let token = access::secret();
    let digest = access::hash(&token);
    let node = create!(Node {
        plan_id,
        protocol: &protocol,
        name: &name,
        host: &host,
        port: i32::from(port),
        secret_hash: &digest,
        enabled: true,
        seen: 0_i64
    })
    .await?;
    console.line(format!("node_id={} token={token}", node.id));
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
