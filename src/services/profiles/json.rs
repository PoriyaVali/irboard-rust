//! JSON as PHP writes it. Some clients keep links and files as texts, and administrators compare them.

use serde_json::Value;
use std::fmt::Write as _;

/// What PHP's `json_encode` leaves as it is.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub slashes: bool,
    pub unicode: bool,
}

/// Without any option: slashes and everything beyond ASCII escaped.
pub const ESCAPED: Options = Options {
    slashes: false,
    unicode: false,
};
/// `JSON_UNESCAPED_SLASHES`
pub const SLASHES: Options = Options {
    slashes: true,
    unicode: false,
};
/// `JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE`
pub const UNESCAPED: Options = Options {
    slashes: true,
    unicode: true,
};

pub fn encode(value: &Value, options: Options) -> String {
    let mut out = String::new();
    write(&mut out, value, options);
    out
}

fn write(out: &mut String, value: &Value, options: Options) {
    match value {
        Value::String(text) => self::text(out, text, options),
        Value::Array(list) => {
            out.push('[');
            for (i, value) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(out, value, options);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, value)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                self::text(out, key, options);
                out.push(':');
                write(out, value, options);
            }
            out.push('}');
        }
        plain => _ = write!(out, "{plain}"),
    }
}

fn text(out: &mut String, text: &str, options: Options) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if !options.slashes => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Line separators stay escaped: JavaScript once could not read them.
            c if c < ' ' || (!c.is_ascii() && (!options.unicode || matches!(c, '\u{2028}' | '\u{2029}'))) => {
                let mut units = [0; 2];
                for unit in c.encode_utf16(&mut units) {
                    _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn texts_are_escaped_as_in_php() {
        let value = json!({"a/b": "🚀 \"پ\"\\\n\u{1}\u{2028}", "n": [1, 1.5, true, null, {}]});
        assert_eq!(
            encode(&value, ESCAPED),
            r#"{"a\/b":"\ud83d\ude80 \"\u067e\"\\\n\u0001\u2028","n":[1,1.5,true,null,{}]}"#
        );
        assert_eq!(
            encode(&value, UNESCAPED),
            r#"{"a/b":"🚀 \"پ\"\\\n\u0001\u2028","n":[1,1.5,true,null,{}]}"#
        );
    }
}
