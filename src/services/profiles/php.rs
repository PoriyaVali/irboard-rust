//! What PHP calls set, empty and equal, for the values of a node's JSON columns. The profile classes of PHP Irboard
//! decide by these rules, and admins' data relies on them: `"0"` is empty, `"1"` equals 1, a missing value is null.

use serde_json::{Map, Value};

/// A node as PHP's profile classes get it: one entry per column.
pub type Row = Map<String, Value>;

/// Setting one column after the other, in the order clients see them.
pub trait Set {
    fn set(&mut self, column: &str, value: impl Into<Value>);
}

impl Set for Row {
    fn set(&mut self, column: &str, value: impl Into<Value>) {
        self.insert(column.to_owned(), value.into());
    }
}

/// The value under a path of keys, unless it is missing or null (`isset`).
pub fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut value = Some(value);
    for key in path {
        value = match value? {
            Value::Object(map) => map.get(*key),
            Value::Array(list) => key.parse::<usize>().ok().and_then(|i| list.get(i)),
            _ => None,
        };
    }
    value.filter(|v| !v.is_null())
}

/// The first of these columns that is there and not null, as in `$row['a'] ?? $row['b']`.
pub fn first<'a>(row: &'a Row, columns: &[&str]) -> Option<&'a Value> {
    columns
        .iter()
        .find_map(|column| row.get(*column).filter(|v| !v.is_null()))
}

/// `!empty($value)`
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty() && s != "0",
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// The value itself, when it is not empty in PHP's sense.
pub fn filled(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| truthy(v))
}

/// `(int)$value`
pub fn int(value: &Value) -> i64 {
    match value {
        Value::Null => 0,
        Value::Bool(b) => i64::from(*b),
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Value::String(s) => leading_number(s),
        Value::Array(list) => i64::from(!list.is_empty()),
        Value::Object(map) => i64::from(!map.is_empty()),
    }
}

/// The number a text begins with, as PHP reads `"12 ms"` as 12 and `"fast"` as 0.
fn leading_number(text: &str) -> i64 {
    let text = text.trim_start_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    let digits = |from: usize| from + text[from..].bytes().take_while(u8::is_ascii_digit).count();
    let start = usize::from(text.starts_with(['-', '+']));
    let whole = digits(start);
    let mut end = whole;
    if text[end..].starts_with('.') {
        let fraction = digits(end + 1);
        if fraction > end + 1 || whole > start {
            end = fraction;
        }
    }
    if end > start && text[end..].starts_with(['e', 'E']) {
        let sign = usize::from(text[end + 1..].starts_with(['-', '+']));
        let exponent = digits(end + 1 + sign);
        if exponent > end + 1 + sign {
            end = exponent;
        }
    }
    if end == whole && end > start {
        return text[..end]
            .parse()
            .unwrap_or(if text.starts_with('-') { i64::MIN } else { i64::MAX });
    }
    text[..end].parse::<f64>().map_or(0, |n| n as i64)
}

/// `$value == 1`, for the switches admins' forms store as 1, "1" or true.
pub fn is_one(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() == Some(1.0),
        Some(Value::String(s)) => s.trim().parse::<f64>() == Ok(1.0),
        _ => false,
    }
}

/// `is_numeric($value)`
pub fn is_numeric(value: &Value) -> bool {
    match value {
        Value::Number(_) => true,
        Value::String(text) => is_numeric_text(text.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}'])),
        _ => false,
    }
}

/// `is_numeric($text)`, for a text without white space around it.
pub fn is_numeric_text(text: &str) -> bool {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let text = text.strip_prefix(['-', '+']).unwrap_or(text);
    let whole = digits(text);
    let mut rest = &text[whole..];
    let mut fraction = 0;
    if let Some(after) = rest.strip_prefix('.') {
        fraction = digits(after);
        rest = &after[fraction..];
    }
    if whole + fraction == 0 {
        return false;
    }
    match rest.strip_prefix(['e', 'E']) {
        Some(exponent) => {
            let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
            !exponent.is_empty() && digits(exponent) == exponent.len()
        }
        None => rest.is_empty(),
    }
}

