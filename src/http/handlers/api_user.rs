use crate::models::{
    ApiSession, CardPayment, CommissionLog, Coupon, InviteCode, KnowledgeArticle, LoyaltyLog, MusicLike, MusicTrack,
    Notice, Order, OrderExtra, Payment, Plan, PlanExtra, ProductDelivery, ReservedPlan, StatUserDevice, Subscription,
    Ticket, TicketMessage, TrafficLog, User,
};
use crate::services::{access, auth_api, billing, commerce, content, platform, protocols, settings};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{
    db, hash,
    model::{create, update},
    prelude::*,
    storage,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn q_auth(q: &BTreeMap<String, String>) -> Option<&str> {
    q.get("auth_data").map(String::as_str)
}

fn j_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|i| i != 0).or_else(|| n.as_f64().map(|f| f != 0.0)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub async fn info(headers: HeaderMap, UrlQuery(q): UrlQuery<BTreeMap<String, String>>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let bal = billing::balance(auth.user.id).await?;
    let sub = Subscription::first_where(Subscription::user_id.eq(auth.user.id)).await?;
    let reserved_count = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(auth.user.id) & ReservedPlan::status.eq(0_i32))
        .get()
        .await?
        .len();
    let pending_card = CardPayment::query()
        .filter(CardPayment::user_id.eq(auth.user.id) & CardPayment::status.eq("claimed"))
        .first()
        .await?;
    Ok(Json(json!({
        "data": {
            "id": auth.user.id,
            "name": auth.user.name,
            "email": auth.user.email,
            "balance": bal,
            "commission_balance": auth.profile.commission_balance,
            "plan_id": sub.as_ref().map(|s| s.plan_id),
            "transfer_enable": sub.as_ref().map(|s| s.quota_bytes).unwrap_or(0),
            "expired_at": sub.as_ref().map(|s| s.expires).filter(|&ts|ts!=0),
            "banned": auth.profile.banned,
            "is_admin": auth.is_admin,
            "is_staff": auth.is_staff,
            "discount": auth.profile.discount,
            "telegram_id": auth.profile.telegram_id,
            "auto_renewal": auth.profile.auto_renewal,
            "remind_expire": auth.profile.remind_expire,
            "remind_traffic": auth.profile.remind_traffic,
            "loyalty_points": auth.profile.loyalty_points,
            "reserved_count": reserved_count,
            "pending_card_payment": pending_card.map(|c| c.trade_no),
            "created_at": auth.user.created_at.as_second(),
        }
    })))
}

pub async fn check_login(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({
        "data": {
            "is_login": true,
            "is_admin": auth.is_admin,
            "is_staff": auth.is_staff,
        }
    })))
}

