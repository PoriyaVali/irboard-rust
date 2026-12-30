use crate::http::handlers::web_pages;
use crate::http::middleware::secure_path;
use crate::models::{Administrator, User};
use crate::services::settings;
use axum::extract::Query as UrlQuery;
use axum::http::HeaderMap;
use laravel::auth::Auth;
use laravel::http::{IntoResponse, Redirect, Response};
use laravel::inertia::{self, props};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

fn public_path(rel: &str) -> PathBuf {
    let rel = rel.trim_start_matches('/');
    let primary = Path::new("public").join(rel);
    if primary.exists() {
        primary
    } else {
        laravel::config().app.base_path.join("public").join(rel)
    }
}

fn bundle_version(rel: &str) -> String {
    let path = public_path(rel);
    if let Ok(meta) = std::fs::metadata(&path)
        && let Ok(mtime) = meta.modified()
        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
    {
        return format!("2.0.{}", dur.as_secs());
    }
    "2.0.0".to_owned()
}

fn safe_json_for_script(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "{}".to_owned())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn sanitize_theme_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 40
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && public_path(&format!("theme/{trimmed}/assets/umi.js")).is_file()
    {
        trimmed.to_owned()
    } else {
        "default".to_owned()
    }
}

fn theme_meta_color(color: &str) -> &'static str {
    match color {
        "darkblue" => "#3b5998",
        "black" => "#343a40",
        "green" => "#319795",
        _ => "#0665d0",
    }
}

