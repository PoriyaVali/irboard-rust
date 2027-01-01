//! The filter rows above the admin page's lists, as conditions for the database.
//!
//! A row nobody understands is refused and not left out: without it the list would show every
//! account, and the buttons beside it block or delete whatever the filter leaves.

use laravel::db::{self, AssertSqlSafe, Condition, Expr, IntoExpr};
use serde_json::Value;
use std::collections::BTreeMap;

const GIGABYTE: f64 = 1_073_741_824.0;

/// What is in a column, and how the page writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    /// Kept in bytes, asked for in gigabytes.
    Gigabytes,
}

/// A column of a list: the name PHP Irboard gives it, and where it is in this database.
pub struct Column {
    pub name: &'static str,
    kind: Kind,
    sql: &'static str,
}

impl Column {
    pub const fn new(name: &'static str, kind: Kind, sql: &'static str) -> Self {
        Self { name, kind, sql }
    }

    pub fn expr(&self) -> Expr {
        db::expr(db::raw!(AssertSqlSafe(self.sql)))
    }
}

pub fn find<'a>(columns: &'a [Column], name: &str) -> Option<&'a Column> {
    columns.iter().find(|column| column.name == name)
}

/// One row of the filter: a column, how to compare it, and with what.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub key: String,
    pub condition: String,
    pub value: String,
}

fn refused(message: &str) -> laravel::Error {
    laravel::abort_with(422, message)
}

impl Filter {
    /// From an address: `filter[0][key]=email&filter[0][condition]==&filter[0][value]=…`.
    pub fn of_query(query: &BTreeMap<String, String>) -> Vec<Self> {
        let mut rows: BTreeMap<&str, Self> = BTreeMap::new();
        for (name, value) in query {
            let Some((row, field)) = name.strip_prefix("filter[").and_then(|rest| rest.split_once("][")) else {
                continue;
            };
            let filter = rows.entry(row).or_default();
            let value = value.trim().to_owned();
            match field.trim_end_matches(']') {
                "key" => filter.key = value,
                "condition" => filter.condition = value,
                "value" => filter.value = value,
                _ => {}
            }
        }
        rows.into_values().collect()
    }

    /// From the `filter` of a body, a list of objects. None and an empty list are the same.
    pub fn of_body(body: &Value) -> laravel::Result<Vec<Self>> {
        let text = |row: &Value, field: &str| match row.get(field) {
            Some(Value::String(text)) => text.trim().to_owned(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(flag)) => u8::from(*flag).to_string(),
            _ => String::new(),
        };
        match body.get("filter") {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::String(empty)) if empty.trim().is_empty() => Ok(Vec::new()),
            Some(Value::Array(rows)) if rows.iter().all(Value::is_object) => Ok(rows
                .iter()
                .map(|row| Self {
                    key: text(row, "key"),
                    condition: text(row, "condition"),
                    value: text(row, "value"),
                })
                .collect()),
            Some(_) => Err(refused("فیلتر نامعتبر است")),
        }
    }

    pub fn apply(&self, columns: &[Column]) -> laravel::Result<Condition> {
        let column = find(columns, &self.key).ok_or_else(|| self.unknown())?;
        self.compare(column.expr(), column.kind)
    }

    pub fn unknown(&self) -> laravel::Error {
        refused(if self.key.is_empty() {
            "کلید فیلتر نمی‌تواند خالی باشد"
        } else {
            "فیلتر نامعتبر است"
        })
    }

    /// Compare `column` as this row says.
    pub fn compare(&self, column: Expr, kind: Kind) -> laravel::Result<Condition> {
        let Self { condition, value, .. } = self;
        if condition.is_empty() {
            return Err(refused("شرط فیلتر نمی‌تواند خالی باشد"));
        }
        if value.is_empty() {
            return Err(refused("مقدار فیلتر نمی‌تواند خالی باشد"));
        }
        // "بدون اشتراک" in the list of plans is the value "null".
        if kind != Kind::Text && value.eq_ignore_ascii_case("null") {
            return match condition.as_str() {
                "=" => Ok(column.is_null()),
                "!=" => Ok(column.is_not_null()),
                _ => Err(refused("مقدار فیلتر نامعتبر است")),
            };
        }
        // "About": the value somewhere in the text, as the page's only condition for addresses and notes.
        if matches!(condition.as_str(), "تقریبی" | "模糊" | "like") {
            return match kind {
                Kind::Gigabytes => Err(refused("شرط فیلتر نامعتبر است")),
                _ if condition == "like" => Ok(text(column, kind).like(value.as_str())),
                _ => Ok(text(column, kind).contains(value.as_str())),
            };
        }
        let compared = match kind {
            Kind::Text => compare(lower(column), condition, value.to_ascii_lowercase()),
            Kind::Number => match value.parse::<i64>() {
                Ok(number) => compare(column, condition, number),
                Err(_) => compare(column, condition, number(value)?),
            },
            Kind::Gigabytes => compare(column, condition, (number(value)? * GIGABYTE).round() as i64),
        };
        compared.ok_or_else(|| refused("شرط فیلتر نامعتبر است"))
    }
}

fn number(value: &str) -> laravel::Result<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .ok_or_else(|| refused("مقدار فیلتر نامعتبر است"))
}

/// Addresses are the same in capitals and small letters, as they are for MySQL.
fn lower(column: Expr) -> Expr {
    db::expr(db::raw!("lower({column})"))
}

fn text(column: Expr, kind: Kind) -> Expr {
    match kind {
        Kind::Text => column,
        Kind::Number | Kind::Gigabytes => db::expr(db::raw!("CAST({column} AS TEXT)")),
    }
}

fn compare(column: Expr, condition: &str, value: impl IntoExpr) -> Option<Condition> {
    Some(match condition {
        "=" => column.eq(value),
        "!=" => column.ne(value),
        ">" => column.gt(value),
        ">=" => column.ge(value),
        "<" => column.lt(value),
        "<=" => column.le(value),
        _ => return None,
    })
}