pub async fn change_password(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let old_pw = body.get("old_password").and_then(Value::as_str).unwrap_or("");
    let new_pw = body
        .get("new_password")
        .and_then(Value::as_str)
        .filter(|s| s.len() >= 8)
        .ok_or_else(|| laravel::abort_with(422, "رمز عبور جدید باید حداقل ۸ نویسه باشد."))?;
    if !hash::check(old_pw, &auth.user.password).await {
        return Err(laravel::abort_with(422, "رمز عبور فعلی اشتباه است."));
    }
    let mut user = User::find_or_fail(auth.user.id).await?;
    let next_hash = hash::make(new_pw).await?;
    update!(user { password: next_hash }).await?;
    auth_api::revoke_all_sessions(user.id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn update_prefs(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let mut prof = auth_api::ensure_profile(auth.user.id).await?;
    let auto_r = body
        .get("auto_renewal")
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
        .unwrap_or(prof.auto_renewal);
    let rem_exp = body
        .get("remind_expire")
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
        .unwrap_or(prof.remind_expire);
    let rem_tr = body
        .get("remind_traffic")
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
        .unwrap_or(prof.remind_traffic);
    update!(prof {
        auto_renewal: auto_r,
        remind_expire: rem_exp,
        remind_traffic: rem_tr,
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn get_subscribe(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let key = auth_api::ensure_access_key(auth.user.id).await?;
    let sub = Subscription::first_where(Subscription::user_id.eq(auth.user.id)).await?;
    let plan = if let Some(ref s) = sub {
        Plan::find(s.plan_id).await?
    } else {
        None
    };
    let plan_extra = if let Some(ref p) = plan {
        PlanExtra::first_where(PlanExtra::plan_id.eq(p.id)).await?
    } else {
        None
    };
    let plan_json = if let (Some(p), Some(sub)) = (plan.as_ref(), sub.as_ref()) {
        let mut data = commerce::plan_to_api_json(p, plan_extra.as_ref()).await;
        if plan_extra
            .as_ref()
            .and_then(|ex| ex.custom_key.as_deref())
            .is_some_and(|key| !key.starts_with("gift-"))
        {
            data["transfer_enable"] = json!(sub.quota_bytes / protocols::BYTES_PER_GB);
            data["is_custom"] = json!(true);
        }
        Some(data)
    } else {
        None
    };
    let (alive_ip, ips) = protocols::user_alive_ips(auth.user.id).await?;
    let sub_url = crate::services::subscription_links::url(&key).await?;
    let method = match plan_extra.as_ref().and_then(|pe| pe.reset_traffic_method) {
        Some(method) => method,
        None => settings::get_i64("reset_traffic_method", 0).await? as i32,
    };
    let reset_day = sub
        .as_ref()
        .and_then(|s| commerce::reset_days(laravel::now().timestamp().as_second(), s.expires, method));
    Ok(Json(json!({
        "data": {
            "plan_id": sub.as_ref().map(|s| s.plan_id),
            "plan": plan_json,
            "email":auth.user.email,
            "is_staff":auth.profile.is_staff,
            "auto_renewal":auth.profile.auto_renewal,
            "token": key.token,
            "uuid": key.uuid,
            "u": sub.as_ref().map(|s| s.uploaded).unwrap_or(0),
            "d": sub.as_ref().map(|s| (s.used_bytes - s.uploaded).max(0)).unwrap_or(0),
            "transfer_enable": sub.as_ref().map(|s| s.quota_bytes).unwrap_or(0),
            "expired_at": sub.as_ref().map(|s| s.expires).filter(|&ts|ts!=0),
            "device_limit": auth.profile.device_limit,
            "alive_ip": alive_ip,
            "ips": ips.join(", "),
            "subscribe_url": sub_url,
            "reset_day":reset_day,
            "allow_new_period": settings::get_bool("allow_new_period", false).await?,
        }
    })))
}

pub async fn reset_security(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    access::issue(auth.user.id, true).await?;
    let key = auth_api::ensure_access_key(auth.user.id).await?;
    Ok(Json(json!({ "data": key.token })))
}

pub async fn unbind_telegram(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let mut prof = auth_api::ensure_profile(auth.user.id).await?;
    update!(prof {
        telegram_id: None::<i64>
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn get_stat(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let pending = Order::query()
        .filter(Order::user_id.eq(auth.user.id) & Order::status.eq("pending"))
        .get()
        .await?
        .len();
    let tickets = Ticket::query()
        .filter(Ticket::user_id.eq(auth.user.id) & Ticket::closed.eq(false))
        .get()
        .await?
        .len();
    let invited = crate::models::UserProfile::query()
        .filter(crate::models::UserProfile::invite_user_id.eq(Some(auth.user.id as i64)))
        .get()
        .await?
        .len();
    Ok(Json(json!({ "data": [pending, tickets, invited] })))
}

pub async fn new_period(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, None).await?;
    if !settings::get_bool("allow_new_period", false).await? {
        return Err(laravel::abort_with(422, "تجدید دوره زودهنگام فعال نیست."));
    }
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        let mut sub = Subscription::first_where(Subscription::user_id.eq(auth.user.id))
            .await?
            .ok_or_else(|| laravel::abort_with(422, "اشتراکی یافت نشد."))?;
        if sub.expires <= now || sub.used_bytes < sub.quota_bytes {
            return Err(laravel::abort_with(422, "فقط پس از اتمام حجم قابل استفاده است."));
        }
        let method = match PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id))
            .await?
            .and_then(|p| p.reset_traffic_method)
        {
            Some(m) => m,
            None => settings::get_i64("reset_traffic_method", 0).await? as i32,
        };
        let cycle = match method {
            0 | 1 => 30_i64,
            3 | 4 => 365_i64,
            _ => return Err(laravel::abort_with(422, "این اشتراک بازنشانی ندارد.")),
        };
        if sub.expires - now <= (cycle + 1) * 86400 {
            return Err(laravel::abort_with(
                422,
                "زمان باقی‌مانده برای شروع دورهٔ جدید کافی نیست.",
            ));
        }
        let days = if matches!(method, 1 | 4) {
            commerce::reset_days(now, sub.expires, method)
                .filter(|&d| d > 0)
                .unwrap_or(cycle)
        } else {
            cycle
        };
        let next_exp = sub.expires - days * 86400;
        for mut grant in crate::models::UserGroup::query()
            .filter(crate::models::UserGroup::user_id.eq(auth.user.id) & crate::models::UserGroup::is_paid.eq(true))
            .get()
            .await?
        {
            update!(grant {
                expired_at: Some(next_exp)
            })
            .await?;
        }
        update!(sub {
            expires: next_exp,
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn active_sessions(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = ApiSession::query()
        .filter(ApiSession::user_id.eq(auth.user.id) & ApiSession::revoked_at.is_null())
        .order_by(ApiSession::id.desc())
        .get()
        .await?;
    let mut map = serde_json::Map::new();
    for s in rows {
        let current = auth.session_guid.as_deref() == Some(s.guid.as_str());
        map.insert(
            s.guid,
            json!({
                "ip": s.ip,
                "login_at": s.login_at,
                "ua": s.ua,
                "device": s.device,
                "current": current,
            }),
        );
    }
    Ok(Json(json!({ "data": Value::Object(map) })))
}

pub async fn remove_active_session(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let sid = body
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شناسه نشست الزامی است."))?;
    let removed = auth_api::revoke_session(auth.user.id, sid).await?;
    Ok(Json(json!({ "data": removed })))
}

pub async fn user_logout(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, None).await?;
    if let Some(guid) = auth.session_guid {
        auth_api::revoke_session(auth.user.id, &guid).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn transfer_commission(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let amount = body.get("transfer_amount").and_then(Value::as_i64).unwrap_or(0);
    commerce::transfer_commission_to_wallet(auth.user.id, amount).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn redeem_giftcard(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let code = body
        .get("giftcard")
        .or_else(|| body.get("code"))
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "کد هدیه الزامی است."))?;
    let res = commerce::redeem_giftcard(auth.user.id, code).await?;
    Ok(Json(json!({
        "data": res,
        "type": res.get("type").cloned().unwrap_or(Value::Null),
        "value": res.get("value").cloned().unwrap_or(Value::Null),
    })))
}

pub async fn reserved_plans(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(auth.user.id))
        .order_by(ReservedPlan::id.desc())
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn wallet_history(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let postings = crate::models::Posting::query()
        .filter(crate::models::Posting::user_id.eq(auth.user.id))
        .order_by(crate::models::Posting::id.desc())
        .limit(20)
        .get()
        .await?;
    Ok(Json(json!({ "data": postings })))
}

pub async fn comm_config(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": settings::user_comm_config().await? })))
}

pub async fn traffic_log(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let days = q
        .get("days")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 90);
    let cutoff = laravel::now().timestamp().as_second() - days * 86400;
    let logs = TrafficLog::query()
        .filter(TrafficLog::user_id.eq(auth.user.id) & TrafficLog::day.ge(cutoff))
        .order_by(TrafficLog::day.desc())
        .get()
        .await?;
    let rows: Vec<Value> = logs
        .into_iter()
        .map(|l| {
            json!({
                "u": l.uploaded,
                "d": l.downloaded,
                "record_at": l.day,
                "node_id": l.node_id,
            })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn device_log(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let days = q
        .get("days")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 35);
    let cutoff = laravel::now().timestamp().as_second() - days * 86400;
    let rows = StatUserDevice::query()
        .filter(StatUserDevice::user_id.eq(auth.user.id) & StatUserDevice::day.ge(cutoff))
        .order_by(StatUserDevice::day.desc())
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let avg = if r.samples > 0 {
                (r.total_count as f64) / (r.samples as f64)
            } else {
                0.0
            };
            json!({
                "record_at": r.day,
                "peak": r.peak,
                "avg": (avg * 100.0).round() / 100.0,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

// ── Plans & Custom Plans ───────────────────────────────────────────────────

pub async fn plan_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let p = Plan::find_or_fail(id).await?;
        let ex = PlanExtra::first_where(PlanExtra::plan_id.eq(p.id)).await?;
        let sub = Subscription::first_where(Subscription::user_id.eq(auth.user.id)).await?;
        if !commerce::visible_to(&p, ex.as_ref(), sub.as_ref()) {
            return Err(laravel::abort_with(404, "پلن یافت نشد."));
        }
        return Ok(Json(json!({
            "gift_purchase_enabled": true,
            "data": commerce::plan_to_api_json(&p, ex.as_ref()).await
        })));
    }
    let mut plans = Plan::query()
        .filter(Plan::enabled.eq(true))
        .order_by(Plan::id.asc())
        .get()
        .await?;
    let extras: BTreeMap<u64, PlanExtra> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.plan_id, e))
        .collect();
    plans.sort_by_key(|p| extras.get(&p.id).map_or(0, |e| e.sort));
    let counts = commerce::plan_counts().await?;
    let mut out = Vec::new();
    for p in &plans {
        let ex = extras.get(&p.id);
        if ex.is_some_and(|e| e.custom_key.is_some() || !e.show) {
            continue;
        }
        let mut data = commerce::plan_to_api_json(p, ex).await;
        if let Some(limit) = ex.and_then(|e| e.capacity_limit) {
            data["capacity_limit"] = json!(i64::from(limit) - counts.get(&p.id).copied().unwrap_or(0));
        }
        out.push(data);
    }
    Ok(Json(json!({ "gift_purchase_enabled": true, "data": out })))
}

pub async fn plan_custom_catalogue(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::custom_plan_catalogue().await? })))
}

pub async fn plan_custom_quote(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let volume = body.get("volume_gb").and_then(Value::as_i64).unwrap_or(0);
    let days = body.get("duration_days").and_then(Value::as_i64).unwrap_or(0) as i32;
    let coupon = body.get("coupon_code").and_then(Value::as_str);
    let is_gift = body.get("is_gift").and_then(j_bool).unwrap_or(false);
    let q = commerce::custom_plan_quote(auth.user.id, volume, days, coupon, is_gift).await?;
    Ok(Json(json!({ "data": q })))
}

// ── Orders & Checkout ──────────────────────────────────────────────────────

pub async fn order_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let plan_id = body.get("plan_id").and_then(Value::as_u64).unwrap_or(0);
    let period = body.get("period").and_then(Value::as_str).unwrap_or("month_price");
    let coupon = body.get("coupon_code").and_then(Value::as_str);
    let deposit_amount = body.get("deposit_amount").and_then(Value::as_i64);
    let is_gift = body.get("is_gift").and_then(j_bool).unwrap_or(false);
    let source = body.get("source").and_then(Value::as_str).unwrap_or("api");
    let use_wallet = body.get("use_wallet").and_then(j_bool).unwrap_or(true);
    let (_order, extra) = commerce::create_order_with_options(
        auth.user.id,
        plan_id,
        period,
        coupon,
        deposit_amount,
        is_gift,
        commerce::OrderOptions { source, use_wallet },
    )
    .await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn order_save_gift(
    headers: HeaderMap,
    axum::Json(mut body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    body["is_gift"] = json!(true);
    order_save(headers, axum::Json(body)).await
}

pub async fn order_save_custom(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let token = body
        .get("quote_token")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "توکن قیمت‌گذاری الزامی است."))?;
    let use_wallet = body.get("use_wallet").and_then(j_bool).unwrap_or(false);
    let is_gift = body.get("is_gift").and_then(j_bool).unwrap_or(false);
    let source = body.get("source").and_then(Value::as_str).unwrap_or("api");
    let (_order, extra) = commerce::create_custom_order(auth.user.id, token, use_wallet, is_gift, source).await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn order_save_custom_gift(
    headers: HeaderMap,
    axum::Json(mut body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    body["is_gift"] = json!(true);
    order_save_custom(headers, axum::Json(body)).await
}

pub async fn order_checkout(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != auth.user.id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    if order.status == "paid" {
        return Ok(Json(json!({ "type": -1, "data": true })));
    }
    if order.status != "pending" {
        return Err(laravel::abort_with(422, "این سفارش قابل پرداخت نیست."));
    }
    let use_wallet = body.get("use_wallet").and_then(j_bool).unwrap_or(false);
    let method_id = body.get("method").and_then(protocols::val_to_u64);
    if order.amount == 0
        || (extra.period != "deposit"
            && (use_wallet || (method_id.is_none() && matches!(extra.period.as_str(), "custom_price" | "product")))
            && billing::balance(auth.user.id).await? >= order.amount)
    {
        commerce::open_order(order.id, Some("wallet"), order.amount > 0).await?;
        return Ok(Json(json!({ "type": -1, "data": true })));
    }
    let payment = if let Some(pid) = method_id {
        Payment::query()
            .filter(Payment::id.eq(pid) & Payment::enable.eq(true))
            .first_or_fail()
            .await?
    } else {
        Payment::query()
            .filter(Payment::enable.eq(true))
            .order_by(Payment::sort.asc())
            .first_or_fail()
            .await?
    };
    if payment.payment.eq_ignore_ascii_case("card2card") {
        let info = commerce::card_payment_info(auth.user.id, trade_no).await?;
        return Ok(Json(json!({ "type": 2, "data": info })));
    }
    let url = commerce::initiate_zibal(&order, &extra, &payment).await?;
    Ok(Json(json!({ "type": 1, "data": url })))
}

fn gift_receipt<'a>(
    status: &str,
    extra: Option<&'a OrderExtra>,
    coupon: Option<&'a Coupon>,
) -> (Option<&'a str>, Option<&'static str>, Option<&'static str>) {
    let Some(extra) = extra.filter(|e| e.is_gift) else {
        return (None, None, None);
    };
    if status == "paid"
        && extra.gift_coupon_id.is_some()
        && let Some(code) = extra.gift_code.as_deref().or_else(|| coupon.map(|c| c.code.as_str()))
    {
        let state = match coupon {
            None => "unavailable",
            Some(c) if c.limit_use.is_some_and(|n| c.used_count >= n) => "redeemed",
            Some(_) => "available",
        };
        return (Some(code), Some("coupon"), Some(state));
    }
    (
        None,
        None,
        Some(match status {
            "cancelled" => "cancelled",
            "refunded" => "refunded",
            _ => "pending",
        }),
    )
}

pub async fn order_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let status_filter = q
        .get("status")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let orders = Order::query()
        .filter(Order::user_id.eq(auth.user.id))
        .order_by(Order::id.desc())
        .get()
        .await?;
    let extras: BTreeMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(orders.iter().map(|o| o.id).collect::<Vec<_>>()))
        .get()
        .await?
        .into_iter()
        .map(|e| (e.order_id, e))
        .collect();
    let ids = extras
        .values()
        .filter_map(|e| e.gift_coupon_id.map(|id| id as u64))
        .collect::<Vec<_>>();
    let coupons: BTreeMap<_, _> = Coupon::query()
        .filter(Coupon::id.is_in(ids))
        .get()
        .await?
        .into_iter()
        .map(|c| (c.id as i64, c))
        .collect();
    let list: Vec<Value> = orders
        .into_iter()
        .filter_map(|o| {
            let ex = extras.get(&o.id);
            let coupon = ex.and_then(|e| e.gift_coupon_id).and_then(|id| coupons.get(&id));
            let (code, kind, state) = gift_receipt(&o.status, ex, coupon);
            let status_code = match o.status.as_str() {
                "pending" => 0,
                "paid" => 3,
                "cancelled" => 2,
                _ => 0,
            };
            if let Some(sf) = status_filter {
                let matched = match sf.parse::<i64>() {
                    Ok(code) => code == status_code,
                    Err(_) => o.status.eq_ignore_ascii_case(sf),
                };
                if !matched {
                    return None;
                }
            }
            Some(json!({
                "trade_no": ex.map(|e| e.trade_no.clone()).unwrap_or_else(|| format!("ORD{}", o.id)),
                "plan_id": o.plan_id,
                "name": o.name,
                "period": ex.map(|e| e.period.clone()).unwrap_or_else(|| "month_price".into()),
                "type": ex.map(|e| e.order_type).unwrap_or(1),
                "total_amount": o.amount,
                "status": status_code,
                "status_text": o.status,
                "is_gift": ex.map(|e| e.is_gift).unwrap_or(false),
                "gift_code": code,
                "gift_code_type": kind,
                "gift_status": state,
                "created_at": o.created_at.as_second(),
            }))
        })
        .collect();
    Ok(Json(json!({ "data": list })))
}

pub async fn order_detail(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != auth.user.id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    let coupon = match extra.gift_coupon_id {
        Some(id) => Coupon::find(id as u64).await?,
        None => None,
    };
    let (code, kind, state) = gift_receipt(&order.status, Some(&extra), coupon.as_ref());
    let delivery = if extra.period == "product" {
        content::delivery_view_for_order(order.id, Some(auth.user.id)).await?
    } else {
        None
    };
    let plan_json = if let Some(p) = Plan::find(order.plan_id).await? {
        let pe = PlanExtra::first_where(PlanExtra::plan_id.eq(p.id)).await?;
        Some(commerce::plan_to_api_json(&p, pe.as_ref()).await)
    } else {
        None
    };
    let status_code = match order.status.as_str() {
        "pending" => 0,
        "paid" => 3,
        "cancelled" => 2,
        _ => 0,
    };
    Ok(Json(json!({
        "data": {
            "id": order.id,
            "trade_no": extra.trade_no,
            "plan_id": order.plan_id,
            "plan": plan_json,
            "name": order.name,
            "period": extra.period,
            "type": extra.order_type,
            "total_amount": order.amount,
            "discount_amount": extra.discount_amount,
            "balance_amount": extra.balance_amount,
            "surplus_amount": extra.surplus_amount,
            "refund_amount": extra.refund_amount,
            "callback_no": extra.callback_no,
            "loyalty_points": extra.loyalty_points,
            "loyalty_amount": extra.loyalty_amount,
            "status": status_code,
            "is_gift": extra.is_gift,
            "gift_code": code,
            "gift_code_type": kind,
            "gift_status": state,
            "delivery": delivery,
            "created_at": order.created_at.as_second(),
        }
    })))
}

pub async fn order_check(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let order = Order::find_or_fail(extra.order_id).await?;
    if order.user_id != auth.user.id {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    let code = match order.status.as_str() {
        "pending" => 0,
        "paid" => 3,
        "cancelled" => 2,
        _ => 0,
    };
    Ok(Json(json!({ "data": code })))
}

pub async fn order_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    commerce::cancel_order_by_id(auth.user.id, extra.order_id, false).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn payment_methods(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = Payment::query()
        .filter(Payment::enable.eq(true))
        .order_by(Payment::sort.asc())
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "payment": p.payment,
                "icon": p.icon,
                "handling_fee_fixed": p.handling_fee_fixed,
                "handling_fee_percent": p.handling_fee_percent,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

// ── Card-to-Card ───────────────────────────────────────────────────────────

pub async fn card_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    Ok(Json(
        json!({ "data": commerce::card_payment_info(auth.user.id, trade_no).await? }),
    ))
}

pub async fn card_claim(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let tracking = body
        .get("tracking_number")
        .or_else(|| body.get("reference_code"))
        .and_then(Value::as_str);
    if crate::models::CardPayment::first_where(crate::models::CardPayment::trade_no.eq(trade_no))
        .await?
        .is_none()
    {
        let _ = commerce::card_payment_info(auth.user.id, trade_no).await?;
    }
    let cp = commerce::card_payment_claim(auth.user.id, trade_no, tracking, None).await?;
    Ok(Json(json!({ "data": cp })))
}

pub async fn card_receipt(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let raw_b64 = body
        .get("receipt_base64")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "فایل رسید الزامی است."))?;
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    let bytes = BASE64_STANDARD
        .decode(raw_b64.trim())
        .map_err(|_| laravel::abort_with(422, "فرمت فایل رسید نامعتبر است."))?;
    if bytes.is_empty() || bytes.len() > 3 * 1024 * 1024 {
        return Err(laravel::abort_with(422, "حجم فایل رسید باید کمتر از ۳ مگابایت باشد."));
    }
    let path = format!("card_receipts/{}.bin", Uuid::new_v4().simple());
    storage::put(&path, bytes).await?;
    let mut cp = CardPayment::query()
        .filter(CardPayment::trade_no.eq(trade_no) & CardPayment::user_id.eq(auth.user.id))
        .first_or_fail()
        .await?;
    update!(cp {
        receipt_path: Some(path),
    })
    .await?;
    if cp.status == "claimed" {
        let _ = platform::notify_admins_card_receipt_attached(&cp).await;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn card_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let mut cp = CardPayment::query()
        .filter(CardPayment::trade_no.eq(trade_no) & CardPayment::user_id.eq(auth.user.id))
        .first_or_fail()
        .await?;
    if cp.status != "pending" {
        return Err(laravel::abort_with(422, "فقط پرداخت در انتظار قابل لغو است."));
    }
    update!(cp { status: "cancelled" }).await?;
    Ok(Json(json!({ "data": true })))
}

// ── Coupons, Invites, Loyalty, Add-ons ─────────────────────────────────────

pub async fn coupon_check(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "کد تخفیف الزامی است."))?;
    let plan_id = body.get("plan_id").and_then(Value::as_u64);
    let period = body.get("period").and_then(Value::as_str);
    let (coupon, _) = commerce::validate_coupon(code, auth.user.id, plan_id, period, 1_000_000).await?;
    Ok(Json(json!({
        "data": {
            "id": coupon.id,
            "code": coupon.code,
            "name": coupon.name,
            "type": coupon.coupon_type,
            "value": coupon.value,
        }
    })))
}

