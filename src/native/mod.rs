mod account;
mod admin;
mod commerce;
mod manage;
mod nodes;
mod support;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rusqlite::{Connection as Db, OptionalExtension, Params, params, types::ValueRef};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct Store {
    db: Arc<Mutex<Db>>,
    base: String,
    register: bool,
    attempts: Arc<Mutex<Vec<Instant>>>,
}
#[derive(Debug)]
struct Error(u16, &'static str);
type Result<T> = std::result::Result<T, Error>;
const INVALID: Error = Error(422, "ورودی نامعتبر است");
const DENIED: Error = Error(403, "نشست نامعتبر است یا منقضی شده");
const MISSING: Error = Error(404, "یافت نشد");
const INTERNAL: Error = Error(500, "خطای داخلی");
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => MISSING,
            rusqlite::Error::SqliteFailure(ref err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Error(409, "اطلاعات تکراری یا ناسازگار است")
            }
            _ => {
                eprintln!("database error: {:?}", e.sqlite_error_code());
                INTERNAL
            }
        }
    }
}
fn rows(db: &Db, sql: &str, args: impl Params) -> Result<V> {
    let mut stmt = db.prepare(sql)?;
    let mut cursor = stmt.query(args)?;
    let mut out = vec![];
    while let Some(row) = cursor.next()? {
        let mut v = json!({});
        for (i, k) in row.as_ref().column_names().iter().enumerate() {
            v[*k] = match row.get_ref(i)? {
                ValueRef::Integer(n) => json!(n),
                ValueRef::Null => V::Null,
                ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                _ => return Err(INTERNAL),
            };
        }
        out.push(v)
    }
    Ok(V::Array(out))
}
fn one(db: &Db, sql: &str, args: impl Params) -> Result<V> {
    rows(db, sql, args)?
        .as_array_mut()
        .unwrap()
        .pop()
        .ok_or(MISSING)
}
fn field<'a>(p: &'a V, k: &str) -> Result<&'a str> {
    p[k].as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
        .ok_or(INVALID)
}
fn number(p: &V, k: &str) -> Result<i64> {
    p[k].as_i64()
        .or_else(|| p[k].as_str()?.parse().ok())
        .ok_or(INVALID)
}
fn token() -> String {
    Uuid::new_v4().simple().to_string()
}
fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn data(v: V) -> V {
    json!({"data":v})
}
fn parse(bytes: &[u8], is_json: bool) -> Result<V> {
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    let v: V = if is_json {
        serde_json::from_slice(bytes).map_err(|_| INVALID)?
    } else {
        serde_urlencoded::from_bytes(bytes).map_err(|_| INVALID)?
    };
    if v.is_object() { Ok(v) } else { Err(INVALID) }
}
fn dispatch(
    store: Store,
    uri: axum::http::Uri,
    method: Method,
    h: HeaderMap,
    body: Bytes,
) -> Result<Response> {
    let path = uri.path().trim_start_matches("/api/v1/");
    let is_json = h
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    let mut p = parse(uri.query().unwrap_or("").as_bytes(), false)?;
    if method == Method::HEAD && path == "user/resetSecurity" {
        return Err(Error(405, "GET required"));
    }
    if ["password", "old_password", "new_password"]
        .iter()
        .any(|k| p.get(k).is_some())
    {
        return Err(INVALID);
    }
    if method == Method::POST {
        let fields = parse(&body, is_json)?;
        p.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    let auth = h
        .get(header::AUTHORIZATION)
        .and_then(|s| s.to_str().ok())
        .or_else(|| p["auth_data"].as_str())
        .unwrap_or("");
    let auth = auth.strip_prefix("Bearer ").unwrap_or(auth);
    if path.starts_with("passport/") || path == "user/changePassword" {
        let mut times = store.attempts.lock().map_err(|_| INTERNAL)?;
        times.retain(|t| t.elapsed() < Duration::from_secs(60));
        if times.len() >= 30 {
            return Err(Error(429, "کمی بعد تلاش کنید"));
        }
        times.push(Instant::now());
    }
    let mut db = store.db.lock().map_err(|_| INTERNAL)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let result = if path == "/api/v2/server/config" {
        nodes::config(&tx, &h, &p)?
    } else if let Some(route) = path.strip_prefix("admin/") {
        let key = h
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or(DENIED)?;
        let ok: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM admin_access WHERE digest=? AND expires>unixepoch())",
            [digest(key)],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(DENIED);
        }
        let v = admin::handle(&tx, route, &p)?;
        if method == Method::POST {
            tx.execute(
                "INSERT INTO admin_events(action,target) VALUES(?,?)",
                params![route, p.get("id").map(V::to_string)],
            )?;
        }
        Json(v).into_response()
    } else if path == "client/subscribe" {
        commerce::feed(&tx, &p)?
    } else if path.starts_with("passport/") {
        Json(account::authenticate(&tx, path, &p, store.register)?).into_response()
    } else {
        let uid:i64=tx.query_row("SELECT user_id FROM sessions JOIN users ON users.id=user_id WHERE digest=? AND expires>unixepoch() AND banned=0",[digest(auth)],|r|r.get(0)).optional()?.ok_or(DENIED)?;
        let route = path.trim_start_matches("user/");
        let v = if route.starts_with("knowledge/") {
            admin::knowledge(&tx, route, &p, false)?
        } else if route == "coupon/check" {
            json!({"data":commerce::coupon(&tx, uid, field(&p, "code")?)?,"is_gift":false})
        } else if route.starts_with("order/")
            || route.starts_with("plan/")
            || matches!(route, "getSubscribe" | "resetSecurity")
        {
            commerce::handle(&tx, uid, route, &p, &store.base)?
        } else if route.starts_with("ticket/") || route == "notice/fetch" {
            support::handle(&tx, uid, route, &p)?
        } else {
            account::handle(&tx, uid, route, &p, auth)?
        };
        Json(v).into_response()
    };
    tx.commit()?;
    Ok::<_, Error>(result)
}
async fn api(
    State(store): State<Store>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let result = tokio::task::spawn_blocking(move || dispatch(store, uri, method, h, body))
        .await
        .unwrap_or(Err(INTERNAL));
    let mut response = result.unwrap_or_else(|Error(code, msg)| {
        (
            StatusCode::from_u16(code).unwrap(),
            Json(json!({"message":msg})),
        )
            .into_response()
    });
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response
}

