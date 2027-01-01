use crate::services::auth_api;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Method, header};
use laravel::http::{Middleware, Next, Request, Response};
use percent_encoding::percent_decode_str;
use serde_json::{Map, Value};

const MAX_FORM_BYTES: usize = 16 * 1024 * 1024;

/// Fields that must always remain JSON strings even when composed only of digits
/// (passwords, tracking codes, tokens, phone numbers, card numbers, URLs, etc.).
const STRING_ONLY_FIELDS: &[&str] = &[
    "password",
    "old_password",
    "new_password",
    "password_confirmation",
    "email",
    "invite_email",
    "name",
    "title",
    "subject",
    "content",
    "message",
    "remarks",
    "note",
    "admin_note",
    "reason",
    "description",
    "code",
    "email_code",
    "invite_code",
    "gift_code",
    "trade_no",
    "callback_no",
    "token",
    "auth_data",
    "uuid",
    "tracking_number",
    "tracking_code",
    "card_number",
    "card_holder",
    "phone",
    "secret",
    "key",
    "host",
    "server_token",
    "telegram_bot_token",
    "telegram_bot_username",
    "mirror_secret",
    "payment_proxy_secret",
    "payment_proxy_url",
    "app_name",
    "app_url",
    "subscribe_url",
    "subscribe_path",
    "frontend_url",
    "background_url",
    "logo",
    "tos_url",
    "url",
    "download_url",
    "image_url",
    "link_url",
    "stream_url",
    "email_host",
    "email_username",
    "email_password",
    "email_encryption",
    "email_from_address",
    "email_template",
    "frontend_theme",
    "search",
    "query",
    "payment",
    "period",
    "protocol",
    "cipher",
    "network",
    "sni",
    "server_name",
    "servername",
    "flow",
    "public_key",
    "private_key",
    "short_id",
    "path",
    "service_name",
    "version",
    "tags",
    "lyrics",
    "artist",
    "album",
    "currency",
    "currency_symbol",
    "secure_path",
    "config",
    "withdraw_account",
    "giftcard",
    "handling_fee_percent",
    "chat_id",
    "merchant",
    "session_id",
    "obfs_password",
    "encryption_key",
    "client_random_prefix",
    "padding_scheme",
    "dest",
    "hostname",
    "custom_sni",
    "tunnel_host",
    "listen_ip",
    "dns_upstreams",
    "acme_email",
    "cert_chain_path",
    "cert_key_path",
    "provider",
    "dns_env",
    "cert_file",
    "key_file",
    "server_padding",
    "client_padding",
    "ech_server_name",
    "ech_key",
    "ech_config",
    "xver",
    "allow_insecure",
    "allowinsecure",
    "reject_unknown_sni",
    "gateway_host",
    "port_range",
    "auth_key",
    "network_id",
    "pre_shared_key",
];

/// Middleware providing 100% HTTP wire compatibility for Irboard's Umi Admin & User bundles:
/// - Forces `Accept: application/json` on `/api/*` so errors render as JSON `{ "message": "..." }`.
/// - Converts `application/x-www-form-urlencoded` bodies (including PHP bracket arrays like
///   `filter[0][key]=email`) into JSON for Axum `Json<Value>` handlers.
/// - Normalizes bodyless `POST`/`PUT`/`PATCH` requests to `{}` JSON.
pub struct ApiCompatMiddleware;

impl Middleware for ApiCompatMiddleware {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let ip = request.ip();
        request.extensions_mut().insert(ip);
        // Handlers that only see the headers find the address there (`auth_api::client_ip`). What the
        // visitor wrote into it, or in front of the proxies' addresses, does not count.
        if let Ok(ip) = HeaderValue::from_str(&ip.to_string()) {
            request.headers_mut().insert(auth_api::CLIENT_IP, ip);
        }
        if !request.uri().path().starts_with("/api/") {
            return Ok(next.run(request).await);
        }

        let mut http_req = request.into_http();

        // Ensure laravel-rust renders errors (403/422/500) as JSON on /api/*.
        let accept = http_req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if accept.is_empty() || accept == "*/*" || !accept.to_ascii_lowercase().contains("application/json") {
            http_req
                .headers_mut()
                .insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        }

        let is_body_method = matches!(*http_req.method(), Method::POST | Method::PUT | Method::PATCH);
        if is_body_method {
            let ct = http_req
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ct.starts_with("multipart/form-data") {
                // Leave multipart uploads completely untouched.
            } else if ct.starts_with("application/x-www-form-urlencoded") {
                let (mut parts, body) = http_req.into_parts();
                let bytes = to_bytes(body, MAX_FORM_BYTES)
                    .await
                    .map_err(|_| laravel::abort_with(413, "حجم درخواست بیش از حد مجاز است."))?;
                let json_val = parse_php_form_to_json(&bytes);
                let json_bytes = serde_json::to_vec(&json_val).unwrap_or_else(|_| b"{}".to_vec());
                parts
                    .headers
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                parts.headers.remove(header::CONTENT_LENGTH);
                if let Ok(len) = HeaderValue::from_str(&json_bytes.len().to_string()) {
                    parts.headers.insert(header::CONTENT_LENGTH, len);
                }
                http_req = axum::http::Request::from_parts(parts, Body::from(json_bytes));
            } else if ct.is_empty() || ct.starts_with("application/json") {
                let (mut parts, body) = http_req.into_parts();
                let bytes = to_bytes(body, MAX_FORM_BYTES)
                    .await
                    .map_err(|_| laravel::abort_with(413, "حجم درخواست بیش از حد مجاز است."))?;
                let out_bytes = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                    parts
                        .headers
                        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                    parts.headers.remove(header::CONTENT_LENGTH);
                    parts
                        .headers
                        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("2"));
                    b"{}".to_vec()
                } else {
                    let first = bytes.iter().find(|b| !b.is_ascii_whitespace()).copied();
                    if ct.is_empty() && matches!(first, Some(b'{') | Some(b'[')) {
                        parts
                            .headers
                            .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                    }
                    bytes.to_vec()
                };
                http_req = axum::http::Request::from_parts(parts, Body::from(out_bytes));
            }
        }

        request = Request::from_http(http_req);
        Ok(next.run(request).await)
    }
}

