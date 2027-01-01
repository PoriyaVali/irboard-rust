use crate::models::{AuditLog, MailLog};
use laravel::{cache, db, model::create};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

const MAX_PAYLOAD_BYTES: usize = 65_535;
const SENSITIVE_QUERY_KEYS: &[&str] = &["auth_data", "token", "access_token", "password", "secret", "key"];
const SENSITIVE_BODY_KEYS: &[&str] = &[
    "password",
    "old_password",
    "new_password",
    "token",
    "secret",
    "auth_data",
    "telegram_bot_token",
    "mirror_secret",
    "payment_proxy_secret",
    "private_key",
    "data_base64",
    "resend_api_key",
    "recaptcha_key",
];

pub const SCHEDULE_HEARTBEAT_KEY: &str = "irboard:schedule_heartbeat";

/// Redact sensitive query parameters before writing a URI to logs.
pub fn sanitize_uri(uri: &str) -> String {
    let Some((path, query)) = uri.split_once('?') else {
        return uri.chars().take(500).collect();
    };
    let clean_query: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let Some((k, v)) = pair.split_once('=') else {
                return pair.to_owned();
            };
            if SENSITIVE_QUERY_KEYS.iter().any(|s| s.eq_ignore_ascii_case(k)) {
                format!("{k}=[REDACTED]")
            } else {
                format!("{k}={v}")
            }
        })
        .collect();
    let combined = format!("{path}?{}", clean_query.join("&"));
    combined.chars().take(500).collect()
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn redact_value(value: &Value, truncate_long: bool) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if SENSITIVE_BODY_KEYS.iter().any(|s| lower == *s) {
                    out.insert(k.clone(), json!("[REDACTED]"));
                } else {
                    out.insert(k.clone(), redact_value(v, truncate_long));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| redact_value(v, truncate_long)).collect()),
        Value::String(s) if truncate_long && s.len() > 500 => {
            json!(format!("{}… ({} bytes)", truncate_utf8(s, 200), s.len()))
        }
        other => other.clone(),
    }
}

/// Redact sensitive keys and keep serialized JSON under 64 KiB (PHP `MysqlLoggerHandler::fitting` parity).
pub fn fitting_json(value: &Value) -> String {
    let redacted = redact_value(value, false);
    let encoded = serde_json::to_string(&redacted).unwrap_or_default();
    if encoded.len() <= MAX_PAYLOAD_BYTES {
        return encoded;
    }
    let shrunk = redact_value(value, true);
    let shrunk_encoded = serde_json::to_string(&shrunk).unwrap_or_default();
    if shrunk_encoded.len() <= MAX_PAYLOAD_BYTES {
        return shrunk_encoded;
    }
    format!(
        "{}… ({} bytes)",
        truncate_utf8(&shrunk_encoded, MAX_PAYLOAD_BYTES.saturating_sub(32)),
        shrunk_encoded.len()
    )
}

pub struct LogEntry<'a> {
    pub user_id: Option<u64>,
    pub level: &'a str,
    pub channel: &'a str,
    pub title: &'a str,
    pub host: &'a str,
    pub method: &'a str,
    pub uri: &'a str,
    pub ip: &'a str,
    pub status: i32,
    pub detail: &'a str,
    pub data: Option<&'a Value>,
    pub context: Option<&'a Value>,
}

