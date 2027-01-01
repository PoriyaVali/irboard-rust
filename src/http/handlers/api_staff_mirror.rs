use crate::http::handlers::admin_users::letter;
use crate::models::{Administrator, Notice, Plan, ResellerLog, Subscription, Ticket, TicketMessage, User, UserProfile};
use crate::services::{accounts::Search, auth_api, filters::Filter, platform, protocols, settings};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{
    model::{create, update},
    prelude::*,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn q_auth(q: &BTreeMap<String, String>) -> Option<&str> {
    q.get("auth_data").map(String::as_str)
}

async fn owned_user_ids(staff_id: u64) -> laravel::Result<BTreeSet<u64>> {
    let profiles = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(staff_id as i64)))
        .get()
        .await?;
    Ok(profiles.into_iter().map(|p| p.user_id).collect())
}

/// Strictly enforce reseller/staff ownership and prevent targeting admins or other staff members.
async fn ensure_staff_owns_user(staff: &auth_api::ApiUser, target_uid: u64) -> laravel::Result<(User, UserProfile)> {
    let user = User::find_or_fail(target_uid).await?;
    let prof = auth_api::ensure_profile(user.id).await?;
    if !staff.is_admin {
        let is_target_admin = Administrator::check(user.id).await?;
        if is_target_admin || prof.is_staff || prof.invite_user_id != Some(staff.user.id as i64) {
            return Err(laravel::abort_with(403, "دسترسی به این کاربر مجاز نیست."));
        }
    }
    Ok((user, prof))
}

// ── Staff & Reseller API (/api/v1/staff/*) ─────────────────────────────────

pub async fn staff_ticket_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    let owned = if staff.is_admin {
        None
    } else {
        Some(owned_user_ids(staff.user.id).await?)
    };
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let t = Ticket::find_or_fail(id).await?;
        if let Some(ref ids) = owned
            && !ids.contains(&t.user_id)
        {
            return Err(laravel::abort_with(403, "دسترسی به این تیکت مجاز نیست."));
        }
        let msgs = TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(id))
            .order_by(TicketMessage::id.asc())
            .get()
            .await?;
        return Ok(Json(json!({ "data": { "ticket": t, "message": msgs } })));
    }
    let all = Ticket::query().order_by(Ticket::id.desc()).get().await?;
    let list: Vec<Ticket> = match owned {
        None => all,
        Some(ids) => all.into_iter().filter(|t| ids.contains(&t.user_id)).collect(),
    };
    Ok(Json(json!({ "data": list })))
}

pub async fn staff_ticket_reply(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let msg = body
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "پیام الزامی است."))?;
    let ticket = Ticket::find_or_fail(id).await?;
    if !staff.is_admin {
        let _ = ensure_staff_owns_user(&staff, ticket.user_id).await?;
    }
    if ticket.closed {
        return Err(laravel::abort_with(422, "تیکت بسته شده است."));
    }
    create!(TicketMessage {
        ticket_id: ticket.id,
        user_id: staff.user.id,
        message: msg,
    })
    .await?;
    let _ = platform::notify_user_ticket_reply(&ticket, msg).await;
    Ok(Json(json!({ "data": true })))
}

pub async fn staff_ticket_close(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut ticket = Ticket::find_or_fail(id).await?;
    if !staff.is_admin {
        let _ = ensure_staff_owns_user(&staff, ticket.user_id).await?;
    }
    update!(ticket { closed: true }).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn staff_plan_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    let plans = Plan::query().filter(Plan::enabled.eq(true)).get().await?;
    Ok(Json(json!({ "data": plans })))
}

pub async fn staff_notice_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    let notices = Notice::query().order_by(Notice::id.desc()).get().await?;
    Ok(Json(json!({ "data": notices })))
}

pub async fn staff_user_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    let id = q
        .get("id")
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| laravel::abort_with(422, "شناسه کاربر الزامی است."))?;
    let (user, prof) = ensure_staff_owns_user(&staff, id).await?;
    let sub = Subscription::first_where(Subscription::user_id.eq(user.id)).await?;
    Ok(Json(json!({
        "data": {
            "id": user.id,
            "name": user.name,
            "email": user.email,
            "banned": prof.banned,
            "subscription": sub,
        }
    })))
}

