use crate::services::settings;
use axum::http::Uri;
use laravel::cache;
use laravel::http::{Middleware, Next, Request, Response};
use laravel::time::ToSpan;

pub const SECURE_PATH_CACHE_KEY: &str = "irboard:secure_path";

const RESERVED_PREFIXES: &[&str] = &[
    "guest",
    "passport",
    "user",
    "staff",
    "client",
    "server",
    "mirror",
    "test",
    "version",
    "api",
    "up",
    "build",
    "dashboard",
    "shop",
    "store",
    "invites",
    "account",
    "reseller",
    "tickets",
    "plans",
    "orders",
    "login",
    "register",
    "logout",
    "subscription",
    "credit",
    "music",
    "payment",
    "assets",
    "theme",
    "fonts",
    "panel",
];

pub fn sanitize_secure_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || RESERVED_PREFIXES.iter().any(|p| p.eq_ignore_ascii_case(trimmed))
    {
        return "admin".to_owned();
    }
    trimmed.to_owned()
}

/// Cached lookup of the active admin `secure_path` (TTL 5 minutes, invalidated immediately on save).
pub async fn active_secure_path() -> String {
    if let Ok(Some(cached)) = cache::get::<String>(SECURE_PATH_CACHE_KEY).await {
        return sanitize_secure_path(&cached);
    }
    let raw = settings::get_or("secure_path", "admin")
        .await
        .unwrap_or_else(|_| "admin".to_owned());
    let sanitized = sanitize_secure_path(&raw);
    let _ = cache::put(SECURE_PATH_CACHE_KEY, &sanitized, 5.minutes()).await;
    sanitized
}

pub struct SecurePathRewrite;

impl Middleware for SecurePathRewrite {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let path = request.uri().path().to_owned();
        if request.method() == axum::http::Method::GET {
            use crate::services::subscription_links;
            let feed = subscription_links::path().await?;
            if feed != subscription_links::DEFAULT_PATH {
                if path == subscription_links::DEFAULT_PATH {
                    return Err(laravel::abort(404));
                }
                if path == feed {
                    let query = request.uri().query().unwrap_or_default();
                    let uri = format!("{}?{query}", subscription_links::DEFAULT_PATH)
                        .parse::<Uri>()
                        .map_err(|_| laravel::abort(400))?;
                    let mut http_req = request.into_http();
                    *http_req.uri_mut() = uri;
                    return Ok(next.run(Request::from_http(http_req)).await);
                }
            }
        }
        let active_path = active_secure_path().await;

        if active_path != "admin" {
            let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();

            // Protect & rewrite Admin REST API: /api/v1/{secure_path}/* -> /api/v1/admin/*
            if let Some(rest_v1) = path.strip_prefix("/api/v1/") {
                // Admin Umi's embedded Server Config script calls these two paths literally;
                // both handlers still enforce `require_admin`.
                let is_server_config_literal =
                    matches!(rest_v1, "admin/server-config/status" | "admin/server-config/apply");
                if !is_server_config_literal && (rest_v1 == "admin" || rest_v1.starts_with("admin/")) {
                    return Err(laravel::abort(404));
                }
                let custom_prefix = format!("{active_path}/");
                if let Some(admin_tail) = rest_v1.strip_prefix(&custom_prefix) {
                    let rewritten = format!("/api/v1/admin/{admin_tail}{query}");
                    if let Ok(new_uri) = rewritten.parse::<Uri>() {
                        let mut http_req = request.into_http();
                        *http_req.uri_mut() = new_uri;
                        request = Request::from_http(http_req);
                    }
                }
            } else {
                // Protect & rewrite Admin Web UI: /{secure_path}[/*] -> /admin[/*]
                if path == "/admin" || path.starts_with("/admin/") {
                    return Err(laravel::abort(404));
                }
                let exact_custom = format!("/{active_path}");
                let prefix_custom = format!("/{active_path}/");
                let rewritten = if path == exact_custom {
                    Some(format!("/admin{query}"))
                } else {
                    path.strip_prefix(&prefix_custom)
                        .map(|tail| format!("/admin/{tail}{query}"))
                };
                if let Some(target) = rewritten
                    && let Ok(new_uri) = target.parse::<Uri>()
                {
                    let mut http_req = request.into_http();
                    *http_req.uri_mut() = new_uri;
                    request = Request::from_http(http_req);
                }
            }
        }
        Ok(next.run(request).await)
    }
}
