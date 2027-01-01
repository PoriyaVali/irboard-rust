//! Nodes of every kind, under the numbers V2bX asks for them with (`services::node_numbers`).

use super::{
    Known,
    dump::{Dump, Row},
    report::Report,
};
use crate::{
    models::{Node, ServerRoute, TunnelMap},
    services::{access, commerce, protocols},
};
use laravel::{
    db,
    model::{row, update},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

/// The longest name the admin panel accepts.
const NAME: usize = 120;

/// The tables of the nodes with the kinds they hold. `v2_server_v2ray` is what the panel PHP Irboard came from had
/// before there was `v2_server_vmess`; nothing reads it.
fn kinds(dump: &Dump) -> Vec<(String, String)> {
    dump.tables()
        .filter_map(|(table, _)| Some((table.to_owned(), table.strip_prefix("v2_server_")?.to_owned())))
        .filter(|(_, kind)| protocols::normalize_protocol(kind) == *kind && protocols::is_supported_protocol(kind))
        .collect()
}

pub async fn bring(dump: &Dump, known: &mut Known, report: &mut Report) -> laravel::Result<()> {
    let kinds = kinds(dump);
    let mut nodes: Vec<(&str, &str, Row)> = Vec::new();
    for (table, kind) in &kinds {
        for node in dump.rows(table)? {
            nodes.push((table, kind, node?));
        }
    }
    // A program may still run with the number of a node that was deleted: its statistics tell which there were.
    let mut above = 0;
    for day in dump.rows("v2_stat_server")? {
        above = above.max(day?.id("server_id"));
    }
    known.nodes = ids(nodes.iter().map(|(_, kind, node)| (*kind, node.int("id"))), above);
    put_in_order(&mut nodes);
    let highest = nodes.iter().map(|(_, _, node)| node.id("id")).max().unwrap_or(0);
    super::raise("nodes", highest.max(above)).await?;

    // First all of them, as a relay names the node behind it: with their date, which keys are made from.
    for nodes in nodes.chunks(super::AT_ONCE) {
        // A node without a group is nobody's in PHP; here it is that of everybody with its plan. Nobody has this one.
        let no_plan = commerce::ensure_system_zero_plan().await?.id;
        Node::insert(nodes.iter().map(|(_, kind, node)| {
            row!(Node {
                id: known.node(kind, node.int("id")).unwrap_or_default(),
                plan_id: no_plan,
                name: node.text("name"),
                protocol: *kind,
                host: node.text("host"),
                port: 0_i32,
                secret_hash: access::hash(&access::secret()),
                enabled: node.flag("show"),
                seen: 0_i64,
                number: node.maybe_int("id"),
                created_at: node.stamp("created_at"),
                updated_at: node.stamp("updated_at"),
            })
        }))
        .await?;
    }

    let routes: HashSet<u64> = ServerRoute::query().pluck(ServerRoute::id).await?.into_iter().collect();
    for (table, kind, node) in nodes {
        let id = known.node(kind, node.int("id")).unwrap_or_default();
        let name = node.text("name");
        let payload = payload(known, kind, id, &node);
        let saved = Box::pin(db::transaction(async |_| protocols::save_node(kind, &payload).await)).await;
        match saved {
            Ok(saved) => {
                report.came(table, 1);
                if saved.group_ids().iter().any(|group| !known.groups.contains(group)) {
                    report.changed(table, "یکی از گروه‌هایش دیگر وجود ندارد", &name);
                }
                if saved.route_ids().iter().any(|route| !routes.contains(route)) {
                    report.changed(table, "یکی از قوانین مسیریابی‌اش دیگر وجود ندارد", &name);
                }
                update!(Node::query().filter(Node::id.eq(id)) { name, updated_at: node.stamp("updated_at") }).await?;
            }
            Err(refusal) => {
                Node::query().filter(Node::id.eq(id)).delete().await?;
                known.nodes.remove(&((*kind).to_owned(), node.int("id")));
                report.left(table, "نسخهٔ تازه نپذیرفت", format!("{name}: {refusal}"));
            }
        }
    }
    bring_tunnels(dump, known, report).await
}

/// An id for every kind and number. A node keeps its number while no other kind has it already; the others, and every
/// node made later, get one above all numbers and above `least`.
fn ids<'a>(nodes: impl Iterator<Item = (&'a str, i64)>, least: u64) -> BTreeMap<(String, i64), u64> {
    let nodes: Vec<(&str, i64)> = nodes.collect();
    let numbers = nodes.iter().filter_map(|(_, number)| u64::try_from(*number).ok());
    let mut next = numbers.max().unwrap_or(0).max(least) + 1;
    let mut taken = HashSet::new();
    nodes
        .into_iter()
        .map(|(kind, number)| {
            let own = u64::try_from(number).ok().filter(|id| *id > 0 && taken.insert(*id));
            let id = own.unwrap_or_else(|| {
                next += 1;
                next - 1
            });
            ((kind.to_owned(), number), id)
        })
        .collect()
}