pub async fn invite_save(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let code = commerce::create_invite_code(auth.user.id).await?;
    Ok(Json(json!({ "data": code })))
}

pub async fn invite_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let codes = InviteCode::query()
        .filter(InviteCode::user_id.eq(auth.user.id))
        .order_by(InviteCode::id.desc())
        .get()
        .await?;
    let invited_count = crate::models::UserProfile::query()
        .filter(crate::models::UserProfile::invite_user_id.eq(Some(auth.user.id as i64)))
        .get()
        .await?
        .len();
    let total_earned: i64 = CommissionLog::query()
        .filter(CommissionLog::invite_user_id.eq(auth.user.id))
        .get()
        .await?
        .into_iter()
        .map(|l| l.get_amount)
        .sum();
    let rate = auth
        .profile
        .commission_rate
        .map(i64::from)
        .unwrap_or(settings::get_i64("invite_commission", 10).await?);
    Ok(Json(json!({
        "data": {
            "codes": codes,
            "stat": [invited_count, total_earned, 0, rate, auth.profile.commission_balance],
        }
    })))
}

pub async fn invite_details(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let all = CommissionLog::query()
        .filter(CommissionLog::invite_user_id.eq(auth.user.id))
        .order_by(CommissionLog::id.desc())
        .get()
        .await?;
    let total = all.len();
    let current = q
        .get("current")
        .or_else(|| q.get("page"))
        .and_then(|s| s.parse::<usize>().ok());
    let page_size = q
        .get("page_size")
        .or_else(|| q.get("pageSize"))
        .and_then(|s| s.parse::<usize>().ok());
    let slice = if let (Some(c), Some(ps)) = (current, page_size) {
        let size = ps.clamp(1, 200);
        let start = (c.max(1) - 1).saturating_mul(size).min(total);
        let end = start.saturating_add(size).min(total);
        &all[start..end]
    } else {
        let end = total.min(50);
        &all[..end]
    };
    let data: Vec<Value> = slice
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "invite_user_id": l.invite_user_id,
                "user_id": l.user_id,
                "trade_no": l.trade_no,
                "order_amount": l.order_amount,
                "get_amount": l.get_amount,
                "level": l.level,
                "created_at": l.created_at.as_second(),
                "updated_at": l.updated_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": data, "total": total })))
}