/// Write a structured entry to both `tracing` (stderr/daily file) and `audit_logs` in SQLite.
/// Failures to persist into SQLite never fail the caller request.
pub async fn record_log(entry: LogEntry<'_>) {
    let level = entry.level.trim().to_ascii_uppercase();
    let normalized_level = match level.as_str() {
        "TRACE" | "DEBUG" | "INFO" | "WARN" | "WARNING" | "ERROR" | "CRITICAL" => {
            if level == "WARNING" {
                "WARN"
            } else {
                level.as_str()
            }
        }
        _ => "INFO",
    };
    let channel = if entry.channel.trim().is_empty() {
        "app"
    } else {
        entry.channel.trim()
    };
    let clean_uri = sanitize_uri(entry.uri);
    let title: String = entry.title.chars().take(1000).collect();
    let host: String = entry.host.chars().take(255).collect();
    let method: String = entry.method.chars().take(16).collect();
    let ip: String = entry.ip.chars().take(128).collect();
    let detail: String = entry.detail.chars().take(2000).collect();
    let data_str = entry.data.map(fitting_json).unwrap_or_default();
    let ctx_str = entry.context.map(fitting_json).unwrap_or_default();

    match normalized_level {
        "ERROR" | "CRITICAL" => tracing::error!(
            target: "irboard::log",
            channel,
            user_id = ?entry.user_id,
            method = %method,
            uri = %clean_uri,
            status = entry.status,
            ip = %ip,
            "{title} {detail}"
        ),
        "WARN" => tracing::warn!(
            target: "irboard::log",
            channel,
            user_id = ?entry.user_id,
            method = %method,
            uri = %clean_uri,
            status = entry.status,
            ip = %ip,
            "{title} {detail}"
        ),
        "DEBUG" | "TRACE" => tracing::debug!(
            target: "irboard::log",
            channel,
            user_id = ?entry.user_id,
            method = %method,
            uri = %clean_uri,
            status = entry.status,
            ip = %ip,
            "{title} {detail}"
        ),
        _ => tracing::info!(
            target: "irboard::log",
            channel,
            user_id = ?entry.user_id,
            method = %method,
            uri = %clean_uri,
            status = entry.status,
            ip = %ip,
            "{title} {detail}"
        ),
    }

    if let Err(err) = create!(AuditLog {
        user_id: entry.user_id.map(|id| id as i64),
        level: normalized_level,
        channel,
        title: &title,
        host: &host,
        method: &method,
        uri: &clean_uri,
        ip: &ip,
        status: entry.status,
        detail: &detail,
        data: &data_str,
        context: &ctx_str,
    })
    .await
    {
        tracing::warn!(target: "irboard::log", error = %err, "failed to persist audit_log row");
    }
}

fn parse_level_filters(q: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(level) = q
        .get("level")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        out.push(("is".to_owned(), level.to_ascii_uppercase()));
    }
    // Support PHP V2Board FilterScope format: filter[0][key]=level&filter[0][condition]=in&filter[0][value]=ERROR
    for idx in 0..8 {
        let key_name = format!("filter[{idx}][key]");
        let cond_name = format!("filter[{idx}][condition]");
        let val_name = format!("filter[{idx}][value]");
        if let Some(k) = q.get(&key_name)
            && k.eq_ignore_ascii_case("level")
            && let Some(v) = q.get(&val_name).map(|s| s.trim()).filter(|s| !s.is_empty())
        {
            let cond = q
                .get(&cond_name)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_else(|| "is".to_owned());
            out.push((cond, v.to_ascii_uppercase()));
        }
    }
    out
}

/// Paginated, filterable query over `audit_logs` compatible with both PHP `getSystemLog` and Admin UI.
pub async fn query_system_logs(q: &BTreeMap<String, String>) -> laravel::Result<Value> {
    let current = q
        .get("current")
        .or_else(|| q.get("page"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let page_size = q
        .get("page_size")
        .or_else(|| q.get("pageSize"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(10, 200);
    let channel_filter = q
        .get("channel")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");
    let method_filter = q
        .get("method")
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty() && s != "ALL");
    let search_filter = q
        .get("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let level_filters = parse_level_filters(q);

    let all = AuditLog::query()
        .order_by(AuditLog::id.desc())
        .limit(1000)
        .get()
        .await?;

    let filtered: Vec<AuditLog> = all
        .into_iter()
        .filter(|row| {
            let row_level = row.level.to_ascii_uppercase();
            for (cond, val) in &level_filters {
                let matched = match cond.as_str() {
                    "not" => row_level != *val,
                    "like" => row_level.contains(val.as_str()),
                    "in" => val.split(',').any(|item| row_level == item.trim()),
                    _ => row_level == *val,
                };
                if !matched {
                    return false;
                }
            }
            if let Some(ref ch) = channel_filter
                && !row.channel.eq_ignore_ascii_case(ch)
            {
                return false;
            }
            if let Some(ref m) = method_filter
                && !row.method.eq_ignore_ascii_case(m)
            {
                return false;
            }
            if let Some(ref s) = search_filter {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    row.title, row.uri, row.detail, row.ip, row.context, row.channel
                )
                .to_ascii_lowercase();
                if !hay.contains(s.as_str()) {
                    return false;
                }
            }
            true
        })
        .collect();

    let total = filtered.len();
    let start = (current - 1).saturating_mul(page_size).min(total);
    let end = start.saturating_add(page_size).min(total);

    let data: Vec<Value> = filtered[start..end]
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "user_id": r.user_id,
                "level": r.level,
                "channel": r.channel,
                "title": if r.title.is_empty() { &r.detail } else { &r.title },
                "host": r.host,
                "method": r.method,
                "uri": r.uri,
                "ip": r.ip,
                "status": r.status,
                "detail": r.detail,
                "data": r.data,
                "context": r.context,
                "created_at": r.created_at.as_second(),
                "created_at_iso": r.created_at.to_string(),
            })
        })
        .collect();

    Ok(json!({
        "data": data,
        "total": total,
        "current": current,
        "page_size": page_size,
    }))
}

