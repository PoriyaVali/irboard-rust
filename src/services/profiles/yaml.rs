//! YAML as PHP Irboard writes it: Symfony's dumper with the first two levels in blocks and the rest on one line.
//! Administrators compare the files, and some clients read them line by line.

use super::php::{Row, is_numeric_text};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Number, Value};
use std::fmt::Write as _;

const INDENT: usize = 4;
const BLOCK_LEVELS: usize = 2;

/// `Yaml::dump($value, 2, 4, Yaml::DUMP_EMPTY_ARRAY_AS_SEQUENCE)`
pub fn dump(value: &Value) -> String {
    let mut out = String::with_capacity(16 * 1024);
    block(&mut out, value, BLOCK_LEVELS, 0);
    out
}

/// The value on one line, as the dumper writes it below its blocks.
#[cfg(test)]
fn line(value: &Value) -> String {
    let mut out = String::new();
    inline(&mut out, value);
    out
}

fn block(out: &mut String, value: &Value, levels: usize, indent: usize) {
    if levels == 0 || !is_filled_array(value) {
        indentation(out, indent);
        inline(out, value);
        return;
    }
    let in_block = levels > 1;
    let mut entry = |key: Option<&str>, value: &Value| {
        indentation(out, indent);
        match key {
            Some(key) => {
                self::key(out, key);
                out.push(':');
            }
            None => out.push('-'),
        }
        if in_block && is_filled_array(value) {
            out.push('\n');
            block(out, value, levels - 1, indent + INDENT);
        } else {
            out.push(' ');
            inline(out, value);
            out.push('\n');
        }
    };
    match value {
        Value::Object(map) if !is_list(map) => map.iter().for_each(|(key, value)| entry(Some(key), value)),
        Value::Object(map) => map.values().for_each(|value| entry(None, value)),
        Value::Array(list) => list.iter().for_each(|value| entry(None, value)),
        _ => {}
    }
}

fn indentation(out: &mut String, width: usize) {
    out.extend(std::iter::repeat_n(' ', width));
}

fn is_filled_array(value: &Value) -> bool {
    match value {
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => !map.is_empty(),
        _ => false,
    }
}

/// PHP's arrays do not tell a map with the keys 0, 1, 2 … from a list. An empty map is written as one, though: PHP's
/// `[]` in its place is refused by the clients.
fn is_list(map: &Row) -> bool {
    let mut keys = map.keys().enumerate();
    !map.is_empty() && keys.all(|(i, key)| key.parse() == Ok(i) && !(key.len() > 1 && key.starts_with(['0', '+'])))
}

fn inline(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => self::number(out, number),
        Value::String(text) => self::text(out, text),
        Value::Array(list) => items(out, list.iter()),
        Value::Object(map) if is_list(map) => items(out, map.values()),
        Value::Object(map) => {
            out.push_str("{ ");
            for (i, (key, value)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                self::key(out, key);
                out.push_str(": ");
                inline(out, value);
            }
            out.push_str(" }");
        }
    }
}

fn items<'a>(out: &mut String, values: impl Iterator<Item = &'a Value>) {
    out.push('[');
    for (i, value) in values.enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        inline(out, value);
    }
    out.push(']');
}

/// A key that looks like a number is one in PHP's arrays.
fn key(out: &mut String, key: &str) {
    if key.parse::<i64>().is_ok_and(|number| number.to_string() == key) {
        out.push_str(key);
    } else {
        text(out, key);
    }
}

fn number(out: &mut String, number: &Number) {
    match number.as_f64() {
        Some(float) if number.is_f64() => {
            let repr = float_text(float);
            out.push_str(&repr);
            // A whole number would be read back as an integer.
            if float.fract() == 0.0 && !repr.contains(['E', '.']) {
                out.push_str(".0");
            }
        }
        _ => _ = write!(out, "{number}"),
    }
}

/// `(string)$float` with PHP's default precision of 14 digits.
fn float_text(float: f64) -> String {
    const PRECISION: usize = 14;
    if float == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{float:.*e}", PRECISION - 1);
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return scientific;
    };
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |digits: &str| match digits.contains('.') {
        true => digits.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => digits.to_owned(),
    };
    if exponent < -4 || exponent >= PRECISION as i32 {
        let mantissa = trim(mantissa);
        let point = if mantissa.contains('.') { "" } else { ".0" };
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{mantissa}{point}E{sign}{}", exponent.abs());
    }
    trim(&format!("{float:.*}", (PRECISION as i32 - 1 - exponent) as usize))
}