pub async fn loyalty_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::loyalty_info(auth.user.id).await? })))
}

pub async fn loyalty_history(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(auth.user.id))
        .order_by(LoyaltyLog::id.desc())
        .limit(50)
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn loyalty_redeem(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let kind = body.get("kind").and_then(Value::as_str).unwrap_or("");
    let pack = body.get("pack").and_then(Value::as_i64).unwrap_or(0);
    Ok(Json(
        json!({ "data": commerce::loyalty_redeem(auth.user.id, kind, pack).await? }),
    ))
}

pub async fn loyalty_pay(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let points = body.get("points").and_then(Value::as_i64).unwrap_or(0);
    Ok(Json(
        json!({ "data": commerce::loyalty_pay_order(auth.user.id, trade_no, points).await? }),
    ))
}

pub async fn loyalty_unpay(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let trade_no = body
        .get("trade_no")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    Ok(Json(
        json!({ "data": commerce::loyalty_unpay_order(auth.user.id, trade_no).await? }),
    ))
}

pub async fn addon_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::addon_list(auth.user.id).await? })))
}

pub async fn addon_enable(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let gid = body.get("group_id").and_then(Value::as_u64).unwrap_or(0);
    commerce::addon_enable(auth.user.id, gid).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn addon_disable(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let gid = body.get("group_id").and_then(Value::as_u64).unwrap_or(0);
    commerce::addon_disable(auth.user.id, gid).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn addon_usage(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::addon_usage(auth.user.id).await? })))
}