pub async fn staff_user_ban(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    if body.get("filter").is_some() {
        let filters = Filter::of_body(&body)?;
        if filters.is_empty() {
            return Err(laravel::abort_with(
                422,
                "برای مسدودسازی گروهی باید حداقل یک فیلتر مشخص شود",
            ));
        }
        let count = Search::filtered(&filters)?.customers_of(staff.user.id).block().await?;
        return Ok(Json(json!({ "data": true, "count": count })));
    }
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let (_user, mut prof) = ensure_staff_owns_user(&staff, id).await?;
    if id == staff.user.id {
        return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را مسدود کنید."));
    }
    let next = body.get("banned").and_then(Value::as_bool).unwrap_or(!prof.banned);
    update!(prof { banned: next }).await?;
    if next {
        auth_api::revoke_all_sessions(id).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn staff_user_send_mail(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let (subject, content) = letter(&body)?;
    if body.get("filter").is_some() {
        // A reseller writes to its own customers, whatever the filter says.
        let emails = Search::filtered(&Filter::of_body(&body)?)?
            .customers_of(staff.user.id)
            .emails()
            .await?;
        let count = emails.len();
        auth_api::queue_letters(emails, subject, content)?;
        return Ok(Json(json!({ "data": true, "count": count })));
    }
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل الزامی است."))?;
    if !staff.is_admin {
        let target = User::first_where(User::email.eq(&email))
            .await?
            .ok_or_else(|| laravel::abort_with(403, "ارسال ایمیل فقط به کاربران زیرمجموعه مجاز است."))?;
        let _ = ensure_staff_owns_user(&staff, target.id).await?;
    }
    auth_api::queue_plain_mail(&email, subject, content, "notify").await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn reseller_dashboard(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    Ok(Json(
        json!({ "data": platform::reseller_dashboard(staff.user.id).await? }),
    ))
}

pub async fn reseller_user_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
    let search = q.get("search").map(|s| s.to_ascii_lowercase());
    let profiles = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(staff.user.id as i64)))
        .order_by(UserProfile::id.desc())
        .get()
        .await?;
    let mut out = Vec::new();
    for p in profiles {
        let Some(u) = User::find(p.user_id).await? else {
            continue;
        };
        if let Some(ref s) = search
            && !s.is_empty()
            && !u.email.to_ascii_lowercase().contains(s)
        {
            continue;
        }
        let sub = Subscription::first_where(Subscription::user_id.eq(u.id)).await?;
        let (online_count, _) = protocols::user_alive_ips(u.id).await?;
        out.push(json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "banned": p.banned,
            "device_limit": p.device_limit,
            "online_count": online_count,
            "plan_id": sub.as_ref().map(|s| s.plan_id),
            "expired_at": sub.as_ref().map(|s| s.expires),
            "used_bytes": sub.as_ref().map(|s| s.used_bytes).unwrap_or(0),
            "quota_bytes": sub.as_ref().map(|s| s.quota_bytes).unwrap_or(0),
        }));
    }
    let total = out.len();
    Ok(Json(json!({ "data": out, "total": total })))
}

pub async fn reseller_create_user(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("");
    let email = body.get("email").and_then(Value::as_str).unwrap_or("");
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    let user = platform::reseller_create_user(staff.user.id, name, email, password).await?;
    Ok(Json(json!({
        "data": { "id": user.id, "email": user.email },
        "message": "حساب کاربری با موفقیت ساخته شد",
    })))
}

pub async fn reseller_assign_plan(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    let pid = body.get("plan_id").and_then(Value::as_u64).unwrap_or(0);
    let period = body.get("period").and_then(Value::as_str).unwrap_or("month_price");
    let res = platform::reseller_assign_plan(staff.user.id, uid, pid, period).await?;
    Ok(Json(json!({ "data": res })))
}

