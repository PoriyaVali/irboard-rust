//! Refusals an app has to tell apart.

use serde_json::{Map, Value, json};
use std::fmt;

/// Why something was refused, with a `code` beside the message. The person reads the message; the
/// app goes by the code: ask for a new price, load the chart again, show the order that is open.
#[derive(Debug)]
pub struct Refusal {
    code: &'static str,
    message: String,
    details: Map<String, Value>,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    pub fn answer(&self) -> Value {
        let mut answer = self.details.clone();
        answer.insert("message".into(), json!(self.message));
        answer.insert("code".into(), json!(self.code));
        Value::Object(answer)
    }
}

pub fn refuse(status: u16, code: &'static str, message: impl Into<String>) -> laravel::Error {
    refuse_with(status, code, message, Map::new())
}

/// `details` go into the answer beside the message and the code.
pub fn refuse_with(
    status: u16,
    code: &'static str,
    message: impl Into<String>,
    details: Map<String, Value>,
) -> laravel::Error {
    laravel::Error::new(
        status,
        Refusal {
            code,
            message: message.into(),
            details,
        },
    )
}
