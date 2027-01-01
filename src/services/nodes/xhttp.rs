//! A node's XHTTP settings as Xray reads them (PHP Irboard: `Xhttp::normalize()` and `Xhttp::forNode()`).
//!
//! The admin's form sends every value as a text, and Xray refuses a flag or a number that is one, so the node never came
//! up. It also refuses `[]`, which PHP makes of an empty object, where it wants an object.

use crate::services::{profiles::php::Row, protocols::val_to_bool};
use serde_json::{Map, Value};

/// Flags and plain integers; the other options are texts, or ranges, which Xray also takes as texts.
const FLAGS: [&str; 3] = ["noGRPCHeader", "noSSEHeader", "xPaddingObfsMode"];
const INTEGERS: [&str; 2] = ["scMaxBufferedPosts", "serverMaxHeaderBytes"];
/// What Xray reads as an object. An empty one means nothing.
const OBJECTS: [&str; 3] = ["headers", "xmux", "downloadSettings"];

/// The settings in Xray's types. They are saved like this and mended again when they are served.
pub fn normalize(settings: &Value) -> Value {
    let Value::Object(settings) = settings else {
        return settings.clone();
    };
    let mut settings = level(settings.clone());
    let extra = match settings.remove("extra") {
        Some(Value::String(text)) => match serde_json::from_str(&text) {
            Ok(read @ (Value::Object(_) | Value::Array(_))) => Some(read),
            _ => Some(Value::String(text)),
        },
        Some(Value::Null) | None => None,
        extra => extra,
    };
    // Even an empty extra says something: that the settings are extra's and not these.
    match extra {
        Some(Value::Object(extra)) => _ = settings.insert("extra".to_owned(), level(extra).into()),
        Some(Value::Array(list)) if list.is_empty() => _ = settings.insert("extra".to_owned(), Map::new().into()),
        Some(extra) => _ = settings.insert("extra".to_owned(), extra),
        None => {}
    }
    settings.into()
}

fn level(mut level: Row) -> Row {
    flags(&mut level, &FLAGS);
    integers(&mut level, &INTEGERS);
    if let Some(Value::Object(xmux)) = level.get_mut("xmux") {
        integers(xmux, &["hKeepAlivePeriod"]);
    }
    if let Some(Value::Object(download)) = level.get_mut("downloadSettings") {
        stream(download);
    }
    drop_empty(&mut level, &OBJECTS);
    level
}

/// `downloadSettings` is a whole stream configuration of Xray's.
fn stream(settings: &mut Row) {
    integers(settings, &["port"]);
    if let Some(xhttp) = settings.get_mut("xhttpSettings") {
        *xhttp = normalize(xhttp);
    }
    if let Some(Value::Object(tls)) = settings.get_mut("tlsSettings") {
        flags(tls, &["allowInsecure", "disableSystemRoot", "enableSessionResumption"]);
    }
    if let Some(Value::Object(reality)) = settings.get_mut("realitySettings") {
        flags(reality, &["show"]);
    }
    if let Some(Value::Object(socket)) = settings.get_mut("sockopt") {
        flags(socket, &["acceptProxyProtocol", "tcpMptcp", "penetrate", "v6only"]);
        integers(
            socket,
            &[
                "mark",
                "tcpKeepAliveInterval",
                "tcpKeepAliveIdle",
                "tcpUserTimeout",
                "tcpMaxSeg",
                "tcpWindowClamp",
                // A flag too, or how many connections may wait.
                "tcpFastOpen",
            ],
        );
        if socket.get("tcpFastOpen").is_some_and(Value::is_string) {
            flags(socket, &["tcpFastOpen"]);
        }
    }
    drop_empty(
        settings,
        &["tlsSettings", "realitySettings", "sockopt", "xhttpSettings"],
    );
}

fn flags(row: &mut Row, names: &[&str]) {
    for name in names {
        if let Some(value) = row.get_mut(*name)
            && let Some(flag) = val_to_bool(value)
        {
            *value = flag.into();
        }
    }
}

fn integers(row: &mut Row, names: &[&str]) {
    for name in names {
        if let Some(value) = row.get_mut(*name)
            && let Some(number) = value.as_str().and_then(|text| text.trim().parse::<i64>().ok())
        {
            *value = number.into();
        }
    }
}

fn drop_empty(row: &mut Row, names: &[&str]) {
    row.retain(|name, value| {
        !names.contains(&name.as_str())
            || match value {
                Value::Null => false,
                Value::Array(list) => !list.is_empty(),
                Value::Object(map) => !map.is_empty(),
                _ => true,
            }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_form_s_texts_become_what_xray_reads() {
        assert_eq!(
            normalize(&json!({
                "path": "/x", "host": null, "mode": "auto", "noGRPCHeader": "true", "scMaxBufferedPosts": "30",
                "scMaxEachPostBytes": "1000000", "headers": [], "xmux": {"maxConcurrency": "16-32", "hKeepAlivePeriod": "0"},
                "extra": "{\"noSSEHeader\":\"0\",\"headers\":{},\"xPaddingObfsMode\":\"maybe\",\"downloadSettings\":{\"port\":\"443\",\"sockopt\":{\"tcpFastOpen\":\"true\",\"mark\":\"255\"},\"tlsSettings\":[]}}",
            })),
            json!({
                "path": "/x", "host": null, "mode": "auto", "noGRPCHeader": true, "scMaxBufferedPosts": 30,
                "scMaxEachPostBytes": "1000000", "xmux": {"maxConcurrency": "16-32", "hKeepAlivePeriod": 0},
                "extra": {"noSSEHeader": false, "xPaddingObfsMode": "maybe",
                    "downloadSettings": {"port": 443, "sockopt": {"tcpFastOpen": true, "mark": 255}}},
            })
        );
        assert_eq!(normalize(&json!({"extra": []})), json!({"extra": {}}));
        assert_eq!(normalize(&json!({"extra": null, "path": "/"})), json!({"path": "/"}));
        assert_eq!(normalize(&Value::Null), Value::Null);
    }
}
