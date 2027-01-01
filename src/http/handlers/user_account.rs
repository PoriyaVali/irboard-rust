//! The customer's own account in the app's API: PHP Irboard's `User\UserController` and
//! `User\StatController`. Switches are 0 and 1, times are seconds and amounts are tomans.

use crate::http::input::{self, Query};
use crate::models::{
    AccessKey, ApiSession, CardPayment, Order, OrderExtra, Plan, PlanExtra, ReservedPlan, StatUserDevice, Subscription,
    Ticket, User, UserProfile,
};
use crate::services::{
    access, auth_api, billing, calendar, commerce, commissions, delivery, giftcards, node_crypto, old_passwords,
    order_view, payments::money, protocols, settings, statistics, subscription_links,
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{cache, db, hash, model::update, prelude::*};
use serde_json::{Map, Value, json};
use std::fmt::Write;

fn done() -> laravel::Result<Json<Value>> {
    Ok(Json(json!({ "data": true })))
}

/// When a subscription ends, as PHP Irboard says it: never is nothing, and an account without a
/// subscription has 0, which is over.
fn expired_at(subscription: Option<&Subscription>) -> Option<i64> {
    subscription.map_or(Some(0), |subscription| {
        Some(subscription.expires).filter(|expires| *expires != 0)
    })
}

/// No limit is nothing.
fn limit(number: i32) -> Option<i32> {
    (number > 0).then_some(number)
}

/// The picture that belongs to an address.
fn avatar(email: &str) -> String {
    let digest = node_crypto::md5_hex(email.as_bytes());
    format!("https://cravatar.cn/avatar/{digest}?s=64&d=identicon")
}

// ── The account ────────────────────────────────────────────────────────────

pub async fn info(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let (user, profile) = (&auth.user, &auth.profile);
    let subscription = Subscription::first_where(Subscription::user_id.eq(user.id)).await?;
    let key = auth_api::ensure_access_key(user.id).await?;
    let last_login_at: Option<i64> = ApiSession::query()
        .filter(ApiSession::user_id.eq(user.id))
        .max(ApiSession::login_at)
        .await?;
    let reserved = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user.id) & ReservedPlan::status.eq(0_i32))
        .count()
        .await?;
    let mut info = json!({
        "id": user.id,
        "name": user.name,
        "email": user.email,
        "transfer_enable": subscription.as_ref().map_or(0, |subscription| subscription.quota_bytes),
        "device_limit": limit(profile.device_limit),
        "last_login_at": last_login_at,
        "created_at": user.created_at.as_second(),
        "banned": i32::from(profile.banned),
        "auto_renewal": i32::from(profile.auto_renewal),
        "remind_expire": i32::from(profile.remind_expire),
        "remind_traffic": i32::from(profile.remind_traffic),
        "expired_at": expired_at(subscription.as_ref()),
        "balance": billing::balance(user.id).await?,
        "commission_balance": profile.commission_balance,
        "plan_id": subscription.as_ref().map(|subscription| subscription.plan_id),
        "discount": limit(profile.discount),
        "commission_rate": profile.commission_rate,
        "telegram_id": profile.telegram_id,
        "uuid": key.uuid,
        "is_staff": i32::from(profile.is_staff),
        "loyalty_points": profile.loyalty_points,
        "avatar_url": avatar(&user.email),
        "reserved_count": reserved,
    });
    // A receipt that an administrator is looking at keeps the customer from paying again.
    let two_days_ago = laravel::now().timestamp().saturating_sub(48.hours())?;
    let claimed = CardPayment::query()
        .filter(CardPayment::user_id.eq(user.id) & CardPayment::status.eq("claimed"))
        .filter(CardPayment::created_at.gt(two_days_ago))
        .order_by(CardPayment::id.desc())
        .first()
        .await?;
    if let Some(card) = claimed {
        info["pending_card_payment"] = json!({
            "trade_no": card.trade_no,
            "amount": card.expected_amount,
            "claimed_at": card.claimed_at,
            "status": card.status,
        });
    }
    Ok(Json(json!({ "data": info })))
}

pub async fn check_login(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let mut data = json!({ "is_login": true });
    if auth.is_admin {
        data["is_admin"] = json!(true);
    }
    data["is_staff"] = json!(auth.is_staff);
    Ok(Json(json!({ "data": data })))
}

