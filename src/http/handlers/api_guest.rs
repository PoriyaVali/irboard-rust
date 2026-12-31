use crate::http::middleware::api_compat::parse_php_form_to_json;
use crate::models::{AccessKey, InviteCode, MusicTrack, User};
use crate::services::{auth_api, calendar, commerce, device, exchange, payments, platform, settings};
use axum::{
    body::Bytes,
    extract::{Path as UrlPath, Query as UrlQuery},
    http::{HeaderMap, header},
};
use laravel::{
    hash,
    model::{create, update},
    prelude::*,
    storage,
    view::View,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub async fn guest_config() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "data": settings::guest_config().await? })))
}

pub async fn app_config(headers: HeaderMap) -> laravel::Result<Response> {
    let (doc, etag) = settings::build_app_config().await?;
    let res = if headers.get("if-none-match").is_some_and(|v| v == etag.as_str()) {
        Response::new("").with_status(304)
    } else {
        Response::new(Json(doc))
    };
    Ok(res
        .with_header("ETag", etag)
        .with_header("Cache-Control", "public, max-age=300"))
}

/// The dollar rate as the site and the app show it. An anonymous request never makes the panel ask
/// the market.
pub async fn exchange_rate() -> laravel::Result<Response> {
    let rate = exchange::state().await?;
    let now = laravel::now().timestamp().as_second();
    let Some(read_at) = rate.read_at.or(rate.manual.then_some(now)) else {
        return Ok(Response::new(Json(json!({ "data": null, "message": "خطا در دریافت نرخ دلار" }))).with_status(500));
    };
    let (minutes_ago, minutes_ago_text) = exchange::minutes_ago(read_at);
    Ok(Response::new(Json(json!({
        "data": {
            "rate": rate.toman,
            "formatted": payments::money(rate.toman),
            "updated_at": calendar::iso8601(read_at),
            "minutes_ago": minutes_ago,
            "minutes_ago_text": minutes_ago_text,
        }
    }))))
}

pub async fn api_test() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({
        "success": true,
        "message": "Backend API is working!",
        "laravel": laravel::VERSION,
        "time": laravel::now().timestamp().as_second(),
    })))
}

pub async fn wallet_options() -> laravel::Result<Json<Value>> {
    let amounts = [100_000_i64, 250_000, 500_000, 1_000_000, 2_000_000];
    let mut opts = Vec::new();
    for amount in amounts {
        let bonus = commerce::deposit_bonus(amount).await?;
        opts.push(json!({
            "amount": amount,
            "bonus": bonus,
            "total": amount + bonus,
        }));
    }
    Ok(Json(json!({ "data": opts })))
}

pub async fn email_by_token(axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(400, "توکن الزامی است."))?;
    let key = AccessKey::first_where(AccessKey::token.eq(token))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد."))?;
    let user = User::find_or_fail(key.user_id).await?;
    let prof = auth_api::ensure_profile(user.id).await?;
    if prof.banned {
        return Err(laravel::abort_with(403, "حساب کاربری مسدود شده است."));
    }
    let masked = mask_email(&user.email);
    Ok(Json(json!({
        "data": {
            "email": user.email,
            "masked_email": masked,
        }
    })))
}

fn mask_email(email: &str) -> String {
    let Some((name, domain)) = email.split_once('@') else {
        return email.to_owned();
    };
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= 2 {
        format!("{name}***@{domain}")
    } else {
        format!("{}***{}@{domain}", chars[0], chars[chars.len() - 1])
    }
}

// ── Passport Auth Endpoints ────────────────────────────────────────────────

pub async fn passport_register(
    axum::Extension(ip): axum::Extension<std::net::IpAddr>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let user = register_account(&headers, ip, &body, false).await?;
    let (auth_data, key, is_admin) = auth_api::issue_session(&user, &headers).await?;
    Ok(Json(json!({
        "data": {
            "token": key.token,
            "is_admin": is_admin,
            "auth_data": auth_data,
        }
    })))
}

