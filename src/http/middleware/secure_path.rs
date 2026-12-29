use crate::services::settings;
use axum::http::Uri;
use laravel::http::{Middleware, Next, Request, Response};

const RESERVED_PREFIXES: &[&str] = &[
    "guest", "passport", "user", "staff", "client", "server", "mirror", "test", "version",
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

pub struct SecurePathRewrite;

impl Middleware for SecurePathRewrite {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        let path = request.uri().path().to_owned();
        if let Some(rest_v1) = path.strip_prefix("/api/v1/") {
            let raw_setting = settings::get_or("secure_path", "admin")
                .await
                .unwrap_or_else(|_| "admin".to_owned());
            let active_path = sanitize_secure_path(&raw_setting);
            if active_path != "admin" {
                if rest_v1 == "admin" || rest_v1.starts_with("admin/") {
                    return Err(laravel::abort(404));
                }
                let custom_prefix = format!("{active_path}/");
                if let Some(admin_tail) = rest_v1.strip_prefix(&custom_prefix) {
                    let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
                    let rewritten = format!("/api/v1/admin/{admin_tail}{query}");
                    if let Ok(new_uri) = rewritten.parse::<Uri>() {
                        let mut http_req = request.into_http();
                        *http_req.uri_mut() = new_uri;
                        request = Request::from_http(http_req);
                    }
                }
            }
        }
        Ok(next.run(request).await)
    }
}