pub async fn change_password(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    // Blanks are part of a password.
    let typed = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or("");
    let password = typed("new_password");
    if password.chars().count() < 8 {
        return Err(laravel::abort_with(422, "رمز عبور جدید باید حداقل ۸ نویسه باشد."));
    }
    let mut user = auth.user;
    if !old_passwords::check(typed("old_password"), &user.password).await {
        return Err(laravel::abort_with(422, "رمز عبور فعلی اشتباه است."));
    }
    let password = hash::make(password).await?;
    update!(user { password }).await?;
    cache::forget(&auth_api::password_limit_key(&user.email)).await?;
    auth_api::revoke_all_sessions(user.id).await?;
    done()
}

pub async fn update_preferences(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let mut profile = auth.profile;
    let wanted = |name: &str, now: bool| match body.get(name) {
        None | Some(Value::Null) => Ok(now),
        Some(value) => protocols::val_to_bool(value).ok_or_else(|| laravel::abort_with(422, "پارامتر نادرست است")),
    };
    update!(profile {
        auto_renewal: wanted("auto_renewal", profile.auto_renewal)?,
        remind_expire: wanted("remind_expire", profile.remind_expire)?,
        remind_traffic: wanted("remind_traffic", profile.remind_traffic)?,
    })
    .await?;
    done()
}

/// How many pending orders, open tickets and invited accounts there are.
pub async fn get_stat(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let id = auth.user.id;
    let pending = Order::query()
        .filter(Order::user_id.eq(id) & Order::status.eq("pending"))
        .count();
    let tickets = Ticket::query()
        .filter(Ticket::user_id.eq(id) & Ticket::closed.eq(false))
        .count();
    let invited = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(id as i64)))
        .count();
    Ok(Json(
        json!({ "data": [pending.await?, tickets.await?, invited.await?] }),
    ))
}

pub async fn unbind_telegram(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let mut profile = auth.profile;
    update!(profile {
        telegram_id: None::<i64>
    })
    .await?;
    done()
}

// ── The subscription ───────────────────────────────────────────────────────

pub async fn get_subscribe(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let (user, profile) = (&auth.user, &auth.profile);
    let key = auth_api::ensure_access_key(user.id).await?;
    let subscription = Subscription::first_where(Subscription::user_id.eq(user.id)).await?;
    let (mut plan, mut plan_extra) = (None, None);
    if let Some(subscription) = &subscription {
        plan = Plan::find(subscription.plan_id).await?;
        plan_extra = PlanExtra::first_where(PlanExtra::plan_id.eq(subscription.plan_id)).await?;
    }
    let (alive_ip, ips) = protocols::user_alive_ips(user.id).await?;
    let method = match plan_extra.as_ref().and_then(|extra| extra.reset_traffic_method) {
        Some(method) => method,
        None => settings::get_i64("reset_traffic_method", 0).await? as i32,
    };
    let now = laravel::now().timestamp().as_second();
    let of_subscription = |field: fn(&Subscription) -> i64| subscription.as_ref().map_or(0, field);
    let mut data = json!({
        "plan_id": subscription.as_ref().map(|subscription| subscription.plan_id),
        "token": key.token,
        "expired_at": expired_at(subscription.as_ref()),
        "u": of_subscription(|subscription| subscription.uploaded),
        "d": of_subscription(|subscription| (subscription.used_bytes - subscription.uploaded).max(0)),
        "transfer_enable": of_subscription(|subscription| subscription.quota_bytes),
        "device_limit": limit(profile.device_limit),
        "email": user.email,
        "uuid": key.uuid,
        "is_staff": i32::from(profile.is_staff),
        "auto_renewal": i32::from(profile.auto_renewal),
        "alive_ip": alive_ip,
        "ips": ips.join(", "),
        "subscribe_url": subscription_links::url(&key).await?,
        "reset_day": subscription
            .as_ref()
            .and_then(|subscription| commerce::reset_days(now, subscription.expires, method)),
        "allow_new_period": settings::get_i64("allow_new_period", 0).await?,
    });
    if let (Some(plan), Some(subscription)) = (&plan, &subscription) {
        let mut shown = commerce::plan_to_api_json(plan, plan_extra.as_ref()).await;
        // A package has one plan for everybody. What this customer bought of it is theirs.
        let is_package = plan_extra
            .as_ref()
            .and_then(|extra| extra.custom_key.as_deref())
            .is_some_and(|key| !key.starts_with("gift-"));
        if is_package {
            shown["transfer_enable"] = json!(subscription.quota_bytes / protocols::BYTES_PER_GB);
            shown["is_custom"] = json!(true);
        }
        data["plan"] = shown;
    }
    Ok(Json(json!({ "data": data })))
}

/// New keys for the customer's devices. Answers the new address of the subscription.
pub async fn reset_security(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    access::issue(auth.user.id, true).await?;
    let key = auth_api::ensure_access_key(auth.user.id).await?;
    Ok(Json(json!({ "data": subscription_links::url(&key).await? })))
}