fn text(out: &mut String, text: &str) {
    let is_control = |c: char| matches!(c, '\u{1}'..='\u{6}' | '\u{e}'..='\u{1a}' | '\u{1c}'..='\u{1f}');
    let is_escaped = |c: char| {
        matches!(
            c,
            '\0'..='\u{1f}' | '\u{7f}' | '\u{85}' | '\u{a0}' | '\u{2028}' | '\u{2029}'
        )
    };
    if text.is_empty() {
        out.push_str("''");
    } else if text.contains(is_control) {
        out.push_str("!!binary ");
        out.push_str(&BASE64_STANDARD.encode(text));
    } else if text.contains(is_escaped) {
        double_quoted(out, text);
    } else if means_something_else(text) {
        out.push('\'');
        for (i, part) in text.split('\'').enumerate() {
            if i > 0 {
                out.push_str("''");
            }
            out.push_str(part);
        }
        out.push('\'');
    } else {
        out.push_str(text);
    }
}

fn double_quoted(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\0"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\u{1b}' => out.push_str("\\e"),
            '\u{7f}' => out.push_str("\\x7f"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Whether the plain text would be read back as anything but this text.
fn means_something_else(text: &str) -> bool {
    const WORDS: [&str; 10] = ["null", "~", "true", "false", "y", "n", "yes", "no", "on", "off"];
    WORDS.iter().any(|word| word.eq_ignore_ascii_case(text))
        || text.contains(|c: char| {
            matches!(
                c,
                '\'' | '"' | ':' | '{' | '}' | '[' | ']' | ',' | '&' | '*' | '#' | '?'
            ) || is_space(c)
        })
        || text.starts_with(['-', '|', '<', '>', '=', '!', '%', '@', '`'])
        || is_numeric_text(text)
        || (text.starts_with(|c: char| c.is_ascii_digit()) && text.bytes().all(|b| b.is_ascii_digit() || b == b'_'))
        || text
            .get(..2)
            .filter(|prefix| prefix.eq_ignore_ascii_case("0x"))
            .is_some_and(|_| text.len() > 2 && text[2..].bytes().all(|b| b.is_ascii_hexdigit() || b == b'_'))
        || is_date(text)
}

/// `\s` of a pattern with the modifier u.
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{180e}'
}

/// `2001-12-14`. With a time it has a colon and is quoted for that.
fn is_date(text: &str) -> bool {
    let mut parts = text.split('-');
    let mut number = |lengths: std::ops::RangeInclusive<usize>| {
        parts
            .next()
            .is_some_and(|part| lengths.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
    };
    number(4..=4) && number(1..=2) && number(1..=2) && parts.next().is_none()
}

/// A YAML text as PHP's arrays hold it: every key a text, anchors and `<<` resolved.
pub fn parse(text: &str) -> Result<Value, serde_yaml_ng::Error> {
    let mut value: serde_yaml_ng::Value = serde_yaml_ng::from_str(text)?;
    value.apply_merge()?;
    Ok(from_yaml(value))
}

fn from_yaml(value: serde_yaml_ng::Value) -> Value {
    use serde_yaml_ng::Value as Yaml;
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(flag) => flag.into(),
        Yaml::Number(number) => match (number.as_i64(), number.as_u64()) {
            (Some(number), _) => number.into(),
            (None, Some(number)) => number.into(),
            _ => Number::from_f64(number.as_f64().unwrap_or(0.0)).map_or(Value::Null, Value::Number),
        },
        Yaml::String(text) => text.into(),
        Yaml::Sequence(list) => list.into_iter().map(from_yaml).collect(),
        Yaml::Mapping(map) => map
            .into_iter()
            .map(|(key, value)| (super::php::text(&from_yaml(key)), from_yaml(value)))
            .collect::<Row>()
            .into(),
        Yaml::Tagged(tagged) => from_yaml(tagged.value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_value_is_written_as_symfony_writes_it() {
        let recorded: Vec<(Value, String)> =
            serde_json::from_str(include_str!("../../../tests/fixtures/profiles/yaml.json")).unwrap();
        assert!(recorded.len() > 100);
        for (value, written) in recorded {
            assert_eq!(line(&value), written, "{value}");
        }
    }

    #[test]
    fn two_levels_are_blocks_and_the_rest_is_one_line() {
        let config = json!({
            "port": 7890, "tun": {"enable": true, "dns-hijack": ["any:53"], "empty": {}}, "empty": [],
            "proxies": [{"name": "A", "ws-opts": {"headers": {"Host": "a.b"}}}], "rules": ["MATCH,DIRECT"],
        });
        let text = dump(&config);
        assert_eq!(
            text,
            "port: 7890\ntun:\n    enable: true\n    dns-hijack: ['any:53']\n    empty: {  }\nempty: []\nproxies:\n    \
             - { name: A, ws-opts: { headers: { Host: a.b } } }\nrules:\n    - 'MATCH,DIRECT'\n"
        );
        assert_eq!(parse(&text).unwrap(), config);
    }

    #[test]
    fn a_template_may_use_anchors_and_merge_keys() {
        let text = "base: &b {type: select, 1: a}\ngroups:\n  - <<: *b\n    name: x\n    type: url-test\n";
        assert_eq!(
            parse(text).unwrap(),
            json!({"base": {"type": "select", "1": "a"}, "groups": [{"name": "x", "type": "url-test", "1": "a"}]})
        );
        assert!(parse("a: [").is_err());
    }
}
