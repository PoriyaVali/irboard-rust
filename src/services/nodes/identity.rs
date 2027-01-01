//! Which node asks, as `UniProxyController::__construct()` in PHP Irboard tells.

use crate::{
    models::{Node, NodeExtra},
    services::{
        access,
        auth_api::constant_time_eq,
        protocols::{FullNode, normalize_protocol},
        settings,
    },
};

/// Why a node gets no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unknown {
    NoToken,
    WrongToken,
    /// There is no such node, or it is of another kind. V2bX stops a node when it reads these words, and only then;
    /// its setup asks for kind after kind until the answer is another one.
    NoNode,
}

impl Unknown {
    /// PHP's words, which the programs on the nodes go by.
    pub fn text(self) -> &'static str {
        match self {
            Self::NoToken => "token is null",
            Self::WrongToken => "token is error",
            Self::NoNode => "server is not exist",
        }
    }
}

/// The node with this kind and number: the one place where the numbers in the configuration of V2bX are looked up.
/// A hidden node is found too, its program runs before customers see it.
pub async fn find(kind: &str, number: u64) -> laravel::Result<Option<FullNode>> {
    let Some(node) = Node::find(number).await? else {
        return Ok(None);
    };
    if normalize_protocol(&node.protocol) != normalize_protocol(kind) {
        return Ok(None);
    }
    let extra = NodeExtra::first_where(NodeExtra::node_id.eq(node.id)).await?;
    Ok(Some(FullNode { node, extra }))
}

/// The node that asks with this token, which is the one all nodes share or the node's own.
pub async fn asking(kind: &str, number: u64, token: &str) -> laravel::Result<Result<FullNode, Unknown>> {
    if matches!(token, "" | "0") {
        return Ok(Err(Unknown::NoToken));
    }
    let node = find(kind, number).await?;
    let own = access::hash(token);
    let known = node
        .as_ref()
        .is_some_and(|found| constant_time_eq(found.node.secret_hash.as_bytes(), own.as_bytes()))
        || settings::get("server_token")
            .await?
            .is_some_and(|shared| constant_time_eq(shared.as_bytes(), token.as_bytes()));
    if !known {
        return Ok(Err(Unknown::WrongToken));
    }
    Ok(node.ok_or(Unknown::NoNode))
}