// ── Digital Storefront, Appstore, Music, Servers, Tickets, Notices, Docs ───

pub async fn product_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": content::product_list_for_user().await? })))
}

pub async fn product_order(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let pid = body.get("product_id").and_then(Value::as_u64).unwrap_or(0);
    let source = body.get("source").and_then(Value::as_str).unwrap_or("api");
    let (_order, extra) = commerce::create_product_order(auth.user.id, pid, source).await?;
    Ok(Json(json!({ "data": extra.trade_no })))
}

pub async fn product_purchases(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let deliveries = ProductDelivery::query()
        .filter(ProductDelivery::user_id.eq(auth.user.id))
        .order_by(ProductDelivery::id.desc())
        .get()
        .await?;
    let mut out = Vec::new();
    for d in deliveries {
        if let Some(view) = content::delivery_view_for_order(d.order_id as u64, Some(auth.user.id)).await? {
            out.push(view);
        }
    }
    Ok(Json(json!({ "data": out })))
}

pub async fn product_delivery(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let trade_no = q
        .get("trade_no")
        .ok_or_else(|| laravel::abort_with(422, "شماره سفارش الزامی است."))?;
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
    let view = content::delivery_view_for_order(extra.order_id, Some(auth.user.id)).await?;
    Ok(Json(json!({ "data": view })))
}