pub fn open(
    path: &str,
    base: &str,
    register: bool,
) -> std::result::Result<Option<Router>, Box<dyn std::error::Error>> {
    if path.is_empty() || path == ":memory:" {
        return Err("use a persistent IRBOARD_DB file".into());
    }
    let db = Db::open(path)?;
    db.execute_batch(include_str!("schema.sql"))?;
    if env::args().len() > 1 {
        manage::run(&db, env::args().skip(1).collect())?;
        return Ok(None);
    }
    let mut r = admin::router().route("/api/v2/server/config", get(api).post(api));
    for name in [
        "user/knowledge/fetch",
        "user/knowledge/getCategory",
        "user/info",
        "user/checkLogin",
        "user/getStat",
        "user/stat/getTrafficLog",
        "user/resetSecurity",
        "user/getActiveSession",
        "user/comm/config",
        "user/getSubscribe",
        "user/plan/fetch",
        "user/order/fetch",
        "user/order/detail",
        "user/order/check",
        "user/order/getPaymentMethod",
        "user/ticket/fetch",
        "user/notice/fetch",
        "client/subscribe",
    ] {
        r = r.route(&format!("/api/v1/{name}"), get(api))
    }
    for name in [
        "passport/auth/register",
        "passport/auth/login",
        "user/changePassword",
        "user/update",
        "user/removeActiveSession",
        "user/coupon/check",
        "user/logout",
        "user/order/save",
        "user/order/checkout",
        "user/order/cancel",
        "user/ticket/save",
        "user/ticket/reply",
        "user/ticket/close",
    ] {
        r = r.route(&format!("/api/v1/{name}"), post(api))
    }
    Ok(Some(
        r.layer(axum::extract::DefaultBodyLimit::max(32768))
            .with_state(Store {
                db: Arc::new(Mutex::new(db)),
                base: base.trim_end_matches('/').into(),
                register,
                attempts: Default::default(),
            }),
    ))
}