/// Begin the next period of a subscription early: its traffic is free again and it ends that much
/// sooner.
pub async fn new_period(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.as_deref().and_then(input::token_in)).await?;
    if !settings::get_bool("allow_new_period", false).await? {
        return Err(laravel::abort_with(422, "تجدید دوره زودهنگام فعال نیست."));
    }
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        let mut subscription = Subscription::first_where(Subscription::user_id.eq(auth.user.id))
            .await?
            .ok_or_else(|| laravel::abort_with(422, "اشتراکی یافت نشد."))?;
        if subscription.expires <= now || subscription.used_bytes < subscription.quota_bytes {
            return Err(laravel::abort_with(422, "فقط پس از اتمام حجم قابل استفاده است."));
        }
        let of_plan = PlanExtra::first_where(PlanExtra::plan_id.eq(subscription.plan_id))
            .await?
            .and_then(|plan| plan.reset_traffic_method);
        let method = match of_plan {
            Some(method) => method,
            None => settings::get_i64("reset_traffic_method", 0).await? as i32,
        };
        let period = match method {
            0 | 1 => 30,
            3 | 4 => 365,
            _ => return Err(laravel::abort_with(422, "این اشتراک بازنشانی ندارد.")),
        };
        if subscription.expires - now <= (period + 1) * calendar::DAY {
            return Err(laravel::abort_with(
                422,
                "زمان باقی‌مانده برای شروع دورهٔ جدید کافی نیست.",
            ));
        }
        // Counted from the day of the month or year it began on, the rest of this period is given up.
        let days = match method {
            1 | 4 => commerce::reset_days(now, subscription.expires, method)
                .filter(|days| *days > 0)
                .unwrap_or(period),
            _ => period,
        };
        let expires = subscription.expires - days * calendar::DAY;
        update!(subscription {
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        delivery::set_expiry(&mut subscription, expires).await
    })
    .await?;
    done()
}

pub async fn reserved_plans(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    Ok(Json(json!({ "data": order_view::waiting(auth.user.id).await? })))
}

pub async fn redeem_giftcard(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let code = match input::text(&body, "giftcard") {
        "" => input::text(&body, "code"),
        code => code,
    };
    if code.is_empty() {
        return Err(laravel::abort_with(422, "کد هدیه الزامی است."));
    }
    Ok(Json(giftcards::redeem(auth.user.id, code).await?.answer()))
}

// ── Sessions ───────────────────────────────────────────────────────────────

/// Where the account is signed in. `current` is the device that asks.
pub async fn active_sessions(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let sessions = ApiSession::query()
        .filter(ApiSession::user_id.eq(auth.user.id) & ApiSession::revoked_at.is_null())
        .order_by(ApiSession::id.asc())
        .get()
        .await?;
    let shown: Map<String, Value> = sessions
        .into_iter()
        .map(|session| {
            let current = auth.session_guid.as_ref() == Some(&session.guid);
            let about = json!({
                "ip": session.ip,
                "login_at": session.login_at,
                "ua": session.ua,
                "device": session.device,
                "current": current,
            });
            (session.guid, about)
        })
        .collect();
    Ok(Json(json!({ "data": shown })))
}

pub async fn remove_active_session(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let session = input::text(&body, "session_id");
    if session.is_empty() {
        return Err(laravel::abort_with(422, "شناسه نشست الزامی است."));
    }
    auth_api::revoke_session(auth.user.id, session).await?;
    done()
}

pub async fn logout(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, body.as_deref().and_then(input::token_in)).await?;
    if let Some(session) = auth.session_guid {
        auth_api::revoke_session(auth.user.id, &session).await?;
    }
    done()
}

// ── Money ──────────────────────────────────────────────────────────────────

pub async fn transfer_commission(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in(&body)).await?;
    let amount = input::number(&body, "transfer_amount").unwrap_or(0);
    commissions::transfer_to_wallet(auth.user.id, amount).await?;
    done()
}

/// The amounts the app suggests for a top-up, in tomans.
const SUGGESTED: [i64; 6] = [10_000, 50_000, 100_000, 200_000, 500_000, 1_000_000];

pub async fn wallet_options() -> laravel::Result<Json<Value>> {
    let mut options = Vec::new();
    for amount in SUGGESTED {
        let bonus = commerce::deposit_bonus(amount).await?;
        let total = amount + bonus;
        options.push(json!({
            "amount": amount,
            "bonus": bonus,
            "total": total,
            "formatted_amount": money(amount),
            "formatted_bonus": money(bonus),
            "formatted_total": money(total),
        }));
    }
    Ok(Json(json!({ "data": options })))
}

