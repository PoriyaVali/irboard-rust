//! The numbers V2bX asks with.
//!
//! In PHP Irboard each kind of node is a table with a count of its own, and the configuration of V2bX names a node by
//! its kind and that number. A node that was brought over ([`super::php_import`]) still answers to it; one made here
//! has only its id. Ids are an old number themselves or lie above all of them, so a kind and a number never mean two
//! nodes.

use super::protocols::normalize_protocol;
use crate::models::Node;

/// The node V2bX means with a kind and a number. A hidden one is found too: its program runs before customers see it.
pub async fn find(kind: &str, number: u64) -> laravel::Result<Option<Node>> {
    let kind = normalize_protocol(kind);
    let before = Node::query()
        .filter(Node::protocol.eq(&kind) & Node::number.eq(i64::try_from(number).ok()))
        .first()
        .await?;
    if before.is_some() {
        return Ok(before);
    }
    Ok(Node::find(number)
        .await?
        .filter(|node| normalize_protocol(&node.protocol) == kind))
}