/// Customers see the nodes by `sort`, and here those of the same place by their id. PHP puts of these the kinds with
/// the shorter rows first (`array_multisort` in `ServerService` compares the rows), and the nodes of a kind by their
/// number. Where an admin has never sorted the nodes, or not the newest ones, all get the place they have in PHP.
fn put_in_order(nodes: &mut [(&str, &str, Row)]) {
    // The kinds that came with Mihomo have shortened rows, whatever their tables hold.
    let length = |kind: &str, node: &Row| match kind {
        "shadowsocks" | "vmess" | "trojan" | "tuic" | "vless" | "anytls" | "v2node" | "mdns" | "trusttunnel" => {
            node.0.len()
        }
        "hysteria" => node.0.len() + 1,
        _ => 0,
    };
    nodes.sort_by_cached_key(|(_, kind, node)| {
        let (sort, length) = (node.int("sort"), length(kind, node));
        (sort, length, node.int("id"), (*kind).to_owned())
    });
    if nodes
        .windows(2)
        .any(|pair| pair[0].2.int("sort") == pair[1].2.int("sort"))
    {
        for (place, (_, _, node)) in (1..).zip(nodes) {
            node.0.insert("sort".into(), json!(place));
        }
    }
}

/// A row of a node's table as the admin panel would send it.
fn payload(known: &Known, kind: &str, id: u64, node: &Row) -> Value {
    let mut payload = node.0.clone();
    payload.retain(|column, value| !value.is_null() && !matches!(column.as_str(), "created_at" | "updated_at"));
    payload.insert("id".into(), json!(id));
    let name: String = node.text("name").chars().take(NAME).collect();
    let named = !name.trim().is_empty();
    payload.insert("name".into(), json!(if named { name } else { format!("{kind} {id}") }));
    if let Some(parent) = node.maybe_int("parent_id").filter(|parent| *parent > 0) {
        payload.insert("parent_id".into(), json!(known.node(kind, parent)));
    }
    Value::Object(payload)
}

/// Lines through a tunnel. PHP knows them for its AnyTLS nodes only, and names these by their number.
async fn bring_tunnels(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const TUNNELS: &str = "v2_tunnel_map";
    copy!(dump, report, TUNNELS, TunnelMap, |tunnel| {
        let Some(node_id) = known.node("anytls", tunnel.int("server_id")) else {
            report.left(TUNNELS, "نودش حذف شده است", tunnel.int("server_id"));
            return None;
        };
        Some(row!(TunnelMap {
            node_id,
            direct_host: tunnel.text("direct_host"),
            tunnel_ip: tunnel.text("tunnel_ip"),
        }))
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customers_see_the_nodes_in_the_order_they_know() {
        let node = |id: i64, sort: Value, columns: usize| {
            let mut row = json!({"id": id, "sort": sort});
            for column in 2..columns {
                row[format!("column{column}")] = Value::Null;
            }
            Row(row.as_object().cloned().unwrap_or_default())
        };
        let order = |mut nodes: Vec<(&'static str, &'static str, Row)>| -> Vec<(String, i64)> {
            put_in_order(&mut nodes);
            nodes
                .iter()
                .map(|(_, kind, node)| (format!("{kind} {}", node.int("id")), node.int("sort")))
                .collect()
        };
        let places = |all: &[(&str, i64)]| -> Vec<(String, i64)> {
            all.iter().map(|(name, place)| ((*name).to_owned(), *place)).collect()
        };
        // Nobody has sorted them: the kind with the shorter row is first, then the smaller number.
        let unsorted = vec![
            ("", "vmess", node(1, Value::Null, 21)),
            ("", "vless", node(2, json!(0), 21)),
            ("", "vless", node(1, Value::Null, 21)),
            ("", "shadowsocks", node(7, Value::Null, 17)),
            ("", "mieru", node(3, json!(0), 29)),
        ];
        assert_eq!(
            order(unsorted),
            places(&[
                ("mieru 3", 1),
                ("shadowsocks 7", 2),
                ("vless 1", 3),
                ("vmess 1", 4),
                ("vless 2", 5)
            ])
        );
        // An admin has: the places stay as they are.
        let sorted = vec![
            ("", "vmess", node(1, json!(8), 21)),
            ("", "vless", node(1, json!(3), 21)),
        ];
        assert_eq!(order(sorted), places(&[("vless 1", 3), ("vmess 1", 8)]));
    }

    #[test]
    fn a_kind_and_a_number_mean_one_node() {
        let nodes = [
            ("trojan", 1),
            ("trojan", 9),
            ("vless", 1),
            ("vless", 2),
            ("vmess", 2),
            ("vmess", 9),
        ];
        let all = ids(nodes.into_iter(), 0);
        let id = |kind: &str, number| all[&(kind.to_owned(), number)];
        assert_eq!((id("trojan", 1), id("trojan", 9), id("vless", 2)), (1, 9, 2));
        // The others are above every number, so that no id is the number of another node of the same kind.
        assert_eq!((id("vless", 1), id("vmess", 2), id("vmess", 9)), (10, 11, 12));
        // Number 30 was deleted.
        assert_eq!(ids(nodes.into_iter(), 30)[&("vmess".to_owned(), 2)], 32);
    }
}