/// `filter_var($value, FILTER_VALIDATE_BOOLEAN, FILTER_NULL_ON_FAILURE)`
pub fn as_bool(value: &Value) -> Option<bool> {
    let text = match value {
        Value::Bool(flag) => return Some(*flag),
        Value::Number(_) => text(value),
        Value::String(text) => text.trim().to_ascii_lowercase(),
        _ => return None,
    };
    match text.as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" | "" => Some(false),
        _ => None,
    }
}

/// What the value becomes inside a text. Lists have no text; PHP writes the word "Array" and warns.
pub fn text(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) | Value::Array(_) | Value::Object(_) => String::new(),
        Value::Bool(true) => "1".to_owned(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{f:.0}"),
            _ => n.to_string(),
        },
        Value::String(s) => s.clone(),
    }
}

/// The text of the first of these columns that is set, or an empty text.
pub fn text_of(row: &Row, columns: &[&str]) -> String {
    first(row, columns).map(text).unwrap_or_default()
}

/// The first of these columns as a text, when it holds more than `""` or `"0"`.
pub fn filled_text(row: &Row, columns: &[&str]) -> Option<String> {
    filled(first(row, columns)).map(text).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_count_as_they_do_in_php() {
        for empty in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!("0"),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&empty), "{empty}");
        }
        for filled in [
            json!(true),
            json!(-1),
            json!("0.0"),
            json!(" "),
            json!("no"),
            json!([0]),
            json!({"a": null}),
        ] {
            assert!(truthy(&filled), "{filled}");
        }
        for (value, number) in [
            (json!("12 ms"), 12),
            (json!(" -7"), -7),
            (json!("1e3x"), 1000),
            (json!("1.9"), 1),
            (json!("e5"), 0),
            (json!("-"), 0),
            (json!("."), 0),
            (json!(""), 0),
            (json!("99999999999999999999"), i64::MAX),
            (json!(true), 1),
            (json!(2.7), 2),
            (json!([1]), 1),
        ] {
            assert_eq!(int(&value), number, "{value}");
        }
        assert!(is_one(Some(&json!("1"))) && is_one(Some(&json!(true))) && is_one(Some(&json!(1.0))));
        assert!(!is_one(Some(&json!("true"))) && !is_one(Some(&json!(2))) && !is_one(None));
        assert_eq!(
            text(&json!(1.0)) + &text(&json!(0.5)) + &text(&json!(true)) + &text(&json!(null)),
            "10.51"
        );
    }

    #[test]
    fn numbers_and_switches_are_told_from_texts() {
        for number in ["1", "-1.5", "+.5", "5.", "1e5", "1E+5", " 7", "7 "] {
            assert!(is_numeric(&json!(number)), "{number}");
        }
        for text in ["", ".", "1e", "e5", "0x1f", "1 2", "a"] {
            assert!(!is_numeric(&json!(text)), "{text}");
        }
        let flags = [
            json!("Yes"),
            json!(1),
            json!(" off "),
            json!(""),
            json!("2"),
            json!(null),
            json!([1]),
        ];
        let read = [Some(true), Some(true), Some(false), Some(false), None, None, None];
        assert_eq!(flags.each_ref().map(as_bool), read);
    }

    #[test]
    fn a_path_ends_at_null_and_at_plain_values() {
        let settings = json!({"headers": {"Host": ["a", "b"], "X": null}, "path": "/"});
        assert_eq!(at(&settings, &["headers", "Host", "1"]), Some(&json!("b")));
        assert_eq!(at(&settings, &["headers", "X"]), None);
        assert_eq!(at(&settings, &["path", "Host"]), None);
        assert_eq!(at(&settings, &[]), Some(&settings));
    }
}