pub async fn reseller_update_user(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let uid = body
        .get("user_id")
        .or_else(|| body.get("id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let (mut user, mut prof) = ensure_staff_owns_user(&staff, uid).await?;
    if let Some(banned) = body.get("banned").and_then(Value::as_bool) {
        if uid == staff.user.id && banned {
            return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را مسدود کنید."));
        }
        update!(prof { banned }).await?;
        if banned {
            auth_api::revoke_all_sessions(uid).await?;
        }
    }
    if let Some(pw) = body.get("password").and_then(Value::as_str).filter(|s| s.len() >= 8) {
        let hashed = laravel::hash::make(pw).await?;
        update!(user { password: hashed }).await?;
        auth_api::revoke_all_sessions(uid).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn reseller_logs(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, q_auth(&q)).await?;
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
        .unwrap_or(50)
        .clamp(10, 200);
    let all = ResellerLog::query()
        .filter(ResellerLog::staff_id.eq(staff.user.id))
        .order_by(ResellerLog::id.desc())
        .limit(500)
        .get()
        .await?;
    let total = all.len();
    let start = (current - 1).saturating_mul(page_size).min(total);
    let end = start.saturating_add(page_size).min(total);
    let rows: Vec<Value> = all[start..end]
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "staff_id": l.staff_id,
                "user_id": l.user_id,
                "plan_id": l.plan_id,
                "period": l.period,
                "original_price": l.original_price,
                "paid_price": l.paid_price,
                "amount": l.paid_price,
                "discount_percent": l.discount_percent,
                "action": l.action,
                "type": if l.action.contains("update") { "update" } else { "assign" },
                "note": l.note,
                "date": l.created_at.to_string(),
                "created_at": l.created_at.as_second(),
            })
        })
        .collect();
    Ok(Json(
        json!({ "data": rows, "total": total, "current": current, "page_size": page_size }),
    ))
}

// ── Iran Mirror Relay API (/api/v1/mirror/*) ───────────────────────────────

async fn require_mirror_secret(headers: &HeaderMap) -> laravel::Result<()> {
    let configured = settings::get("mirror_secret")
        .await?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| laravel::abort(403))?;
    let provided = headers
        .get("x-mirror-secret")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .ok_or_else(|| laravel::abort(403))?;
    if !auth_api::constant_time_eq(configured.as_bytes(), provided.as_bytes()) {
        return Err(laravel::abort(403));
    }
    Ok(())
}

pub async fn mirror_export(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    require_mirror_secret(&headers).await?;
    let cursor = q.get("cursor").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let size = q.get("size").and_then(|s| s.parse::<usize>().ok()).unwrap_or(50);
    Ok(Json(platform::mirror_export_page(cursor, size).await?))
}

pub async fn mirror_admin_verify(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    require_mirror_secret(&headers).await?;
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let password = body.get("password").and_then(Value::as_str).unwrap_or("");
    if email.is_empty() || password.is_empty() {
        return Ok(Json(json!({ "data": { "ok": false, "reason": "password" } })));
    }
    let Some(user) = User::first_where(User::email.eq(&email)).await? else {
        return Ok(Json(json!({ "data": { "ok": false, "reason": "account" } })));
    };
    match auth_api::check_password_with_limit(&user, password).await? {
        Ok(()) => {}
        Err("locked") => return Ok(Json(json!({ "data": { "ok": false, "reason": "locked" } }))),
        Err(_) => return Ok(Json(json!({ "data": { "ok": false, "reason": "password" } }))),
    }
    let prof = auth_api::ensure_profile(user.id).await?;
    let is_admin = Administrator::check(user.id).await?;
    if !is_admin || prof.banned {
        return Ok(Json(json!({ "data": { "ok": false, "reason": "account" } })));
    }
    Ok(Json(json!({ "data": { "ok": true } })))
}

pub async fn mirror_music(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    require_mirror_secret(&headers).await?;
    Ok(Json(platform::mirror_music_files().await?))
}

pub async fn mirror_apps(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    require_mirror_secret(&headers).await?;
    if let Some(addr) = headers
        .get("x-mirror-address")
        .and_then(|v| v.to_str().ok())
        .filter(|s| s.starts_with("https://"))
    {
        let _ = settings::set("mirror_last_address", addr).await;
        let _ = settings::set("mirror_last_seen", laravel::now().timestamp().as_second().to_string()).await;
    }
    Ok(Json(platform::mirror_app_files().await?))
}
