//! The kinds of nodes whose settings are mihomo's own options (PHP Irboard: app/Protocols/Mihomo/ProtocolRegistry.php).

use super::php::{self, Row};
use crate::services::protocols;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

/// One option: the column its value is saved in, and the name mihomo has for it.
#[derive(Debug)]
pub struct Field {
    pub column: String,
    pub option: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Int,
    Bool,
    Json,
}

#[derive(Debug)]
pub struct Protocol {
    pub mihomo_type: String,
    pub fields: Vec<Field>,
}

static PROTOCOLS: LazyLock<BTreeMap<String, Protocol>> = LazyLock::new(|| {
    let catalog = protocols::protocol_catalog();
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let read = |definition: &Value| Protocol {
        mihomo_type: text(definition, "mihomo_type"),
        fields: definition["fields"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(column, field)| Field {
                column: column.clone(),
                option: text(field, "option"),
                kind: match field["kind"].as_str() {
                    Some("int") => Kind::Int,
                    Some("bool") => Kind::Bool,
                    Some("json") => Kind::Json,
                    _ => Kind::Text,
                },
            })
            .collect(),
    };
    catalog["protocols"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, definition)| (name.clone(), read(definition)))
        .collect()
});

/// The options of a kind, or None for the panel's own kinds.
pub fn get(kind: &str) -> Option<&'static Protocol> {
    PROTOCOLS.get(kind)
}

impl Protocol {
    /// The options a node has, in the registry's order and as the types mihomo reads. Settings are saved under their
    /// column by the admin panel and the import, and under mihomo's own name by the forms that take pasted options.
    pub fn options(&self, saved: &Row) -> Row {
        self.fields
            .iter()
            .filter_map(|field| {
                let value = php::first(saved, &[&field.column, &field.option])?;
                Some((field.option.clone(), field.kind.read(value)?))
            })
            .collect()
    }

    /// Moves what is saved under mihomo's own names to the columns. Where both are there, the one that differs from
    /// `before` is the one that was just entered; otherwise the column's.
    pub fn name_by_column(&self, saved: &mut Row, before: &Row) {
        for field in &self.fields {
            // Under `protocol` a node's own kind may be saved as well.
            if field.option != field.column
                && field.option != "protocol"
                && let Some(value) = saved.remove(&field.option)
                && (!saved.contains_key(&field.column) || before.get(&field.option) != Some(&value))
            {
                saved.insert(field.column.clone(), value);
            }
        }
    }
}

impl Kind {
    /// A saved value as this type, or None where it stands for nothing.
    fn read(self, value: &Value) -> Option<Value> {
        match self {
            Self::Text if value.is_string() => Some(value.clone()),
            Self::Text if value.is_array() || value.is_object() => None,
            Self::Text => Some(php::text(value).into()),
            Self::Int if value.as_str().is_some_and(|s| s.trim().is_empty()) => None,
            Self::Int => Some(php::int(value).into()),
            Self::Bool if value.as_str().is_some_and(|s| s.trim().is_empty()) => None,
            Self::Bool => Some(
                protocols::val_to_bool(value)
                    .unwrap_or_else(|| php::truthy(value))
                    .into(),
            ),
            Self::Json => match value {
                Value::Array(_) | Value::Object(_) => Some(value.clone()),
                Value::String(text) => serde_json::from_str(text)
                    .ok()
                    .filter(|v: &Value| v.is_array() || v.is_object()),
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_come_in_the_registrys_order_and_types() {
        let saved = json!({"udp": 1, "obfs_opts": "{\"mode\":\"http\"}", "version": "4", "psk": "p", "tfo": "", "reuse": null,
            "routing_mark": "", "network": "tcp", "tls": 1, "client-fingerprint": "chrome"});
        let options = get("snell").unwrap().options(saved.as_object().unwrap());
        assert_eq!(
            serde_json::to_string(&options).unwrap(),
            r#"{"psk":"p","udp":true,"version":4,"obfs-opts":{"mode":"http"},"client-fingerprint":"chrome"}"#
        );
        // One option has another name in the database: a node's own `protocol` is its kind.
        let saved = json!({"ssr_protocol": "origin", "cipher": "none", "protocol_param": 5});
        let options = get("ssr").unwrap().options(saved.as_object().unwrap());
        assert_eq!(
            serde_json::to_string(&options).unwrap(),
            r#"{"cipher":"none","protocol":"origin","protocol-param":"5"}"#
        );
        assert!(get("vless").is_none());
    }
}