pub async fn appstore_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": content::appstore_catalog_json(false).await? })))
}

pub async fn music_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rev = q.get("rev").map(String::as_str);
    Ok(Json(
        json!({ "data": content::music_catalogue_for_user(auth.user.id, rev).await? }),
    ))
}

pub async fn music_lyrics(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let id = q
        .get("id")
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| laravel::abort_with(422, "شناسه آهنگ الزامی است."))?;
    let track = MusicTrack::find_or_fail(id).await?;
    Ok(Json(json!({ "data": { "id": track.id, "lyrics": track.lyrics } })))
}

pub async fn music_download(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let tid = body
        .get("id")
        .or_else(|| body.get("track_id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(Json(
        json!({ "data": content::record_music_download(auth.user.id, tid).await? }),
    ))
}

pub async fn music_played(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let tid = body
        .get("id")
        .or_else(|| body.get("track_id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut track = MusicTrack::find_or_fail(tid).await?;
    let next = track.play_count + 1;
    update!(track { play_count: next }).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn music_like(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let tid = body
        .get("id")
        .or_else(|| body.get("track_id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut track = MusicTrack::find_or_fail(tid).await?;
    let liked = if let Some(existing) = MusicLike::query()
        .filter(MusicLike::user_id.eq(auth.user.id) & MusicLike::track_id.eq(tid))
        .first()
        .await?
    {
        MusicLike::query()
            .filter(MusicLike::id.eq(existing.id))
            .delete()
            .await?;
        let next = (track.like_count - 1).max(0);
        update!(track { like_count: next }).await?;
        false
    } else {
        create!(MusicLike {
            user_id: auth.user.id,
            track_id: tid,
        })
        .await?;
        let next = track.like_count + 1;
        update!(track { like_count: next }).await?;
        true
    };
    Ok(Json(json!({ "data": { "liked": liked } })))
}

pub async fn server_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let Some(sub) = Subscription::first_where(Subscription::user_id.eq(auth.user.id)).await? else {
        return Ok(Json(json!({ "data": [] })));
    };
    if !access::active(&sub) {
        return Ok(Json(json!({ "data": [] })));
    }
    let nodes = protocols::available_nodes_for_user(auth.user.id, &sub).await?;
    let data: Vec<Value> = nodes.iter().map(protocols::FullNode::to_user_json).collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn ticket_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let ticket = Ticket::query()
            .filter(Ticket::id.eq(id) & Ticket::user_id.eq(auth.user.id))
            .first_or_fail()
            .await?;
        let msgs = TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(ticket.id))
            .order_by(TicketMessage::id.asc())
            .get()
            .await?;
        let reply_status = msgs.last().map(|m| i32::from(m.user_id != auth.user.id)).unwrap_or(0);
        let msg_json: Vec<Value> = msgs
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "ticket_id": m.ticket_id,
                    "user_id": m.user_id,
                    "is_me": m.user_id == auth.user.id,
                    "message": m.message,
                    "created_at": m.created_at.as_second(),
                    "updated_at": m.updated_at.as_second(),
                })
            })
            .collect();
        return Ok(Json(json!({
            "data": {
                "id": ticket.id,
                "user_id": ticket.user_id,
                "subject": ticket.subject,
                "level": ticket.level,
                "status": i32::from(ticket.closed),
                "reply_status": reply_status,
                "created_at": ticket.created_at.as_second(),
                "updated_at": ticket.updated_at.as_second(),
                "message": msg_json,
            }
        })));
    }
    let list = Ticket::query()
        .filter(Ticket::user_id.eq(auth.user.id))
        .order_by(Ticket::id.desc())
        .get()
        .await?;
    let all_msgs = TicketMessage::query().order_by(TicketMessage::id.asc()).get().await?;
    let mut last_sender: BTreeMap<u64, u64> = BTreeMap::new();
    for m in all_msgs {
        last_sender.insert(m.ticket_id, m.user_id);
    }
    let data: Vec<Value> = list
        .into_iter()
        .map(|t| {
            let reply_status = last_sender
                .get(&t.id)
                .map(|&uid| i32::from(uid != auth.user.id))
                .unwrap_or(0);
            json!({
                "id": t.id,
                "user_id": t.user_id,
                "subject": t.subject,
                "level": t.level,
                "status": i32::from(t.closed),
                "reply_status": reply_status,
                "created_at": t.created_at.as_second(),
                "updated_at": t.updated_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn ticket_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let subject = body
        .get("subject")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 120)
        .ok_or_else(|| laravel::abort_with(422, "موضوع تیکت الزامی است."))?;
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 4000)
        .ok_or_else(|| laravel::abort_with(422, "متن پیام الزامی است."))?;
    let level = body
        .get("level")
        .and_then(protocols::val_to_i64)
        .unwrap_or(1)
        .clamp(0, 2) as i32;
    let id = db::transaction(async |_| {
        if Ticket::query()
            .filter(Ticket::user_id.eq(auth.user.id) & Ticket::closed.eq(false))
            .first()
            .await?
            .is_some()
        {
            return Err(laravel::abort_with(422, "ابتدا تیکت باز قبلی را ببندید."));
        }
        let t = create!(Ticket {
            user_id: auth.user.id,
            subject,
            level,
            closed: false,
        })
        .await?;
        create!(TicketMessage {
            ticket_id: t.id,
            user_id: auth.user.id,
            message,
        })
        .await?;
        Ok(t.id)
    })
    .await?;
    if let Some(ticket) = Ticket::find(id).await? {
        let _ = platform::notify_admins_ticket(&ticket, auth.user.id, message, false).await;
    }
    Ok(Json(json!({ "data": id })))
}

pub async fn ticket_reply(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let id = body.get("id").and_then(protocols::val_to_u64).unwrap_or(0);
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 4000)
        .ok_or_else(|| laravel::abort_with(422, "متن پیام الزامی است."))?;
    let ticket = Ticket::query()
        .filter(Ticket::id.eq(id) & Ticket::user_id.eq(auth.user.id))
        .first_or_fail()
        .await?;
    if ticket.closed {
        return Err(laravel::abort_with(422, "تیکت بسته شده است."));
    }
    create!(TicketMessage {
        ticket_id: ticket.id,
        user_id: auth.user.id,
        message,
    })
    .await?;
    let _ = platform::notify_admins_ticket(&ticket, auth.user.id, message, true).await;
    Ok(Json(json!({ "data": true })))
}

