//! What requests to the API carry, read the way PHP reads it: a number may arrive as text, and what
//! is missing is empty.

use crate::services::protocols::{val_to_i64, val_to_u64};
use serde_json::Value;
use std::collections::BTreeMap;

pub type Query = BTreeMap<String, String>;

/// The session's token where a client cannot send the header.
pub fn token_in_query(query: &Query) -> Option<&str> {
    query.get("auth_data").map(String::as_str)
}

pub fn token_in(body: &Value) -> Option<&str> {
    body.get("auth_data").and_then(Value::as_str)
}

pub fn asked<'a>(query: &'a Query, name: &str) -> &'a str {
    query.get(name).map_or("", |value| value.trim())
}

pub fn asked_number(query: &Query, name: &str) -> Option<u64> {
    asked(query, name).parse().ok()
}

pub fn text<'a>(body: &'a Value, name: &str) -> &'a str {
    body.get(name).and_then(Value::as_str).map_or("", str::trim)
}

/// Text that a client may have sent as a number, such as the number of a card.
pub fn text_or_number(body: &Value, name: &str) -> String {
    match body.get(name) {
        Some(Value::Number(number)) => number.to_string(),
        _ => text(body, name).to_owned(),
    }
}

pub fn number(body: &Value, name: &str) -> Option<i64> {
    body.get(name).and_then(val_to_i64)
}

/// The number of a row; 0, which no row has, when there is none.
pub fn id(body: &Value, name: &str) -> u64 {
    body.get(name).and_then(val_to_u64).unwrap_or(0)
}