pub(super) async fn register_account(
    headers: &HeaderMap,
    ip: std::net::IpAddr,
    body: &Value,
    verified: bool,
) -> laravel::Result<User> {
    use laravel::{cache, time::ToSpan};
    if !settings::get_bool("register_limit_by_ip_enable", false).await? {
        return create_account(headers, body, verified).await;
    }
    let key = format!("register:ip:{ip}");
    let limit = settings::get_i64("register_limit_count", 3).await?;
    let ttl = settings::get_i64("register_limit_expire", 60).await?.clamp(1, 525600);
    cache::lock(&format!("{key}:lock"), 60.seconds())?
        .block(5.seconds())
        .get(|| async {
            let count = cache::get::<i64>(&key).await?.unwrap_or(0);
            if count >= limit {
                return Err(laravel::abort_with(
                    429,
                    "تعداد ثبت‌نام از این نشانی بیش از حد مجاز است.",
                ));
            }
            let user = create_account(headers, body, verified).await?;
            cache::put(&key, &(count + 1), ttl.minutes()).await?;
            Ok(user)
        })
        .await
}

async fn create_account(headers: &HeaderMap, body: &Value, verified: bool) -> laravel::Result<User> {
    if settings::get_bool("stop_register", false).await? {
        return Err(laravel::abort_with(422, "ثبت‌نام در حال حاضر غیرفعال است."));
    }
    if device::is_device_banned(headers.get("x-device-ids").and_then(|v| v.to_str().ok())).await {
        return Err(laravel::abort_with(403, "این دستگاه مسدود شده است."));
    }
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| {
            s.len() <= 254
                && !s.chars().any(char::is_whitespace)
                && s.split_once('@')
                    .is_some_and(|(name, domain)| !name.is_empty() && !domain.is_empty() && !domain.contains('@'))
        })
        .ok_or_else(|| laravel::abort_with(422, "ایمیل معتبر وارد کنید."))?;
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| s.len() >= 8)
        .ok_or_else(|| laravel::abort_with(422, "رمز عبور باید حداقل ۸ نویسه باشد."))?;
    if User::first_where(User::email.eq(&email)).await?.is_some() {
        return Err(laravel::abort_with(422, "این ایمیل قبلاً ثبت شده است."));
    }
    if settings::get_bool("email_whitelist_enable", false).await? {
        let suffixes = settings::get_or("email_whitelist_suffix", settings::DEFAULT_EMAIL_SUFFIXES).await?;
        let domain = email.split('@').nth(1).unwrap_or("");
        let ok = suffixes
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .any(|s| s == domain);
        if !ok {
            return Err(laravel::abort_with(422, "دامنهٔ ایمیل مجاز نیست."));
        }
    }
    if settings::get_bool("email_gmail_limit_enable", false).await?
        && email.split('@').next().unwrap_or_default().contains(['.', '+'])
    {
        return Err(laravel::abort_with(422, "نام مستعار ایمیل مجاز نیست."));
    }
    if settings::get_bool("recaptcha_enable", false).await? {
        let token = body["recaptcha_data"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| laravel::abort_with(422, "کد امنیتی الزامی است."))?;
        let key = settings::get_or("recaptcha_key", "").await?;
        if key.is_empty() {
            return Err(laravel::abort(503));
        }
        let response = laravel::http::client::post("https://www.google.com/recaptcha/api/siteverify")
            .form([("secret", key.as_str()), ("response", token)])
            .accept_json()
            .await
            .map_err(|_| laravel::abort(503))?;
        let result: Value = response.json().map_err(|_| laravel::abort(503))?;
        if result["success"] != true {
            return Err(laravel::abort_with(422, "کد امنیتی معتبر نیست."));
        }
    }
    if !verified && settings::get_bool("email_verify", false).await? {
        let code = body.get("email_code").and_then(Value::as_str).unwrap_or("");
        if !auth_api::verify_code(&email, "register", code, 5).await? {
            return Err(laravel::abort_with(422, "کد تأیید ایمیل نادرست یا منقضی است."));
        }
    }
    let pw_hash = hash::make(password).await?;
    laravel::db::transaction(async |_| {
        let invite_code_str = body
            .get("invite_code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut inviter_id = None;
        if let Some(code) = invite_code_str {
            if let Some(mut inv) = InviteCode::query()
                .filter(InviteCode::code.eq(code) & InviteCode::status.eq(0_i32))
                .first()
                .await?
            {
                inviter_id = Some(inv.user_id as i64);
                if !settings::get_bool("invite_never_expire", false).await? {
                    update!(inv { status: 1_i32 }).await?;
                }
            } else if settings::get_bool("invite_force", false).await? {
                return Err(laravel::abort_with(422, "کد دعوت معتبر نیست."));
            }
        } else if settings::get_bool("invite_force", false).await? {
            return Err(laravel::abort_with(422, "ثبت‌نام فقط با کد دعوت امکان‌پذیر است."));
        }

        let name = body
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| email.split('@').next().unwrap_or("کاربر"));
        let user = create!(User {
            name,
            email: &email,
            password: pw_hash,
        })
        .await?;
        if verified || settings::get_bool("email_verify", false).await? {
            let mut u = User::find_or_fail(user.id).await?;
            update!(u {
                email_verified_at: Some(laravel::now().timestamp()),
            })
            .await?;
        }
        let mut prof = auth_api::ensure_profile(user.id).await?;
        if inviter_id.is_some() {
            update!(prof {
                invite_user_id: inviter_id,
            })
            .await?;
        }
        // Optional try-out trial plan
        let try_plan_id = settings::get_i64("try_out_plan_id", 0).await?;
        if try_plan_id > 0
            && let Some(plan) = crate::models::Plan::find(try_plan_id as u64).await?
        {
            let hours = settings::get_i64("try_out_hour", 1).await?.max(1);
            let now = laravel::now().timestamp().as_second();
            create!(crate::models::Subscription {
                user_id: user.id,
                plan_id: plan.id,
                expires: now + hours * 3600,
                quota_bytes: plan.quota_gib * crate::services::protocols::BYTES_PER_GB,
                used_bytes: 0_i64,
                uploaded: 0_i64,
            })
            .await?;
        }
        Ok(user)
    })
    .await
}

