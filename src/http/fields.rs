//! The fields of a request as PHP's `$request->input()` gives them: those of its body and those of its address together,
//! each read with PHP's casts.

use crate::{http::middleware::api_compat::parse_php_form_to_json, services::profiles::php};
use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection},
    http::header::CONTENT_TYPE,
};
use serde_json::{Map, Value};

/// The fields of a request's body and of its address; those of the body come first.
#[derive(Debug, Clone, Default)]
pub struct Fields(pub Map<String, Value>);

impl<S: Send + Sync> FromRequest<S> for Fields {
    type Rejection = JsonRejection;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let mut fields = Map::new();
        if let Value::Object(query) = parse_php_form_to_json(request.uri().query().unwrap_or_default().as_bytes()) {
            fields.extend(query);
        }
        let kind = request.headers().get(CONTENT_TYPE).and_then(|kind| kind.to_str().ok());
        if kind.is_some_and(|kind| kind.starts_with("application/json"))
            && let Json(Value::Object(body)) = Json::from_request(request, state).await?
        {
            fields.extend(body);
        }
        Ok(Self::from(Value::Object(fields)))
    }
}

impl From<Value> for Fields {
    fn from(fields: Value) -> Self {
        match fields {
            Value::Object(fields) => Self(fields),
            _ => Self::default(),
        }
    }
}

impl Fields {
    /// Whether the field was sent, be it empty.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The field, unless it is missing or null.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    /// `(string)`: an empty text for what is no text.
    pub fn text(&self, name: &str) -> String {
        self.get(name).map(php::text).unwrap_or_default()
    }

    /// `(int)`
    pub fn int(&self, name: &str) -> i64 {
        self.get(name).map_or(0, php::int)
    }

    /// The number of a row; 0 is none.
    pub fn id(&self, name: &str) -> u64 {
        u64::try_from(self.int(name)).unwrap_or(0)
    }

    pub fn yes(&self, name: &str) -> bool {
        self.get(name).is_some_and(yes)
    }

    /// The switch [name], or nothing when it was not sent.
    pub fn switch(&self, name: &str) -> Option<bool> {
        self.has(name).then(|| self.yes(name))
    }

    /// The numbers in a list, each once, in the order given.
    pub fn ids(&self, name: &str) -> Vec<u64> {
        self.get(name).map(ids).unwrap_or_default()
    }

    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.0.insert(name.to_owned(), value.into());
        self
    }
}

/// `filter_var($value, FILTER_VALIDATE_BOOLEAN)`
pub fn yes(value: &Value) -> bool {
    !matches!(value, Value::Array(_) | Value::Object(_))
        && matches!(
            php::text(value).trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        )
}

/// Distinct positive numbers in the order given; anything but a list holds none.
pub fn ids(value: &Value) -> Vec<u64> {
    let values: Vec<&Value> = match value {
        Value::Array(list) => list.iter().collect(),
        Value::Object(map) => map.values().collect(),
        _ => Vec::new(),
    };
    let mut found = Vec::with_capacity(values.len());
    let mut seen = std::collections::HashSet::new();
    for value in values {
        if matches!(value, Value::Array(_) | Value::Object(_)) {
            continue;
        }
        if let Ok(id @ 1..) = u64::try_from(php::int(value))
            && seen.insert(id)
        {
            found.push(id);
        }
    }
    found
}