/// Paginated, filterable query over `mail_logs`.
pub async fn query_mail_logs(q: &BTreeMap<String, String>) -> laravel::Result<Value> {
    let current = q
        .get("current")
        .or_else(|| q.get("page"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let page_size = q
        .get("page_size")
        .or_else(|| q.get("pageSize"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(10, 200);
    let email_filter = q
        .get("email")
        .or_else(|| q.get("mail_search"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let status_filter = q
        .get("status")
        .or_else(|| q.get("mail_status"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");

    let all = MailLog::query().order_by(MailLog::id.desc()).limit(500).get().await?;

    let filtered: Vec<MailLog> = all
        .into_iter()
        .filter(|row| {
            if let Some(ref e) = email_filter
                && !row.email.to_ascii_lowercase().contains(e.as_str())
                && !row.subject.to_ascii_lowercase().contains(e.as_str())
            {
                return false;
            }
            if let Some(ref st) = status_filter {
                match st.as_str() {
                    "ok" | "success" if row.error.is_some() => return false,
                    "error" | "failed" if row.error.is_none() => return false,
                    _ => {}
                }
            }
            true
        })
        .collect();

    let total = filtered.len();
    let start = (current - 1).saturating_mul(page_size).min(total);
    let end = start.saturating_add(page_size).min(total);

    let data: Vec<Value> = filtered[start..end]
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "email": r.email,
                "subject": r.subject,
                "template": r.template,
                "error": r.error,
                "created_at": r.created_at.as_second(),
                "created_at_iso": r.created_at.to_string(),
            })
        })
        .collect();

    Ok(json!({
        "data": data,
        "total": total,
        "current": current,
        "page_size": page_size,
    }))
}

/// Clear system (`audit_logs`), mail (`mail_logs`), or both log tables.
pub async fn clear_logs(target: &str, older_than_days: Option<i64>) -> laravel::Result<u64> {
    let cutoff = older_than_days
        .filter(|&d| d > 0)
        .map(|d| laravel::now().timestamp().as_second() - d * 86_400);
    let mut removed = 0u64;

    if matches!(target, "system" | "audit" | "all") {
        let rows = if let Some(ts) = cutoff {
            let cutoff_str = laravel::time::Timestamp::from_second(ts).unwrap_or_else(|_| laravel::now().timestamp());
            let r = db::query!("DELETE FROM audit_logs WHERE created_at < {cutoff_str}")
                .statement()
                .await?;
            r.rows_affected()
        } else {
            let r = db::query!("DELETE FROM audit_logs").statement().await?;
            r.rows_affected()
        };
        removed += rows;
    }

    if matches!(target, "mail" | "all") {
        let rows = if let Some(ts) = cutoff {
            let cutoff_str = laravel::time::Timestamp::from_second(ts).unwrap_or_else(|_| laravel::now().timestamp());
            let r = db::query!("DELETE FROM mail_logs WHERE created_at < {cutoff_str}")
                .statement()
                .await?;
            r.rows_affected()
        } else {
            let r = db::query!("DELETE FROM mail_logs").statement().await?;
            r.rows_affected()
        };
        removed += rows;
    }

    Ok(removed)
}

/// Prune aged logs and stats (PHP `reset:log` parity).
pub async fn prune_old_logs(log_days: i64, stat_days: i64) -> laravel::Result<Value> {
    let now_sec = laravel::now().timestamp().as_second();
    let log_cutoff_sec = now_sec - log_days.max(1) * 86_400;
    let stat_cutoff_sec = now_sec - stat_days.max(1) * 86_400;
    let log_cutoff_ts =
        laravel::time::Timestamp::from_second(log_cutoff_sec).unwrap_or_else(|_| laravel::now().timestamp());

    let audit_deleted = db::query!("DELETE FROM audit_logs WHERE created_at < {log_cutoff_ts}")
        .statement()
        .await?
        .rows_affected();
    let mail_deleted = db::query!("DELETE FROM mail_logs WHERE created_at < {log_cutoff_ts}")
        .statement()
        .await?
        .rows_affected();
    let traffic_deleted = db::query!("DELETE FROM traffic_logs WHERE day < {stat_cutoff_sec}")
        .statement()
        .await?
        .rows_affected();
    let stat_servers_deleted = db::query!("DELETE FROM stat_servers WHERE day < {stat_cutoff_sec}")
        .statement()
        .await?
        .rows_affected();
    // A node repeats a report for minutes, not for days.
    let day_ago = laravel::time::Timestamp::from_second(now_sec - 86_400)?;
    db::query!("DELETE FROM traffic_reports WHERE created_at < {day_ago}")
        .delete()
        .await?;

    Ok(json!({
        "audit_logs_deleted": audit_deleted,
        "mail_logs_deleted": mail_deleted,
        "traffic_logs_deleted": traffic_deleted,
        "stat_servers_deleted": stat_servers_deleted,
        "log_days": log_days.max(1),
        "stat_days": stat_days.max(1),
    }))
}

fn logs_directory() -> PathBuf {
    let cfg = laravel::config();
    let p = &cfg.logging.path;
    if p.is_absolute() {
        p.clone()
    } else {
        cfg.app.base_path.join(p)
    }
}

/// List and tail `.log` files in `storage/logs` safely (path traversal protected).
pub async fn tail_log_files(requested_file: Option<&str>, max_lines: usize) -> laravel::Result<Value> {
    let dir = logs_directory();
    let mut files: Vec<(String, u64, i64)> = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".log") {
                continue;
            }
            if let Ok(meta) = entry.metadata().await
                && meta.is_file()
            {
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                files.push((name, meta.len(), modified));
            }
        }
    }
    files.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.cmp(&a.0)));

    let selected = requested_file
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\') && !name.contains(".."))
        .filter(|name| files.iter().any(|(f, _, _)| f == name))
        .map(ToOwned::to_owned)
        .or_else(|| files.first().map(|(f, _, _)| f.clone()));

    let limit = max_lines.clamp(10, 300);
    let lines: Vec<String> = if let Some(ref fname) = selected {
        let path = dir.join(fname);
        match tokio::fs::read_to_string(&path).await {
            Ok(content) => {
                let all_lines: Vec<&str> = content.lines().collect();
                let start = all_lines.len().saturating_sub(limit);
                all_lines[start..].iter().map(|s| (*s).to_owned()).collect()
            }
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let files_json: Vec<Value> = files
        .into_iter()
        .map(|(name, size, modified)| json!({ "name": name, "size": size, "modified": modified }))
        .collect();

    Ok(json!({
        "directory": dir.to_string_lossy(),
        "files": files_json,
        "active": selected,
        "lines": lines,
    }))
}

/// Real runtime stack, queue, scheduler heartbeat, and logging telemetry.
pub async fn queue_and_system_metrics() -> laravel::Result<Value> {
    let cfg = laravel::config();
    let session_driver = format!("{:?}", cfg.session.driver).to_ascii_lowercase();
    let uses_redis = cfg.cache.default == "redis" || session_driver == "redis" || cfg.queue.default == "redis";

    let (redis_ok, queue_depths) = if uses_redis {
        let probe = tokio::time::timeout(Duration::from_secs(2), async {
            let Ok(mut conn) = laravel::redis::default_connection() else {
                return (false, json!({ "default": 0, "high": 0 }));
            };
            let ping_res: Result<String, _> = laravel::redis::client::cmd("PING").query_async(&mut conn).await;
            let ok = ping_res.is_ok_and(|pong| pong.eq_ignore_ascii_case("PONG"));

            let (default_len, high_len) = match laravel::redis::connection("queue") {
                Ok(mut qconn) => {
                    let d: i64 = laravel::redis::client::cmd("LLEN")
                        .arg("queues:default")
                        .query_async(&mut qconn)
                        .await
                        .unwrap_or(0);
                    let h: i64 = laravel::redis::client::cmd("LLEN")
                        .arg("queues:high")
                        .query_async(&mut qconn)
                        .await
                        .unwrap_or(0);
                    (d, h)
                }
                Err(_) => (0, 0),
            };
            (ok, json!({ "default": default_len, "high": high_len }))
        })
        .await;
        match probe {
            Ok((ok, depths)) => (Some(ok), depths),
            Err(_) => (Some(false), json!({ "default": 0, "high": 0 })),
        }
    } else {
        (None, json!({ "default": 0, "high": 0 }))
    };

    let failed_jobs: i64 = match db::default_connection() {
        Ok(conn) => conn
            .query("SELECT COUNT(*) FROM failed_jobs")
            .scalar::<i64>()
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        Err(_) => 0,
    };

    let journal_mode: String = match db::default_connection() {
        Ok(conn) => conn
            .query("PRAGMA journal_mode")
            .scalar::<String>()
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "unknown".to_owned()),
        Err(_) => "unknown".to_owned(),
    };

    let audit_count: i64 = match db::default_connection() {
        Ok(conn) => conn
            .query("SELECT COUNT(*) FROM audit_logs")
            .scalar::<i64>()
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        Err(_) => 0,
    };

    let mail_log_count: i64 = match db::default_connection() {
        Ok(conn) => conn
            .query("SELECT COUNT(*) FROM mail_logs")
            .scalar::<i64>()
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        Err(_) => 0,
    };

    let now_sec = laravel::now().timestamp().as_second();
    let heartbeat = cache::get::<i64>(SCHEDULE_HEARTBEAT_KEY).await.ok().flatten();
    let schedule_ok = heartbeat.is_some_and(|ts| (now_sec - ts).abs() <= 180);
    let redis_connections: Vec<&str> = cfg.redis.connections.keys().map(String::as_str).collect();
    let log_channels: Vec<String> = cfg
        .logging
        .channels
        .iter()
        .map(|c| c.destination.name().to_owned())
        .collect();
    let log_format = format!("{:?}", cfg.logging.format).to_ascii_lowercase();

    Ok(json!({
        "schedule": schedule_ok,
        "schedule_last_heartbeat": heartbeat,
        "horizon": redis_ok.unwrap_or(cfg.queue.default == "sync"),
        "engine": "laravel-rust",
        "version": laravel::VERSION,
        "time": now_sec,
        "failed_jobs": failed_jobs,
        "queue_depths": queue_depths,
        "log_counts": {
            "audit_logs": audit_count,
            "mail_logs": mail_log_count,
        },
        "logging": {
            "level": cfg.logging.level.as_str(),
            "format": log_format,
            "channels": log_channels,
            "days": cfg.logging.days,
            "path": cfg.logging.path.to_string_lossy(),
        },
        "stack": {
            "database": cfg.database.default,
            "sqlite_journal_mode": journal_mode,
            "cache": cfg.cache.default,
            "session": session_driver,
            "queue": cfg.queue.default,
            "redis_connections": redis_connections,
            "redis_ok": redis_ok,
        },
    }))
}