/// The latest top-ups, paid and cancelled.
pub async fn wallet_history(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let top_ups = Order::query()
        .join("order_extras", OrderExtra::order_id.eq(Order::id))
        .filter(Order::user_id.eq(auth.user.id) & OrderExtra::order_type.eq(9_i32))
        .filter(Order::status.is_in(["cancelled", "paid", "completed"]))
        .order_by(Order::id.desc())
        .limit(20)
        .get()
        .await?;
    let extras = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(top_ups.iter().map(|order| order.id)))
        .get()
        .await?;
    let shown: Vec<Value> = top_ups
        .iter()
        .filter_map(|order| {
            let extra = extras.iter().find(|extra| extra.order_id == order.id)?;
            let status = commerce::order_status_code(&order.status);
            Some(json!({
                "trade_no": extra.trade_no,
                "amount": order.amount,
                "formatted_amount": money(order.amount),
                "status": status,
                "status_text": if status == 3 { "پرداخت شده" } else { "لغو شده" },
                "created_at": calendar::date_and_time(order.created_at.as_second()),
                "paid_at": extra.paid_at.map(calendar::date_and_time),
            }))
        })
        .collect();
    Ok(Json(json!({ "data": shown })))
}

// ── Use ────────────────────────────────────────────────────────────────────

/// The traffic of the current month day by day, or of the last `days`.
pub async fn traffic_log(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let today = calendar::today();
    let since = match input::asked(&query, "days").parse::<i64>() {
        Ok(days) if days > 0 => today - days.min(90) * calendar::DAY,
        _ => calendar::month_start(today),
    };
    let days = statistics::days_since(auth.user.id, since).await?;
    Ok(Json(json!({ "data": days })))
}

/// How many devices were connected at once, day by day: the most, and what was usual.
pub async fn device_log(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let auth = auth_api::authenticate(&headers, input::token_in_query(&query)).await?;
    let days = input::asked(&query, "days").parse::<i64>().unwrap_or(30).clamp(1, 35);
    let since = calendar::today() - days * calendar::DAY;
    let days = StatUserDevice::query()
        .filter(StatUserDevice::user_id.eq(auth.user.id) & StatUserDevice::day.ge(since))
        .order_by(StatUserDevice::day.asc())
        .get()
        .await?;
    let shown: Vec<Value> = days
        .iter()
        .map(|day| {
            let usual = day.total_count as f64 / f64::from(day.samples.max(1));
            json!({
                "record_at": day.day,
                "peak": day.peak,
                "avg": (usual * 100.0).round() / 100.0,
            })
        })
        .collect();
    Ok(Json(json!({ "data": shown })))
}

// ── Without signing in ─────────────────────────────────────────────────────

/// Whose subscription a token is, for an app that only has the address of the subscription.
pub async fn email_by_token(axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let token = input::text(&body, "token");
    // An account of a PHP panel keeps its token of 32 digits; this panel's are twice as long.
    if !matches!(token.len(), 32 | 64) || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(laravel::abort_with(400, "توکن معتبر نیست."));
    }
    let user = match AccessKey::first_where(AccessKey::token.eq(token.to_ascii_lowercase())).await? {
        Some(key) => User::find(key.user_id).await?,
        None => None,
    }
    .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد."))?;
    if auth_api::ensure_profile(user.id).await?.banned {
        return Err(laravel::abort_with(403, "حساب کاربری مسدود شده است."));
    }
    Ok(Json(json!({
        "data": { "email": user.email, "masked_email": masked(&user.email) }
    })))
}

/// An address that only its owner recognises.
fn masked(email: &str) -> String {
    let Some((name, domain)) = email.split_once('@') else {
        return email.to_owned();
    };
    let mut masked = String::new();
    let mut letters = name.chars();
    if name.chars().count() <= 2 {
        masked.push_str(name);
    } else {
        masked.extend(letters.next());
    }
    masked.push_str("***");
    masked.extend(letters.next_back().filter(|_| name.chars().count() > 2));
    let _ = write!(masked, "@{domain}");
    masked
}

#[cfg(test)]
mod tests {
    use super::{avatar, masked};

    #[test]
    fn addresses_are_masked_as_in_php() {
        assert_eq!(masked("test@gmail.com"), "t***t@gmail.com");
        assert_eq!(masked("ab@gmail.com"), "ab***@gmail.com");
        assert_eq!(masked("nobody"), "nobody");
    }

    #[test]
    fn the_picture_is_the_one_of_the_address() {
        assert_eq!(
            avatar("normal@example.com"),
            "https://cravatar.cn/avatar/103542704026f03053a7ae25ad2bdc95?s=64&d=identicon"
        );
    }
}