fn extract_host(raw: &str) -> Option<String> {
    let s = raw.trim();
    let without_scheme = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let authority = without_scheme.split('/').next()?;
    let host = if authority.starts_with('[') {
        authority.split(']').next().map(|h| format!("{h}]"))?
    } else {
        authority.split(':').next()?.to_owned()
    };
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Serve Irboard's Umi User panel at `/` (or the React Inertia `Welcome` page when
/// `X-Inertia` is present or `frontend_theme = "irboard"`).
#[laravel::auth::page(login)]
pub async fn user_entry(headers: HeaderMap) -> laravel::Result<Response> {
    let theme_setting = settings::get_or("frontend_theme", "default").await?;
    if headers.get("x-inertia").is_some() || theme_setting.eq_ignore_ascii_case("irboard") {
        let page = inertia::render("Welcome", props! { registering => false });
        return Ok(page.into_response());
    }

    if settings::get_bool("safe_mode_enable", false).await? {
        let app_url = settings::get_or("app_url", "").await?;
        let req_host = headers
            .get("x-forwarded-host")
            .or_else(|| headers.get("host"))
            .and_then(|v| v.to_str().ok())
            .and_then(extract_host);
        if let (Some(expected), Some(actual)) = (extract_host(&app_url), req_host)
            && expected != actual
        {
            return Err(laravel::abort(403));
        }
    }

    let theme = sanitize_theme_name(&theme_setting);
    let title = settings::get_or("app_name", &laravel::config().app.name).await?;
    let description = settings::get_or("app_description", "Irboard").await?;
    let logo = settings::get_or("logo", "").await?;
    let raw_cfg = settings::get_or(&format!("theme_config:{theme}"), "{}").await?;
    let cfg: Value = serde_json::from_str(&raw_cfg).unwrap_or_else(|_| json!({}));

    let theme_sidebar = cfg
        .get("theme_sidebar")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(settings::get_or("frontend_theme_sidebar", "light").await?);
    let theme_header = cfg
        .get("theme_header")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(settings::get_or("frontend_theme_header", "dark").await?);
    let theme_color = cfg
        .get("theme_color")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(settings::get_or("frontend_theme_color", "default").await?);
    let background_url = cfg
        .get("background_url")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or(settings::get_or("frontend_background_url", "").await?);
    let custom_html = cfg.get("custom_html").and_then(Value::as_str).unwrap_or("").to_owned();

    let version = bundle_version(&format!("theme/{theme}/assets/umi.js"));
    let meta_color = theme_meta_color(&theme_color);
    let assets_path = format!("/theme/{theme}/assets");
    let custom_css_link = if public_path(&format!("theme/{theme}/assets/custom.css")).is_file() {
        format!(r#"<link rel="stylesheet" href="{assets_path}/custom.css?v={version}">"#)
    } else {
        String::new()
    };
    let custom_js_tag = if public_path(&format!("theme/{theme}/assets/custom.js")).is_file() {
        format!(r#"<script src="{assets_path}/custom.js?v={version}"></script>"#)
    } else {
        String::new()
    };

    let settings_json = safe_json_for_script(&json!({
        "title": title,
        "assets_path": assets_path,
        "theme": {
            "sidebar": theme_sidebar,
            "header": theme_header,
            "color": theme_color,
        },
        "version": version,
        "background_url": background_url,
        "description": description,
        "i18n": ["fa-IR", "en-US", "zh-CN", "zh-TW", "ja-JP", "vi-VN", "ko-KR"],
        "logo": logo,
    }));

    let safe_title = html_escape(&title);
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="fa">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,minimum-scale=1,user-scalable=no">
    <meta name="theme-color" content="{meta_color}">
    <title>{safe_title}</title>
    <link rel="stylesheet" href="{assets_path}/components.chunk.css?v={version}">
    <link rel="stylesheet" href="{assets_path}/umi.css?v={version}">
    {custom_css_link}
    <script>window.routerBase = "/";</script>
    <script>if (!localStorage.getItem('umi_locale')) {{ localStorage.setItem('umi_locale', 'fa-IR'); }}</script>
    <script>window.settings = {settings_json};</script>
    <script src="{assets_path}/i18n/zh-CN.js?v={version}"></script>
    <script src="{assets_path}/i18n/zh-TW.js?v={version}"></script>
    <script src="{assets_path}/i18n/en-US.js?v={version}"></script>
    <script src="{assets_path}/i18n/ja-JP.js?v={version}"></script>
    <script src="{assets_path}/i18n/vi-VN.js?v={version}"></script>
    <script src="{assets_path}/i18n/ko-KR.js?v={version}"></script>
    <script src="{assets_path}/i18n/fa-IR.js?v={version}"></script>
</head>
<body>
<div id="root"></div>
{custom_html}
<script src="{assets_path}/vendors.async.js?v={version}"></script>
<script src="{assets_path}/components.async.js?v={version}"></script>
<script src="{assets_path}/umi.js?v={version}"></script>
{custom_js_tag}
</body>
</html>
"#
    );

    Ok(Response::new(html).with_header("content-type", "text/html; charset=utf-8"))
}

/// Serve Irboard's Umi Admin panel at `/{secure_path}` (default `/admin`), preserving
/// web RBAC (non-admin logged-in web users receive 403) and delegating to the React
/// Inertia Admin when `X-Inertia` is present or `frontend_theme = "irboard"`.
pub async fn admin_entry(
    headers: HeaderMap,
    auth: Auth<User>,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Response> {
    let web_user = auth.user().await?;
    if let Some(ref u) = web_user
        && !Administrator::check(u.id).await?
    {
        return Err(laravel::abort(403));
    }

    let theme_setting = settings::get_or("frontend_theme", "default").await?;
    if headers.get("x-inertia").is_some() || theme_setting.eq_ignore_ascii_case("irboard") {
        let Some(u) = web_user else {
            return Ok(Redirect::to("/panel").into_response());
        };
        let page = web_pages::render_admin_page(u.id, q).await?;
        return Ok(page.into_response());
    }

    let title = settings::get_or("app_name", &laravel::config().app.name).await?;
    let theme_sidebar = settings::get_or("frontend_theme_sidebar", "light").await?;
    let theme_header = settings::get_or("frontend_theme_header", "dark").await?;
    let theme_color = settings::get_or("frontend_theme_color", "default").await?;
    let background_url = settings::get_or("frontend_background_url", "").await?;
    let logo = settings::get_or("logo", "").await?;
    let active_secure_path = secure_path::active_secure_path().await;
    let version = bundle_version("assets/admin/umi.js");

    let custom_css_link = if public_path("assets/admin/custom.css").is_file() {
        format!(r#"<link rel="stylesheet" href="/assets/admin/custom.css?v={version}">"#)
    } else {
        String::new()
    };

    let settings_json = safe_json_for_script(&json!({
        "title": title,
        "theme": {
            "sidebar": theme_sidebar,
            "header": theme_header,
            "color": theme_color,
        },
        "version": version,
        "background_url": background_url,
        "logo": logo,
        "secure_path": active_secure_path,
    }));

    let safe_title = html_escape(&title);
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="fa">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,minimum-scale=1,user-scalable=no">
    <title>{safe_title}</title>
    <link rel="stylesheet" href="/assets/admin/components.chunk.css?v={version}">
    <link rel="stylesheet" href="/assets/admin/umi.css?v={version}">
    {custom_css_link}
    <link rel="stylesheet" href="/assets/admin/tailored-pricing.css?v={version}">
    <script>window.routerBase = "/";</script>
    <script>window.settings = {settings_json};</script>
</head>
<body>
<div id="root"></div>
<script src="/assets/admin/vendors.async.js?v={version}"></script>
<script src="/assets/admin/components.async.js?v={version}"></script>
<script>
    if (!localStorage.getItem('umi_locale')) {{ localStorage.setItem('umi_locale', 'fa-IR'); }}
    window.adminLang = localStorage.getItem('admin_lang') || 'fa';
</script>
<script src="/assets/admin/umi.js?v={version}"></script>
</body>
</html>
"#
    );

    Ok(Response::new(html).with_header("content-type", "text/html; charset=utf-8"))
}

/// Serve `/assets/admin/umi-fa.js` from the single deduplicated `public/assets/admin/umi.js` bundle.
pub async fn admin_umi_fa_alias() -> laravel::Result<Response> {
    let bytes = tokio::fs::read(public_path("assets/admin/umi.js"))
        .await
        .map_err(|_| laravel::abort(404))?;
    Ok(Response::new(bytes)
        .with_header("content-type", "application/javascript; charset=utf-8")
        .with_header("cache-control", "public, max-age=3600"))
}