pub async fn passport_login(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل الزامی است."))?;
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    let user = User::first_where(User::email.eq(&email))
        .await?
        .ok_or_else(|| laravel::abort_with(422, "ایمیل یا رمز عبور اشتباه است."))?;
    match auth_api::check_password_with_limit(&user, password).await? {
        Ok(()) => {}
        Err("locked") => return Err(laravel::abort_with(429, "تعداد تلاش ناموفق زیاد است؛ کمی بعد تلاش کنید.")),
        Err(_) => return Err(laravel::abort_with(422, "ایمیل یا رمز عبور اشتباه است.")),
    }
    let prof = auth_api::ensure_profile(user.id).await?;
    if prof.banned {
        return Err(laravel::abort_with(403, "حساب کاربری شما مسدود شده است."));
    }
    let is_admin = crate::models::Administrator::check(user.id).await?;
    if !is_admin
        && !prof.is_staff
        && device::is_device_banned(headers.get("x-device-ids").and_then(|v| v.to_str().ok())).await
    {
        return Err(laravel::abort_with(
            403,
            "این دستگاه مسدود شده است؛ با پشتیبانی تماس بگیرید.",
        ));
    }
    let (auth_data, key, _) = auth_api::issue_session(&user, &headers).await?;
    Ok(Json(json!({
        "data": {
            "token": key.token,
            "is_admin": is_admin,
            "auth_data": auth_data,
        }
    })))
}

pub async fn passport_send_email_verify(axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.contains('@') && s.len() <= 254)
        .ok_or_else(|| laravel::abort_with(422, "ایمیل معتبر وارد کنید."))?;
    let is_forget = body
        .get("isforget")
        .and_then(crate::services::protocols::val_to_bool)
        .unwrap_or(false);
    let scope = match body.get("scope").and_then(Value::as_str) {
        Some("forget") => "forget",
        _ if is_forget => "forget",
        _ => {
            if User::first_where(User::email.eq(&email)).await?.is_some() {
                "forget"
            } else {
                "register"
            }
        }
    };
    let _ = auth_api::issue_verification_code(&email, scope).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn passport_forget(axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل الزامی است."))?;
    let code = body.get("email_code").and_then(Value::as_str).unwrap_or("");
    let password = body
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| s.len() >= 8)
        .ok_or_else(|| laravel::abort_with(422, "رمز عبور جدید باید حداقل ۸ نویسه باشد."))?;
    if !auth_api::verify_code(&email, "forget", code, 3).await? {
        return Err(laravel::abort_with(422, "کد تأیید نادرست یا منقضی است."));
    }
    let mut user = User::first_where(User::email.eq(&email))
        .await?
        .ok_or_else(|| laravel::abort_with(422, "این ایمیل ثبت نشده است."))?;
    let pw = hash::make(password).await?;
    update!(user { password: pw }).await?;
    auth_api::revoke_all_sessions(user.id).await?;
    let _ = laravel::cache::forget(&auth_api::password_limit_key(&email)).await;
    Ok(Json(json!({ "data": true })))
}

