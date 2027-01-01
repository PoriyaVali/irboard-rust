use crate::services::{auth_api, logging};
use laravel::http::{Middleware, Next, Request, Response};
use serde_json::json;
use std::time::Instant;

/// Marks a response that has a 5xx status by agreement and is no failure of the panel: the programs on the nodes read
/// words of PHP from it. Such a response is not logged. A deleted node asks again and again, and everybody can ask.
#[derive(Clone)]
pub struct Agreed;

/// Automatic audit & error logging middleware (PHP `RequestLog` parity).
/// Logs every mutating request on `/api/v1/admin/*`, `/admin/*`, and `/api/v1/staff/*`
/// (excluding high-volume chunked music uploads), every 401/403 on admin endpoints,
/// and every 5xx server error across the whole application.
pub struct AuditLogMiddleware;

impl Middleware for AuditLogMiddleware {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let method = request.method().as_str().to_owned();
        let path = request.path().to_owned();
        let raw_uri = request
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str().to_owned())
            .unwrap_or_else(|| path.clone());
        let host = request.host();
        let ip = request.ip().to_string();
        let user_id = auth_api::peek_jwt_user_id(request.header("authorization"), request.uri().query());
        let start = Instant::now();

        let response = next.run(request).await;
        let status = response.status().as_u16() as i32;
        let failed = status >= 500 && response.extensions().get::<Agreed>().is_none();
        let duration_ms = start.elapsed().as_millis() as u64;

        let is_mutating = matches!(method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE");
        let is_admin_path = path == "/admin" || path.starts_with("/admin/") || path.starts_with("/api/v1/admin/");
        let is_staff_path = path.starts_with("/api/v1/staff/") || path.starts_with("/reseller/");
        let is_upload_piece = path == "/api/v1/admin/music/upload/piece";

        let should_log = (is_mutating && (is_admin_path || is_staff_path) && !is_upload_piece)
            || failed
            || (is_admin_path && matches!(status, 401 | 403));

        if should_log {
            let (level, channel) = if failed {
                ("ERROR", "error")
            } else if is_admin_path && matches!(status, 401 | 403) {
                ("WARN", "security")
            } else if is_staff_path {
                ("INFO", "staff")
            } else {
                ("INFO", "audit")
            };
            let title = format!("{method} {path}");
            let detail = format!("HTTP {status} ({duration_ms}ms)");
            let ctx = json!({ "duration_ms": duration_ms, "status": status });
            logging::record_log(logging::LogEntry {
                user_id,
                level,
                channel,
                title: &title,
                host: &host,
                method: &method,
                uri: &raw_uri,
                ip: &ip,
                status,
                detail: &detail,
                data: None,
                context: Some(&ctx),
            })
            .await;
        }

        Ok(response)
    }
}
