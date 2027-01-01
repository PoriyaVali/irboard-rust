use crate::models::{
    AccessKey, Administrator, ApiSession, MailLog, QuickLoginToken, User, UserProfile, VerificationCode,
};
use crate::services::{access, device, logging, old_passwords, settings};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use laravel::{
    cache, db,
    mail::{self, Mailable, Message},
    model::{create, update},
    time::ToSpan,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ApiUser {
    pub user: User,
    pub profile: UserProfile,
    pub is_admin: bool,
    pub is_staff: bool,
    pub session_guid: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JwtClaims {
    id: u64,
    session: String,
    iat: i64,
}

fn jwt_secret() -> Vec<u8> {
    if let Some(key) = &laravel::config().app.key {
        return Sha256::digest(format!("irboard-jwt:{key:?}").as_bytes()).to_vec();
    }
    Sha256::digest(b"irboard-dev-jwt-key").to_vec()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        block_key[..32].copy_from_slice(&hashed);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }
    let mut o_key_pad = [0x5cu8; 64];
    let mut i_key_pad = [0x36u8; 64];
    for i in 0..64 {
        o_key_pad[i] ^= block_key[i];
        i_key_pad[i] ^= block_key[i];
    }
    let mut inner = Sha256::new();
    inner.update(i_key_pad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(o_key_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn encode_jwt(claims: &JwtClaims) -> String {
    let header = BASE64_URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_string(claims).unwrap_or_default());
    let signing_input = format!("{header}.{payload}");
    let sig = hmac_sha256(&jwt_secret(), signing_input.as_bytes());
    format!("{signing_input}.{}", BASE64_URL_SAFE_NO_PAD.encode(sig))
}

fn decode_jwt(token: &str) -> Option<JwtClaims> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let sig_b64 = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let signing_input = format!("{header}.{payload}");
    let expected = hmac_sha256(&jwt_secret(), signing_input.as_bytes());
    let provided = BASE64_URL_SAFE_NO_PAD.decode(sig_b64).ok()?;
    if !constant_time_eq(&expected, &provided) {
        return None;
    }
    let payload_bytes = BASE64_URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice(&payload_bytes).ok()
}

/// Best-effort signature-verified JWT user ID extraction without hitting the database.
pub fn peek_jwt_user_id(auth_header: Option<&str>, query: Option<&str>) -> Option<u64> {
    if let Some(raw) = auth_header.map(str::trim).filter(|s| !s.is_empty()) {
        let token = raw.strip_prefix("Bearer ").unwrap_or(raw).trim();
        if let Some(claims) = decode_jwt(token) {
            return Some(claims.id);
        }
    }
    if let Some(qs) = query {
        for pair in qs.split('&') {
            if let Some(val) = pair.strip_prefix("auth_data=") {
                let decoded = percent_encoding::percent_decode_str(val).decode_utf8_lossy();
                if let Some(claims) = decode_jwt(decoded.trim()) {
                    return Some(claims.id);
                }
            }
        }
    }
    None
}

pub async fn ensure_profile(user_id: u64) -> laravel::Result<UserProfile> {
    if let Some(p) = UserProfile::first_where(UserProfile::user_id.eq(user_id)).await? {
        return Ok(p);
    }
    create!(UserProfile {
        user_id,
        banned: false,
        is_staff: false,
        discount: 0_i32,
        invite_user_id: None::<i64>,
        commission_rate: None::<i32>,
        commission_balance: 0_i64,
        telegram_id: None::<i64>,
        google_id: None::<String>,
        remarks: "",
        device_limit: 0_i32,
        speed_limit: 0_i32,
        auto_renewal: false,
        remind_expire: true,
        remind_traffic: true,
        loyalty_points: 0_i64,
        loyalty_streak: 0_i32,
        loyalty_streak_order: 0_i64,
        device_ids: "[]",
        device_count: 0_i32,
        group_id: None::<i64>,
        bot_step: None::<String>,
        bot_data: "{}",
    })
    .await
}

pub async fn ensure_access_key(user_id: u64) -> laravel::Result<AccessKey> {
    access::issue(user_id, false).await?;
    AccessKey::query()
        .filter(AccessKey::user_id.eq(user_id))
        .first_or_fail()
        .await
}

pub async fn issue_session(user: &User, headers: &HeaderMap) -> laravel::Result<(String, AccessKey, bool)> {
    let guid = Uuid::new_v4().simple().to_string();
    let now = laravel::now().timestamp().as_second();
    let jwt = encode_jwt(&JwtClaims {
        id: user.id,
        session: guid.clone(),
        iat: now,
    });
    let token_hash = access::hash(&jwt);
    let ip = client_ip(headers);
    let ua = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .take(250)
        .collect::<String>();
    let device_name = headers
        .get("x-device")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .chars()
        .take(64)
        .collect::<String>();
    create!(ApiSession {
        user_id: user.id,
        guid: &guid,
        token_hash: &token_hash,
        ip: &ip,
        ua: &ua,
        device: &device_name,
        login_at: now,
        last_used_at: now,
        revoked_at: None::<i64>,
    })
    .await?;
    ensure_profile(user.id).await?;
    let key = ensure_access_key(user.id).await?;
    device::record_from_header(user.id, headers.get("x-device-ids").and_then(|v| v.to_str().ok())).await;
    let is_admin = Administrator::check(user.id).await?;
    Ok((jwt, key, is_admin))
}

/// The header in which `ApiCompatMiddleware` leaves the visitor's address.
pub const CLIENT_IP: &str = "x-real-ip";

pub fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get(CLIENT_IP)
        .and_then(|address| address.to_str().ok())
        .unwrap_or("127.0.0.1")
        .to_owned()
}

pub fn extract_token<'a>(headers: &'a HeaderMap, query_token: Option<&'a str>) -> Option<&'a str> {
    if let Some(tok) = query_token.filter(|s| !s.trim().is_empty()) {
        return Some(tok.trim());
    }
    let raw = headers.get("authorization")?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(raw.strip_prefix("Bearer ").unwrap_or(raw).trim())
}

pub async fn authenticate(headers: &HeaderMap, query_token: Option<&str>) -> laravel::Result<ApiUser> {
    let raw = extract_token(headers, query_token)
        .ok_or_else(|| laravel::abort_with(403, "وارد نشده‌اید یا نشست منقضی شده است"))?;
    let claims = decode_jwt(raw).ok_or_else(|| laravel::abort_with(403, "وارد نشده‌اید یا نشست منقضی شده است"))?;
    let session = ApiSession::query()
        .filter(
            ApiSession::user_id.eq(claims.id) & ApiSession::guid.eq(&claims.session) & ApiSession::revoked_at.is_null(),
        )
        .first()
        .await?
        .ok_or_else(|| laravel::abort_with(403, "وارد نشده‌اید یا نشست منقضی شده است"))?;
    let user = User::find(claims.id)
        .await?
        .ok_or_else(|| laravel::abort_with(403, "کاربر یافت نشد"))?;
    let profile = ensure_profile(user.id).await?;
    if profile.banned {
        return Err(laravel::abort_with(403, "حساب کاربری شما مسدود شده است"));
    }
    let is_admin = Administrator::check(user.id).await?;
    let is_staff = profile.is_staff;
    device::record_from_header(user.id, headers.get("x-device-ids").and_then(|v| v.to_str().ok())).await;
    device::record_network(
        user.id,
        headers.get("x-network").and_then(|v| v.to_str().ok()),
        headers.get("x-device-ids").and_then(|v| v.to_str().ok()),
    )
    .await;
    Ok(ApiUser {
        user,
        profile,
        is_admin,
        is_staff,
        session_guid: Some(session.guid),
    })
}

pub async fn require_admin(headers: &HeaderMap, query_token: Option<&str>) -> laravel::Result<ApiUser> {
    let auth = authenticate(headers, query_token).await?;
    if !auth.is_admin {
        return Err(laravel::abort_with(403, "دسترسی مدیر لازم است"));
    }
    Ok(auth)
}

pub async fn require_staff(headers: &HeaderMap, query_token: Option<&str>) -> laravel::Result<ApiUser> {
    let auth = authenticate(headers, query_token).await?;
    if !auth.is_staff && !auth.is_admin {
        return Err(laravel::abort_with(403, "دسترسی نماینده یا پشتیبانی لازم است"));
    }
    Ok(auth)
}

pub async fn revoke_session(user_id: u64, guid: &str) -> laravel::Result<bool> {
    if let Some(mut session) = ApiSession::query()
        .filter(ApiSession::user_id.eq(user_id) & ApiSession::guid.eq(guid) & ApiSession::revoked_at.is_null())
        .first()
        .await?
    {
        let now = laravel::now().timestamp().as_second();
        update!(session { revoked_at: Some(now) }).await?;
        return Ok(true);
    }
    Ok(false)
}

pub async fn revoke_all_sessions(user_id: u64) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    db::query!("UPDATE api_sessions SET revoked_at = {now} WHERE user_id = {user_id} AND revoked_at IS NULL")
        .statement()
        .await?;
    Ok(())
}

