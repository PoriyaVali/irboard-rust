//! Who may use a node.

use crate::services::{profiles::outbound, protocols::FullNode};
use laravel::db;
use std::collections::BTreeSet;

/// The groups whose customers come in through this node. V2bX serves the customers of the published
/// relays of a mihomo node too (PHP Irboard: `ServerService::nodeUserGroups()`).
pub async fn served_groups(full: &FullNode) -> laravel::Result<BTreeSet<u64>> {
    let mut groups: BTreeSet<u64> = full.group_ids().into_iter().collect();
    let is_root = full
        .extra
        .as_ref()
        .is_some_and(|extra| extra.parent_id.is_none_or(|id| id == 0));
    let settings = full.protocol_settings();
    if is_root
        && settings
            .as_object()
            .is_some_and(|settings| outbound::is_managed(&full.node.protocol, settings))
    {
        let root = full.node.id;
        // A relay of a hidden relay is published all the same.
        let of_relays: Vec<u64> = db::query!(
            "WITH RECURSIVE relays (id, show, group_ids) AS ( \
                 SELECT node_id, show, group_ids FROM node_extras WHERE parent_id = {root} \
                 UNION \
                 SELECT extra.node_id, extra.show, extra.group_ids \
                 FROM node_extras AS extra JOIN relays ON extra.parent_id = relays.id) \
             SELECT DISTINCT CAST(one.value AS INTEGER) FROM relays, json_each(relays.group_ids) AS one \
             WHERE relays.show"
        )
        .select_as::<u64>()
        .await?;
        groups.extend(of_relays);
    }
    Ok(groups)
}