pub async fn ticket_close(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let id = body.get("id").and_then(protocols::val_to_u64).unwrap_or(0);
    let mut ticket = Ticket::query()
        .filter(Ticket::id.eq(id) & Ticket::user_id.eq(auth.user.id))
        .first_or_fail()
        .await?;
    update!(ticket { closed: true }).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn ticket_withdraw(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    if settings::get_bool("withdraw_close_enable", false).await? {
        return Err(laravel::abort_with(422, "برداشت کمیسیون موقتاً بسته است."));
    }
    let min_limit = settings::get_i64("commission_withdraw_limit", 100_000).await?;
    if auth.profile.commission_balance < min_limit {
        return Err(laravel::abort_with(
            422,
            "موجودی کمیسیون کمتر از حداقل مجاز برداشت است.",
        ));
    }
    let method = body
        .get("withdraw_method")
        .and_then(Value::as_str)
        .unwrap_or("کارت بانکی");
    let account_owned = match body.get("withdraw_account") {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    if account_owned.is_empty() {
        return Err(laravel::abort_with(422, "شماره حساب یا کارت الزامی است."));
    }
    let msg = format!(
        "درخواست برداشت کمیسیون\nروش: {method}\nحساب: {account_owned}\nمبلغ: {}",
        auth.profile.commission_balance
    );
    let t = create!(Ticket {
        user_id: auth.user.id,
        subject: "درخواست برداشت کمیسیون",
        level: 2_i32,
        closed: false,
    })
    .await?;
    create!(TicketMessage {
        ticket_id: t.id,
        user_id: auth.user.id,
        message: &msg,
    })
    .await?;
    Ok(Json(json!({ "data": t.id })))
}

pub async fn notice_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = Notice::query()
        .filter(Notice::show.eq(true))
        .order_by(Notice::id.desc())
        .get()
        .await?;
    let filtered: Vec<Value> = rows
        .into_iter()
        .filter(|n| {
            n.target_email
                .as_deref()
                .is_none_or(|e| e.trim().is_empty() || e.eq_ignore_ascii_case(&auth.user.email))
        })
        .map(|n| {
            let tags_val = serde_json::from_str::<Value>(&n.tags).unwrap_or_else(|_| json!([]));
            json!({
                "id": n.id,
                "title": n.title,
                "content": n.content,
                "img_url": n.img_url,
                "tags": tags_val,
                "show": i32::from(n.show),
                "created_at": n.created_at.as_second(),
                "updated_at": n.updated_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": filtered })))
}

pub async fn knowledge_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let a = KnowledgeArticle::find_or_fail(id).await?;
        return Ok(Json(json!({
            "data": {
                "id": a.id,
                "language": a.language,
                "category": a.category,
                "title": a.title,
                "body": a.body,
                "sort": a.sort,
                "show": i32::from(a.show),
                "created_at": a.created_at.as_second(),
                "updated_at": a.updated_at.as_second(),
            }
        })));
    }
    let lang = q.get("language").map(String::as_str);
    let keyword = q
        .get("keyword")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let rows = KnowledgeArticle::query()
        .filter(KnowledgeArticle::show.eq(true))
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.desc())
        .get()
        .await?;
    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for a in rows {
        if let Some(l) = lang
            && !l.is_empty()
            && !a.language.eq_ignore_ascii_case(l)
        {
            continue;
        }
        if let Some(ref kw) = keyword
            && !a.title.to_ascii_lowercase().contains(kw)
            && !a.body.to_ascii_lowercase().contains(kw)
            && !a.category.to_ascii_lowercase().contains(kw)
        {
            continue;
        }
        grouped.entry(a.category.clone()).or_default().push(json!({
            "id": a.id,
            "language": a.language,
            "category": a.category,
            "title": a.title,
            "body": a.body,
            "sort": a.sort,
            "show": i32::from(a.show),
            "created_at": a.created_at.as_second(),
            "updated_at": a.updated_at.as_second(),
        }));
    }
    Ok(Json(json!({ "data": grouped })))
}

pub async fn knowledge_categories(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let rows = KnowledgeArticle::query()
        .filter(KnowledgeArticle::show.eq(true))
        .get()
        .await?;
    let cats: BTreeSet<String> = rows.into_iter().map(|a| a.category).collect();
    Ok(Json(json!({ "data": cats.into_iter().collect::<Vec<_>>() })))
}

pub async fn telegram_bot_info(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let username = settings::get_or("telegram_bot_username", "").await?;
    let enabled = settings::get_bool("telegram_bot_enable", false).await?;
    Ok(Json(json!({
        "data": {
            "username": username,
            "enabled": enabled,
        }
    })))
}

pub async fn telegram_link(headers: HeaderMap) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, None).await?;
    let code = platform::issue_telegram_link_code(auth.user.id).await?;
    let username = settings::get_or("telegram_bot_username", "").await?;
    let link = if username.is_empty() {
        None
    } else {
        Some(format!("https://t.me/{username}?start=bind_{code}"))
    };
    Ok(Json(json!({ "data": { "code": code, "link": link } })))
}