pub fn password_limit_key(email: &str) -> String {
    format!("pw_limit:{}", access::hash(&email.trim().to_ascii_lowercase()))
}

pub async fn check_password_with_limit(user: &User, password: &str) -> laravel::Result<Result<(), &'static str>> {
    let limit_enabled = settings::get_bool("password_limit_enable", true).await?;
    let max_count = settings::get_i64("password_limit_count", 5).await?.max(1);
    let expire_min = settings::get_i64("password_limit_expire", 60).await?.max(1);
    let key = password_limit_key(&user.email);
    let errors = cache::get::<i64>(&key).await.ok().flatten().unwrap_or(0);
    if limit_enabled && errors >= max_count {
        tracing::warn!(target: "irboard::security", email = %user.email, errors, "login locked due to repeated failed passwords");
        return Ok(Err("locked"));
    }
    if password.is_empty() || !old_passwords::check(password, &user.password).await {
        if limit_enabled {
            let _ = cache::put(&key, &(errors + 1), (expire_min as i32).minutes()).await;
        }
        return Ok(Err("wrong"));
    }
    let _ = cache::forget(&key).await;
    old_passwords::renew(user, password).await?;
    Ok(Ok(()))
}

struct VerificationMail {
    subject: String,
    body: String,
}

impl Mailable for VerificationMail {
    fn build(&self) -> laravel::Result<Message> {
        Ok(Message::new().subject(&self.subject).text(&self.body))
    }
}