/// Parse PHP/Umi `application/x-www-form-urlencoded` body (including bracketed nested objects/arrays)
/// into a `serde_json::Value`.
pub fn parse_php_form_to_json(raw: &[u8]) -> Value {
    let text = String::from_utf8_lossy(raw);
    let mut root = Value::Object(Map::new());
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = decode_form_component(raw_k);
        if key.is_empty() {
            continue;
        }
        let val_str = decode_form_component(raw_v);
        let segments = parse_bracket_path(&key);
        let leaf_name = segments.last().map(String::as_str).unwrap_or("");
        let leaf_val = coerce_form_value(leaf_name, &val_str);
        insert_path(&mut root, &segments, leaf_val);
    }
    normalize_indexed_arrays(root)
}

fn decode_form_component(input: &str) -> String {
    let plus_as_space = input.replace('+', " ");
    percent_decode_str(&plus_as_space).decode_utf8_lossy().into_owned()
}

fn parse_bracket_path(key: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let Some((first, mut rest)) = key.split_once('[') else {
        segments.push(key.to_owned());
        return segments;
    };
    segments.push(first.to_owned());
    loop {
        if let Some((inside, after)) = rest.split_once(']') {
            segments.push(inside.to_owned());
            if let Some(next_rest) = after.strip_prefix('[') {
                rest = next_rest;
                continue;
            }
        } else if !rest.is_empty() {
            segments.push(rest.to_owned());
        }
        break;
    }
    segments
}

fn coerce_form_value(field_name: &str, raw: &str) -> Value {
    if raw.is_empty() {
        return Value::String(String::new());
    }
    let lower_name = field_name.to_ascii_lowercase();
    if STRING_ONLY_FIELDS.contains(&lower_name.as_str()) {
        return Value::String(raw.to_owned());
    }
    if raw.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if raw.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    // Preserve multi-digit strings with leading zero (e.g. OTPs, card fragments, ZIPs).
    let digits_only = raw.strip_prefix('-').unwrap_or(raw);
    if !digits_only.is_empty() && digits_only.bytes().all(|b| b.is_ascii_digit()) {
        if digits_only.len() > 1 && digits_only.starts_with('0') {
            return Value::String(raw.to_owned());
        }
        if let Ok(n) = raw.parse::<i64>() {
            return Value::Number(n.into());
        }
    }
    if let Some((int_part, frac_part)) = raw.split_once('.') {
        let int_digits = int_part.strip_prefix('-').unwrap_or(int_part);
        if !int_digits.is_empty()
            && !frac_part.is_empty()
            && int_digits.bytes().all(|b| b.is_ascii_digit())
            && frac_part.bytes().all(|b| b.is_ascii_digit())
            && let Ok(f) = raw.parse::<f64>()
            && let Some(num) = serde_json::Number::from_f64(f)
        {
            return Value::Number(num);
        }
    }
    Value::String(raw.to_owned())
}

fn insert_path(target: &mut Value, segments: &[String], leaf: Value) {
    if segments.is_empty() {
        return;
    }
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let map = target.as_object_mut().expect("object guaranteed");
    let seg = &segments[0];
    let key = if seg.is_empty() {
        // Handle `foo[]=a&foo[]=b` by assigning next sequential numeric index.
        let mut idx = 0usize;
        while map.contains_key(&idx.to_string()) {
            idx += 1;
        }
        idx.to_string()
    } else {
        seg.clone()
    };
    if segments.len() == 1 {
        map.insert(key, leaf);
    } else {
        let child = map.entry(key).or_insert_with(|| Value::Object(Map::new()));
        insert_path(child, &segments[1..], leaf);
    }
}

fn normalize_indexed_arrays(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            if !map.is_empty() {
                let mut indices = Vec::with_capacity(map.len());
                let mut all_numeric = true;
                for k in map.keys() {
                    if let Ok(idx) = k.parse::<usize>()
                        && idx.to_string() == *k
                    {
                        indices.push(idx);
                    } else {
                        all_numeric = false;
                        break;
                    }
                }
                if all_numeric {
                    indices.sort_unstable();
                    let mut arr = Vec::with_capacity(indices.len());
                    for idx in indices {
                        if let Some(v) = map.get(&idx.to_string()) {
                            arr.push(normalize_indexed_arrays(v.clone()));
                        }
                    }
                    return Value::Array(arr);
                }
            }
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k, normalize_indexed_arrays(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(normalize_indexed_arrays).collect()),
        other => other,
    }
}