pub async fn comm_stripe_pk(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    let pk = resolve_stripe_pk(q.get("id").and_then(|s| s.parse::<u64>().ok())).await?;
    Ok(Json(json!({ "data": pk })))
}

pub async fn comm_stripe_pk_post(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, body.get("auth_data").and_then(Value::as_str)).await?;
    let pk = resolve_stripe_pk(body.get("id").and_then(protocols::val_to_u64)).await?;
    Ok(Json(json!({ "data": pk })))
}

async fn resolve_stripe_pk(id: Option<u64>) -> laravel::Result<String> {
    if let Some(pid) = id
        && let Some(pay) = Payment::find(pid).await?
        && let Ok(cfg) = serde_json::from_str::<Value>(&pay.config_json)
        && let Some(s) = cfg.get("stripe_pk_live").and_then(Value::as_str)
    {
        return Ok(s.to_owned());
    }
    settings::get_or("stripe_pk_live", "").await
}

pub async fn tutorial_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _auth = auth_api::authenticate(&headers, q_auth(&q)).await?;
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let a = KnowledgeArticle::find_or_fail(id).await?;
        if !a.show {
            return Err(laravel::abort(404));
        }
        return Ok(Json(json!({
            "data": {
                "id": a.id,
                "category_id": 0,
                "category": a.category,
                "language": a.language,
                "title": a.title,
                "body": a.body,
                "steps": a.body,
                "sort": a.sort,
                "show": i32::from(a.show),
                "created_at": a.created_at.as_second(),
                "updated_at": a.updated_at.as_second(),
            }
        })));
    }
    let lang = q.get("language").map(String::as_str);
    let rows = KnowledgeArticle::query()
        .filter(KnowledgeArticle::show.eq(true))
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.desc())
        .get()
        .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .filter(|a| lang.is_none_or(|l| l.is_empty() || a.language.eq_ignore_ascii_case(l)))
        .map(|a| {
            json!({
                "id": a.id,
                "category_id": 0,
                "category": a.category,
                "language": a.language,
                "title": a.title,
                "body": a.body,
                "steps": a.body,
                "sort": a.sort,
                "show": i32::from(a.show),
                "created_at": a.created_at.as_second(),
                "updated_at": a.updated_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({
        "data": {
            "tutorials": out,
            "safe_area_var": "",
        }
    })))
}