pub async fn passport_token2login(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Response> {
    if let Some(verify) = q.get("verify") {
        let (user, _redirect) = auth_api::consume_quick_login(verify)
            .await?
            .ok_or_else(|| laravel::abort_with(422, "توکن ورود سریع نامعتبر یا منقضی است."))?;
        let prof = auth_api::ensure_profile(user.id).await?;
        if prof.banned {
            return Err(laravel::abort_with(403, "حساب مسدود است."));
        }
        let (auth_data, key, is_admin) = auth_api::issue_session(&user, &headers).await?;
        return Ok(Response::new(Json(json!({
            "data": {
                "token": key.token,
                "is_admin": is_admin,
                "auth_data": auth_data,
            }
        }))));
    }
    if let Some(tok) = q.get("token") {
        let redir = q.get("redirect").map(String::as_str).unwrap_or("dashboard");
        let base = settings::get_or("app_url", &laravel::config().app.url).await?;
        let target = format!("{}/#/login?verify={tok}&redirect={redir}", base.trim_end_matches('/'));
        return Ok(Response::new("").with_status(302).with_header("Location", target));
    }
    Err(laravel::abort_with(422, "توکن ارسال نشده است."))
}

pub async fn passport_quick_login_url(
    headers: HeaderMap,
    body: Option<axum::Json<Value>>,
) -> laravel::Result<Json<Value>> {
    let auth_data = body.as_ref().and_then(|b| b.get("auth_data").and_then(Value::as_str));
    let auth = auth_api::authenticate(&headers, auth_data).await?;
    let redirect = body
        .as_ref()
        .and_then(|b| b.get("redirect").and_then(Value::as_str))
        .unwrap_or("dashboard");
    let code = auth_api::create_quick_login(auth.user.id, redirect).await?;
    let base = settings::get_or("app_url", &laravel::config().app.url).await?;
    Ok(Json(json!({
        "data": format!("{}/#/login?verify={code}&redirect={redirect}", base.trim_end_matches('/'))
    })))
}

pub async fn passport_pv(axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    if let Some(code) = body.get("invite_code").and_then(Value::as_str)
        && let Some(mut inv) = InviteCode::first_where(InviteCode::code.eq(code.trim())).await?
    {
        let pv = inv.pv + 1;
        update!(inv { pv }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn google_auth_url(UrlQuery(q): UrlQuery<BTreeMap<String, String>>) -> laravel::Result<Json<Value>> {
    let client_id = settings::get_or("google_client_id", "").await?;
    if client_id.is_empty() {
        return Err(laravel::abort_with(503, "ورود با گوگل پیکربندی نشده است."));
    }
    let redirect_uri = settings::get_or(
        "google_redirect_uri",
        &format!(
            "{}/api/v1/passport/auth/google/callback",
            laravel::config().app.url.trim_end_matches('/')
        ),
    )
    .await?;
    let state = q.get("platform").map(String::as_str).unwrap_or("web");
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&state={}",
        percent_encoding::utf8_percent_encode(&client_id, percent_encoding::NON_ALPHANUMERIC),
        percent_encoding::utf8_percent_encode(&redirect_uri, percent_encoding::NON_ALPHANUMERIC),
        percent_encoding::utf8_percent_encode(state, percent_encoding::NON_ALPHANUMERIC),
    );
    Ok(Json(json!({ "data": { "url": url } })))
}

pub async fn google_auth_callback(
    axum::Extension(ip): axum::Extension<std::net::IpAddr>,
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
    body: Option<axum::Json<Value>>,
) -> laravel::Result<Json<Value>> {
    let code = q
        .get("code")
        .map(String::as_str)
        .or_else(|| body.as_ref().and_then(|b| b.get("code").and_then(Value::as_str)))
        .ok_or_else(|| laravel::abort_with(422, "کد گوگل ارسال نشده است."))?;
    let client_id = settings::get_or("google_client_id", "").await?;
    let client_secret = settings::get_or("google_client_secret", "").await?;
    let redirect_uri = settings::get_or(
        "google_redirect_uri",
        &format!(
            "{}/api/v1/passport/auth/google/callback",
            laravel::config().app.url.trim_end_matches('/')
        ),
    )
    .await?;
    if client_id.is_empty() || client_secret.is_empty() {
        return Err(laravel::abort_with(503, "تنظیمات گوگل ناقص است."));
    }
    let token_resp = laravel::http::client::post("https://oauth2.googleapis.com/token")
        .form([
            ("code", code),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .accept_json()
        .await
        .map_err(|_| laravel::abort_with(502, "خطا در ارتباط با گوگل"))?;
    let token_json: Value = token_resp.json().unwrap_or_else(|_| json!({}));
    let access_token = token_json
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "توکن گوگل دریافت نشد."))?;
    let info_resp = laravel::http::client::get("https://www.googleapis.com/oauth2/v2/userinfo")
        .token(access_token)
        .accept_json()
        .await
        .map_err(|_| laravel::abort_with(502, "دریافت پروفایل گوگل ممکن نشد."))?;
    let info: Value = info_resp.json().unwrap_or_else(|_| json!({}));
    if !info.get("verified_email").and_then(Value::as_bool).unwrap_or(false) {
        return Err(laravel::abort_with(422, "ایمیل حساب گوگل تأیید نشده است."));
    }
    let email = info
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل گوگل یافت نشد."))?;
    let gid = info.get("id").and_then(Value::as_str).map(ToOwned::to_owned);
    let user = if let Some(existing) = User::first_where(User::email.eq(&email)).await? {
        existing
    } else {
        let name = info.get("name").and_then(Value::as_str).unwrap_or("کاربر گوگل");
        let mut registration = json!({"email":email,"name":name,"password":crate::services::access::secret()});
        for field in ["invite_code", "recaptcha_data"] {
            if let Some(value) = body
                .as_ref()
                .and_then(|b| b[field].as_str())
                .or_else(|| q.get(field).map(String::as_str))
            {
                registration[field] = json!(value);
            }
        }
        register_account(&headers, ip, &registration, true).await?
    };
    let mut prof = auth_api::ensure_profile(user.id).await?;
    if prof.banned {
        return Err(laravel::abort_with(403, "حساب کاربری مسدود شده است."));
    }
    if gid.is_some() && prof.google_id.is_none() {
        update!(prof { google_id: gid }).await?;
    }
    let (auth_data, key, is_admin) = auth_api::issue_session(&user, &headers).await?;
    Ok(Json(json!({
        "data": {
            "token": key.token,
            "is_admin": is_admin,
            "auth_data": auth_data,
        }
    })))
}

// ── Telegram Webhook & SSO + Payment Notify + Music Stream Redirect ────────

#[derive(Deserialize)]
pub struct TelegramWebhookQuery {
    access_token: Option<String>,
}

pub async fn telegram_webhook(
    UrlQuery(q): UrlQuery<TelegramWebhookQuery>,
    headers: HeaderMap,
    axum::Json(payload): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let header_secret = headers
        .get("x-telegram-bot-api-secret-token")
        .and_then(|v| v.to_str().ok());
    let provided = q.access_token.as_deref().or(header_secret);
    if !platform::verify_telegram_webhook_token(provided).await? {
        return Err(laravel::abort(403));
    }
    let result = platform::handle_telegram_webhook(&payload).await;
    if let Err(ref err) = result {
        tracing::error!(target: "irboard::telegram", error = %err, "telegram webhook failed");
    }
    Ok(Json(result?))
}

#[derive(Deserialize)]
pub struct TelegramAuthQuery {
    uid: u64,
    exp: i64,
    sig: String,
    redirect: Option<String>,
}

pub async fn telegram_sso_auth(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<TelegramAuthQuery>,
) -> laravel::Result<laravel::http::Response> {
    if !platform::verify_telegram_sso_signature(q.uid, q.exp, &q.sig) {
        return Err(laravel::abort_with(403, "امضای ورود تلگرام نامعتبر یا منقضی است."));
    }
    let user = User::find_or_fail(q.uid).await?;
    let prof = auth_api::ensure_profile(user.id).await?;
    if prof.banned {
        return Err(laravel::abort_with(403, "حساب کاربری مسدود شده است."));
    }
    let (auth_data, key, is_admin) = auth_api::issue_session(&user, &headers).await?;
    if let Some(raw_redirect) = q.redirect.as_deref() {
        let trimmed = raw_redirect.trim().trim_start_matches('/');
        let safe_redirect = if !trimmed.is_empty()
            && trimmed.len() <= 64
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'_' || b == b'-')
        {
            trimmed
        } else {
            "dashboard"
        };
        let base = settings::get_or("app_url", &laravel::config().app.url).await?;
        let encoded_auth =
            percent_encoding::utf8_percent_encode(&auth_data, percent_encoding::NON_ALPHANUMERIC).to_string();
        let location = format!(
            "{}/?auth_data={encoded_auth}#/{safe_redirect}",
            base.trim_end_matches('/')
        );
        return Ok(laravel::http::IntoResponse::into_response((
            axum::http::StatusCode::FOUND,
            [(axum::http::header::LOCATION, location)],
        )));
    }
    Ok(laravel::http::IntoResponse::into_response(Json(json!({
        "data": {
            "token": key.token,
            "is_admin": is_admin,
            "auth_data": auth_data,
        }
    }))))
}

/// Where the bank sends a customer back to: `{method}/{trade_no}`, or with the method's uuid in
/// front of the trade number or in its place. Zibal comes with a GET; a relay may turn it into a
/// POST with the same fields.
pub async fn payment_return(
    UrlPath(place): UrlPath<Vec<(String, String)>>,
    UrlQuery(query): UrlQuery<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> laravel::Result<View> {
    let form = headers
        .get(header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| kind.starts_with("application/x-www-form-urlencoded"));
    let sent = if form {
        parse_php_form_to_json(&body)
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let mut input: Map<String, Value> = query.into_iter().map(|(name, value)| (name, json!(value))).collect();
    if let Value::Object(sent) = sent {
        input.extend(sent);
    }
    let place: Vec<&str> = place.iter().map(|(_, segment)| segment.as_str()).collect();
    let (method, place) = place.split_first().ok_or_else(|| laravel::abort(404))?;
    payments::pages::bank_return(method, place, &Value::Object(input)).await
}

pub async fn music_stream_redirect(UrlPath(file): UrlPath<String>) -> laravel::Result<Response> {
    let Some((hash, fmt)) = file.rsplit_once('.') else {
        return Err(laravel::abort(404));
    };
    if hash.len() != 64 || !matches!(fmt, "mp3" | "m4a") {
        return Err(laravel::abort(404));
    }
    let track = MusicTrack::first_where(MusicTrack::hash.eq(hash))
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    if let Some(stream) = track.stream_url.filter(|s| !s.trim().is_empty()) {
        return Ok(Response::new("")
            .with_status(302)
            .with_header("Location", stream)
            .with_header("Cache-Control", "public, max-age=300"));
    }
    let path = format!("music/t/{hash}.{fmt}");
    let bytes = storage::get(&path)
        .await
        .map_err(|_| laravel::abort(404))?
        .as_ref()
        .to_vec();
    let ct = if fmt == "m4a" { "audio/mp4" } else { "audio/mpeg" };
    Ok(Response::new(bytes).with_header("Content-Type", ct))
}

/// Serve `/monitor/api/stats` expected by Admin Umi's dashboard `checkQueue()`.
pub async fn monitor_stats() -> laravel::Result<Json<Value>> {
    let cfg = laravel::config();
    let redis_ok = if cfg.cache.default.eq_ignore_ascii_case("redis") {
        laravel::cache::put("irboard:monitor_ping", &1_i64, std::time::Duration::from_secs(10))
            .await
            .is_ok()
    } else {
        false
    };
    Ok(Json(json!({
        "status": "running",
        "queue_driver": cfg.queue.default,
        "redis_ok": redis_ok,
    })))
}

/// Serve static music covers/section images/audio under `/music/{*path}` safely.
pub async fn music_static_file(UrlPath(rel): UrlPath<String>) -> laravel::Result<Response> {
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.contains('\0') {
        return Err(laravel::abort(404));
    }
    let storage_key = format!("music/{rel}");
    let bytes = if let Ok(data) = storage::get(&storage_key).await {
        data.as_ref().to_vec()
    } else {
        let public_file = std::path::Path::new("public/music").join(rel);
        tokio::fs::read(&public_file).await.map_err(|_| laravel::abort(404))?
    };
    let lower = rel.to_ascii_lowercase();
    let ct = if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".m4a") {
        "audio/mp4"
    } else {
        "application/octet-stream"
    };
    Ok(Response::new(bytes)
        .with_header("Content-Type", ct)
        .with_header("Cache-Control", "public, max-age=3600"))
}