pub async fn send_plain_mail(email: &str, subject: &str, body: &str, template: &str) -> laravel::Result<()> {
    let smtp_host = settings::get_or("email_host", "").await?;
    let res: Result<(), String> = if !smtp_host.trim().is_empty() {
        let port = settings::get_i64("email_port", 587).await?.clamp(1, 65535) as u16;
        let username = settings::get_or("email_username", "").await?;
        let password = settings::get_or("email_password", "").await?;
        let encryption = settings::get_or("email_encryption", "tls").await?;
        let from_address = settings::get_or("email_from_address", "").await?;
        let from_address = if from_address.trim().is_empty() {
            username.clone()
        } else {
            from_address
        };
        let from_name = settings::get_or("app_name", "Irboard").await?;
        let app_url = settings::get_or("app_url", &laravel::config().app.url).await?;
        let email_theme = settings::get_or("email_template", "default").await?;
        let html = crate::services::mail_templates::render(template, &email_theme, &from_name, &app_url, subject, body);
        let cfg = crate::services::smtp::SmtpConfig {
            host: smtp_host,
            port,
            username,
            password,
            encryption,
            from_address,
            from_name,
        };
        crate::services::smtp::send_mail_html(&cfg, email, subject, body, Some(&html)).await
    } else {
        mail::to(email)
            .send(VerificationMail {
                subject: subject.to_owned(),
                body: body.to_owned(),
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    let err = res.as_ref().err().cloned();
    if let Some(ref e) = err {
        tracing::error!(target: "irboard::mail", email = %email, template, error = %e, "mail delivery failed");
    } else {
        tracing::info!(target: "irboard::mail", email = %email, template, "mail delivered");
    }
    let _ = create!(MailLog {
        email,
        subject,
        template,
        error: err.as_deref(),
    })
    .await;
    res.map_err(|e| laravel::abort_with(502, e))
}

/// Queue an email via `SendMailJob` (Redis DB 3 in production, inline when `QUEUE_CONNECTION=sync`).
pub async fn queue_plain_mail(email: &str, subject: &str, body: &str, template: &str) -> laravel::Result<()> {
    let job = crate::jobs::SendMailJob {
        email: email.to_owned(),
        subject: subject.to_owned(),
        body: body.to_owned(),
        template: template.to_owned(),
    };
    if let Err(err) = job.clone().dispatch().await {
        tracing::warn!(target: "irboard::mail", error = %err, "queue dispatch failed; falling back to inline send");
        return send_plain_mail(&job.email, &job.subject, &job.body, &job.template).await;
    }
    Ok(())
}

/// Queue the same letter for many. Everybody gets theirs even if whoever pressed the button closes
/// the page meanwhile.
pub fn queue_letters(emails: Vec<String>, subject: &str, body: &str) -> laravel::Result<()> {
    let (subject, body) = (subject.to_owned(), body.to_owned());
    laravel::task::background(async move {
        for email in &emails {
            queue_plain_mail(email, &subject, &body, "notify").await?;
        }
        Ok(())
    })?;
    Ok(())
}

pub async fn issue_verification_code(email: &str, scope: &str) -> laravel::Result<String> {
    let normalized = email.trim().to_ascii_lowercase();
    let digest = Sha256::digest(Uuid::new_v4().as_bytes());
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 900_000 + 100_000;
    let code = format!("{num:06}");
    let code_hash = access::hash(&format!("{scope}:{normalized}:{code}"));
    let expires_at = laravel::now().timestamp().as_second() + 300;
    create!(VerificationCode {
        email: &normalized,
        scope,
        code_hash: &code_hash,
        attempts: 0_i32,
        expires_at,
        used_at: None::<i64>,
    })
    .await?;
    let app_name = settings::get_or("app_name", "Irboard").await?;
    let subject = format!("{app_name} — کد تأیید ایمیل");
    let body = format!("کد تأیید شما: {code}\nاین کد تا ۵ دقیقه معتبر است.");
    let _ = send_plain_mail(&normalized, &subject, &body, "verify").await;
    Ok(code)
}

pub async fn verify_code(email: &str, scope: &str, code: &str, max_attempts: i32) -> laravel::Result<bool> {
    let normalized = email.trim().to_ascii_lowercase();
    let trimmed = code.trim();
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(false);
    }
    let now = laravel::now().timestamp().as_second();
    let Some(mut row) = VerificationCode::query()
        .filter(
            VerificationCode::email.eq(&normalized)
                & VerificationCode::scope.eq(scope)
                & VerificationCode::used_at.is_null(),
        )
        .order_by(VerificationCode::id.desc())
        .first()
        .await?
    else {
        return Ok(false);
    };
    if row.expires_at < now || row.attempts >= max_attempts {
        return Ok(false);
    }
    let expected = access::hash(&format!("{scope}:{normalized}:{trimmed}"));
    if !constant_time_eq(row.code_hash.as_bytes(), expected.as_bytes()) {
        let next = row.attempts + 1;
        update!(row { attempts: next }).await?;
        return Ok(false);
    }
    update!(row { used_at: Some(now) }).await?;
    Ok(true)
}

pub async fn create_quick_login(user_id: u64, redirect: &str) -> laravel::Result<String> {
    let raw = access::secret();
    let token_hash = access::hash(&raw);
    let expires_at = laravel::now().timestamp().as_second() + 60;
    let clean_redirect = if redirect.trim().is_empty() {
        "dashboard"
    } else {
        redirect.trim()
    };
    create!(QuickLoginToken {
        user_id,
        token_hash: &token_hash,
        redirect: clean_redirect,
        expires_at,
        used_at: None::<i64>,
    })
    .await?;
    Ok(raw)
}

pub async fn consume_quick_login(raw: &str) -> laravel::Result<Option<(User, String)>> {
    let token_hash = access::hash(raw.trim());
    let now = laravel::now().timestamp().as_second();
    let Some(mut row) = QuickLoginToken::query()
        .filter(QuickLoginToken::token_hash.eq(&token_hash) & QuickLoginToken::used_at.is_null())
        .first()
        .await?
    else {
        return Ok(None);
    };
    if row.expires_at < now {
        return Ok(None);
    }
    update!(row { used_at: Some(now) }).await?;
    let user = User::find(row.user_id).await?;
    Ok(user.map(|u| (u, row.redirect)))
}

pub async fn record_audit(user_id: Option<u64>, method: &str, uri: &str, ip: &str, status: i32, detail: &str) {
    let title = format!("{method} {uri}");
    logging::record_log(logging::LogEntry {
        user_id,
        level: if status >= 500 {
            "ERROR"
        } else if status >= 400 {
            "WARN"
        } else {
            "INFO"
        },
        channel: "audit",
        title: &title,
        host: "",
        method,
        uri,
        ip,
        status,
        detail,
        data: None,
        context: None,
    })
    .await;
}
