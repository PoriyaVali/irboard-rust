//! The administrator's user list and what its buttons do.

use crate::{
    models::{Administrator, Plan, Posting, ReservedPlan, Subscription, User, UserNetwork},
    services::{
        access,
        accounts::{self, Made, Search},
        auth_api, billing, calendar,
        delivery::{self, Lasts},
        filters::Filter,
        protocols::{val_to_bool as j_bool, val_to_i64 as j_i64, val_to_u64 as j_u64},
        user_removal,
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{
    db::{self, col},
    hash,
    model::{create, update},
    prelude::*,
    task,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Accounts made at once, as in PHP.
const MOST_MADE: u64 = 500;
const GIGABYTE: f64 = 1_073_741_824.0;

fn auth_of(query: &BTreeMap<String, String>) -> Option<&str> {
    query.get("auth_data").map(String::as_str)
}

fn auth_in(body: &Value) -> Option<&str> {
    body.get("auth_data").and_then(Value::as_str)
}

fn refused(message: &str) -> laravel::Error {
    laravel::abort_with(422, message)
}

/// A field that is there to be emptied.
fn cleared(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty() || text.trim().eq_ignore_ascii_case("null"),
        _ => false,
    }
}

/// The page of a list that is asked for, and its length: never less than ten rows, as in PHP.
pub fn paging(query: &BTreeMap<String, String>) -> (u64, u64) {
    let number = |names: [&str; 2]| {
        names
            .iter()
            .find_map(|name| query.get(*name)?.trim().parse::<u64>().ok())
    };
    (
        number(["current", "page"]).unwrap_or(1).max(1),
        number(["pageSize", "page_size"]).unwrap_or(10).max(10),
    )
}

pub async fn user_fetch(
    headers: HeaderMap,
    UrlQuery(query): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_of(&query)).await?;
    let text = |name: &str| query.get(name).map_or("", |value| value.trim());
    let found = Search::filtered(&Filter::of_query(&query))?
        .containing(text("search"))
        .sorted(text("sort"), text("sort_type").eq_ignore_ascii_case("asc"));
    let found = match text("status") {
        "banned" => found.only(col("user_profiles.banned").eq(true)),
        "staff" => found.only(col("user_profiles.is_staff").eq(true)),
        "admin" => found.only(col("administrators.id").is_not_null()),
        _ => found,
    };
    let (page, size) = paging(&query);
    let total = found.count().await?;
    let rows = accounts::rows(&found.page(page, size).await?).await?;
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn user_by_id(
    headers: HeaderMap,
    UrlQuery(query): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_of(&query)).await?;
    let id = query
        .get("id")
        .and_then(|id| id.trim().parse::<u64>().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| refused("پارامتر نادرست است"))?;
    let not_found = || laravel::abort_with(404, "کاربر یافت نشد");
    let mut account = accounts::find(id).await?.ok_or_else(not_found)?;
    if account.token.is_none() {
        auth_api::ensure_access_key(id).await?;
        account = accounts::find(id).await?.ok_or_else(not_found)?;
    }
    let mut data = accounts::rows(std::slice::from_ref(&account))
        .await?
        .pop()
        .ok_or_else(not_found)?;
    let inviter = match account.invite_user_id {
        Some(inviter) => User::find(inviter as u64).await?,
        None => None,
    };
    data["invite_user"] = json!(inviter.map(|inviter| json!({ "id": inviter.id, "email": inviter.email })));
    data["reserved_plans"] = json!(waiting_plans(id).await?);
    data["networks"] = json!(networks(id).await?);
    Ok(Json(json!({ "data": data })))
}

/// The packages that wait for the present one to end, in the order they will begin.
async fn waiting_plans(user_id: u64) -> laravel::Result<Vec<Value>> {
    let names: BTreeMap<i64, String> = db::table("plans")
        .select(["id", "name"])
        .get::<(i64, String)>()
        .await?
        .into_iter()
        .collect();
    let waiting = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id) & ReservedPlan::status.eq(0))
        .order_by(ReservedPlan::created_at.asc())
        .order_by(ReservedPlan::id.asc())
        .get()
        .await?;
    Ok(waiting
        .iter()
        .map(|plan| {
            json!({
                "id": plan.id,
                "user_id": plan.user_id,
                "order_id": plan.order_id,
                "plan_id": plan.plan_id,
                "period": plan.period,
                "status": plan.status,
                "activated_at": plan.activated_at,
                "created_at": plan.created_at.as_second(),
                "updated_at": plan.updated_at.as_second(),
                "plan": names.get(&plan.plan_id).map(|name| json!({ "id": plan.plan_id, "name": name })),
            })
        })
        .collect())
}

/// The network each of the account's devices is on, the one heard from last first.
async fn networks(user_id: u64) -> laravel::Result<Vec<Value>> {
    let filled = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let rows = UserNetwork::query()
        .filter(UserNetwork::user_id.eq(user_id))
        .order_by(UserNetwork::seen_at.desc())
        .get()
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "device": row.device_hash,
                "transport": row.transport,
                "operator": filled(&row.operator),
                "mccmnc": filled(&row.mnc),
                "asn": row.asn.parse::<u64>().ok(),
                "name": filled(&row.network_name),
                "changed_at": row.created_at.as_second(),
                "seen_at": row.seen_at,
            })
        })
        .collect())
}

pub async fn user_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let id = body.get("id").and_then(j_u64).unwrap_or(0);
    // Hashing takes long; nobody has to wait for the database meanwhile.
    let password = match body
        .get("password")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    {
        Some(short) if short.chars().count() < 8 => return Err(refused("رمز عبور باید حداقل ۸ کاراکتر باشد")),
        Some(password) => Some(hash::make(password).await?),
        None => None,
    };
    // Either all of the form is saved or nothing.
    Box::pin(db::transaction(async |_| {
        let mut user = User::find(id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد"))?;
        let mut sign_out = false;
        if let Some(name) = body
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty() && name.chars().count() <= 80)
        {
            update!(user { name }).await?;
        }
        if let Some(email) = body.get("email") {
            let email = email.as_str().unwrap_or_default().trim().to_ascii_lowercase();
            if !is_address(&email) {
                return Err(refused("ایمیل دارای فرمت نادرست است"));
            }
            if email != user.email {
                if User::first_where(User::email.eq(&email)).await?.is_some() {
                    return Err(refused("این ایمیل قبلاً ثبت شده است."));
                }
                update!(user { email: &email }).await?;
                sign_out = true;
            }
        }
        if let Some(password) = &password {
            update!(user { password }).await?;
            sign_out = true;
        }
        sign_out |= edit_profile(admin.user.id, id, &body).await?;
        edit_wallet(admin.user.id, id, &body).await?;
        sign_out |= edit_administrator(admin.user.id, id, &body).await?;
        edit_subscription(id, &body).await?;
        if sign_out {
            auth_api::revoke_all_sessions(id).await?;
        }
        Ok(())
    }))
    .await?;
    Ok(Json(json!({ "data": true })))
}

fn is_address(email: &str) -> bool {
    email.len() <= 254
        && !email.contains(|c: char| c.is_whitespace() || c.is_control())
        && email
            .rsplit_once('@')
            .is_some_and(|(name, domain)| !name.is_empty() && !name.contains('@') && !domain.is_empty())
}

/// Returns whether the account has to sign in again.
async fn edit_profile(admin_id: u64, id: u64, body: &Value) -> laravel::Result<bool> {
    let mut profile = auth_api::ensure_profile(id).await?;
    let banned = body.get("banned").and_then(j_bool).unwrap_or(profile.banned);
    if id == admin_id && banned {
        return Err(refused("نمی‌توانید حساب خودتان را مسدود کنید."));
    }
    let is_staff = body.get("is_staff").and_then(j_bool).unwrap_or(profile.is_staff);
    let sign_out = banned != profile.banned || is_staff != profile.is_staff;
    // A limit is a whole number, and an empty field is no limit.
    let limit = |field: &str, now: i32, message: &str| match body.get(field) {
        None => Ok(now),
        Some(value) if cleared(value) => Ok(0),
        Some(value) => j_i64(value)
            .map(|limit| limit.clamp(0, i64::from(i32::MAX)) as i32)
            .ok_or_else(|| refused(message)),
    };
    let device_limit = limit(
        "device_limit",
        profile.device_limit,
        "محدودیت تعداد دستگاه دارای فرمت نادرست است",
    )?;
    let speed_limit = limit("speed_limit", profile.speed_limit, "محدودیت سرعت دارای فرمت نادرست است")?;
    let percent = |value: &Value, message: &str| {
        j_i64(value)
            .filter(|percent| (0..=100).contains(percent))
            .map(|percent| percent as i32)
            .ok_or_else(|| refused(message))
    };
    let discount = match body.get("discount") {
        None => profile.discount,
        Some(value) if cleared(value) => 0,
        Some(value) => percent(value, "درصد تخفیف اختصاصی باید بین ۰ و ۱۰۰ باشد")?,
    };
    let commission_rate = match body.get("commission_rate") {
        None => profile.commission_rate,
        Some(value) if cleared(value) => None,
        Some(value) => Some(percent(value, "درصد پورسانت معرفی باید بین ۰ و ۱۰۰ باشد")?),
    };
    let commission_type = match body.get("commission_type") {
        Some(value) => j_i64(value).map(|kind| kind.clamp(0, 2) as i32),
        None => profile.commission_type,
    };
    let commission_balance = body
        .get("commission_balance")
        .and_then(j_i64)
        .unwrap_or(profile.commission_balance);
    let myself = id as i64;
    let invite_user_id = match (body.get("invite_user_id"), body.get("invite_user_email")) {
        // The page sends the number it was given beside the address somebody may have typed.
        (_, Some(email)) if !cleared(email) => {
            let email = email.as_str().unwrap_or_default().trim().to_ascii_lowercase();
            // An address nobody has leaves the inviter as it was.
            User::first_where(User::email.eq(&email))
                .await?
                .map(|inviter| inviter.id as i64)
                .filter(|inviter| *inviter != myself)
                .or(profile.invite_user_id)
        }
        (_, Some(_)) => None,
        (Some(inviter), None) if cleared(inviter) => None,
        (Some(inviter), None) => j_i64(inviter).filter(|inviter| *inviter > 0 && *inviter != myself),
        (None, None) => profile.invite_user_id,
    };
    let telegram_id = match body.get("telegram_id") {
        Some(value) if cleared(value) => None,
        Some(value) => j_i64(value),
        None => profile.telegram_id,
    };
    let remarks = match body.get("remarks") {
        Some(value) => value.as_str().unwrap_or_default().to_owned(),
        None => profile.remarks.clone(),
    };
    // A plan brings its own group; this is for an edit of the group alone.
    let group_id = match (body.get("group_id"), body.get("plan_id")) {
        (Some(value), None) if cleared(value) => None,
        (Some(value), None) => j_i64(value),
        _ => profile.group_id,
    };
    update!(profile {
        banned,
        is_staff,
        discount,
        device_limit,
        speed_limit,
        commission_balance,
        commission_rate,
        commission_type,
        invite_user_id,
        telegram_id,
        remarks: &remarks,
        group_id,
    })
    .await?;
    Ok(sign_out)
}

/// `credit_amount` is added to the wallet; `balance` is what it should hold afterwards.
async fn edit_wallet(admin_id: u64, id: u64, body: &Value) -> laravel::Result<()> {
    let (kind, amount) = if let Some(credit) = body.get("credit_amount").and_then(j_i64).filter(|credit| *credit != 0) {
        ("admin_credit", credit)
    } else if let Some(balance) = body.get("balance").and_then(j_i64) {
        ("admin_balance", balance - billing::balance(id).await?)
    } else {
        return Ok(());
    };
    if amount != 0 {
        create!(Posting {
            user_id: id,
            amount,
            reference: &format!("{kind}:{admin_id}:{id}:{}", Uuid::new_v4().simple()),
        })
        .await?;
    }
    Ok(())
}

/// Returns whether the account has to sign in again.
async fn edit_administrator(admin_id: u64, id: u64, body: &Value) -> laravel::Result<bool> {
    let Some(wanted) = body.get("is_admin").and_then(j_bool) else {
        return Ok(false);
    };
    if wanted == Administrator::check(id).await? {
        return Ok(false);
    }
    if wanted {
        create!(Administrator { user_id: id }).await?;
    } else if id == admin_id {
        return Err(refused("نمی‌توانید دسترسی مدیریت خودتان را بردارید."));
    } else {
        Administrator::query()
            .filter(Administrator::user_id.eq(id))
            .delete()
            .await?;
    }
    Ok(true)
}

/// The part of the form that is about the subscription. Only what the form names is changed: an edit
/// without an end date leaves the one there is.
async fn edit_subscription(id: u64, body: &Value) -> laravel::Result<()> {
    let sub = Subscription::first_where(Subscription::user_id.eq(id)).await?;
    let plan = match body.get("plan_id") {
        Some(value) if cleared(value) || j_u64(value) == Some(0) => {
            Subscription::query()
                .filter(Subscription::user_id.eq(id))
                .delete()
                .await?;
            let mut profile = auth_api::ensure_profile(id).await?;
            update!(profile { group_id: None::<i64> }).await?;
            return Ok(());
        }
        Some(value) => {
            let plan_id = j_u64(value).ok_or_else(|| refused("پلن اشتراک دارای فرمت نادرست است."))?;
            Some(plan_of(plan_id).await?)
        }
        None => None,
    };
    let quota_bytes = body.get("transfer_enable").and_then(j_i64).filter(|&quota| quota >= 0);
    let expires = match body.get("expired_at") {
        Some(value) if cleared(value) => Some(0),
        Some(value) => j_i64(value).map(|at| at.max(0)),
        None => None,
    };
    let mut sub = match (sub, plan) {
        (Some(mut sub), plan) => {
            if let Some(plan) = plan {
                delivery::switch_plan(&mut sub, plan.id).await?;
            }
            if let Some(expires) = expires.filter(|expires| *expires != sub.expires) {
                delivery::set_expiry(&mut sub, expires).await?;
            }
            sub
        }
        (None, Some(plan)) => {
            let lasts = expires.map_or(Lasts::Months(plan.months), Lasts::Until);
            delivery::hand_out(id, &plan, lasts, quota_bytes).await?
        }
        (None, None) => return Ok(()),
    };
    let uploaded = body.get("u").and_then(j_i64).unwrap_or(sub.uploaded).max(0);
    let downloaded = body
        .get("d")
        .and_then(j_i64)
        .unwrap_or(sub.used_bytes - sub.uploaded)
        .max(0);
    let quota_bytes = quota_bytes.unwrap_or(sub.quota_bytes);
    update!(sub {
        quota_bytes,
        uploaded,
        used_bytes: uploaded + downloaded,
    })
    .await?;
    Ok(())
}

async fn plan_of(id: u64) -> laravel::Result<Plan> {
    Plan::find(id)
        .await?
        .ok_or_else(|| laravel::abort_with(404, "پلن اشتراک یافت نشد."))
}

/// One account with the address the form spells out, or many with addresses made up here, which are
/// in the file this answers with. As the form says, the password of an account that is given none is
/// its address.
pub async fn user_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Response> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let text = |field: &str| {
        body.get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let suffix = text("email_suffix")
        .map(|suffix| suffix.trim_start_matches('@').to_ascii_lowercase())
        .ok_or_else(|| refused("دامنهٔ ایمیل الزامی است"))?;
    let plan = match body.get("plan_id").filter(|value| !cleared(value)) {
        Some(value) => match j_u64(value).ok_or_else(|| refused("پلن اشتراک دارای فرمت نادرست است."))?
        {
            0 => None,
            id => Some(plan_of(id).await?),
        },
        None => None,
    };
    // Without an end date the account never ends, as the form says.
    let expires = match body.get("expired_at").filter(|value| !cleared(value)) {
        Some(value) => j_i64(value)
            .map(|at| at.max(0))
            .ok_or_else(|| refused("زمان انقضا دارای فرمت نادرست است"))?,
        None => 0,
    };
    let quota_bytes = match body.get("transfer_enable").filter(|value| !cleared(value)) {
        Some(value) => {
            let gigabytes = value
                .as_f64()
                .or_else(|| value.as_str()?.trim().parse().ok())
                .filter(|gigabytes| (0.0..=1e9).contains(gigabytes))
                .ok_or_else(|| refused("ترافیک دارای فرمت نادرست است"))?;
            Some((gigabytes * GIGABYTE).round() as i64)
        }
        None => None,
    };
    let terms = Terms {
        plan,
        expires,
        quota_bytes,
        password: text("password").map(ToOwned::to_owned),
    };
    if let Some(prefix) = text("email_prefix") {
        let email = format!("{}@{suffix}", prefix.to_ascii_lowercase());
        if !is_address(&email) {
            return Err(refused("ایمیل دارای فرمت نادرست است"));
        }
        if User::first_where(User::email.eq(&email)).await?.is_some() {
            return Err(refused("این ایمیل از قبل در سیستم وجود دارد"));
        }
        terms.make(vec![email]).await?;
        return Ok(Json(json!({ "data": true })).into_response());
    }
    let count = body
        .get("generate_count")
        .filter(|value| !cleared(value))
        .ok_or_else(|| refused("نام حساب یا تعداد تولید را وارد کنید"))?;
    let count = j_u64(count).ok_or_else(|| refused("تعداد تولید باید عددی باشد"))?;
    if !(1..=MOST_MADE).contains(&count) {
        return Err(refused("تعداد تولید باید بین ۱ و ۵۰۰ باشد"));
    }
    let mut emails = std::collections::BTreeSet::new();
    while emails.len() < count as usize {
        let email = format!("{}@{suffix}", letters(6));
        if !is_address(&email) {
            return Err(refused("دامنهٔ ایمیل دارای فرمت نادرست است"));
        }
        if User::first_where(User::email.eq(&email)).await?.is_none() {
            emails.insert(email);
        }
    }
    let made = terms.make(emails.into_iter().collect()).await?;
    Ok(csv_file(accounts::csv_of_made(&made).await?, "accounts.csv"))
}

pub(super) fn csv_file(text: String, name: &str) -> Response {
    Response::new(text)
        .with_header("Content-Type", "text/csv; charset=utf-8")
        .with_header("Content-Disposition", format!("attachment; filename=\"{name}\""))
        .into_response()
}

/// Random letters and digits without those that look alike.
fn letters(count: usize) -> String {
    const LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut text = String::with_capacity(count);
    while text.len() < count {
        let random = Uuid::new_v4();
        // The version and the variant of a UUID are not random.
        let bytes = random.as_bytes();
        let random = bytes.iter().enumerate().filter(|(at, _)| !matches!(at, 6 | 8));
        text.extend(
            random
                .take(count - text.len())
                .map(|(_, byte)| LETTERS[usize::from(*byte) % LETTERS.len()] as char),
        );
    }
    text
}

/// What new accounts get.
struct Terms {
    plan: Option<Plan>,
    /// 0 is never.
    expires: i64,
    quota_bytes: Option<i64>,
    password: Option<String>,
}

impl Terms {
    /// Make all of them or none.
    async fn make(&self, emails: Vec<String>) -> laravel::Result<Vec<Made>> {
        // One password for all is one hash; otherwise it is one for each, on every core there is.
        let shared = match &self.password {
            Some(password) => Some((password.clone(), hash::make(password).await?)),
            None => None,
        };
        let wanted = task::map(emails, 8, async |email| {
            let (password, hashed) = match &shared {
                Some(shared) => shared.clone(),
                None => (email.clone(), hash::make(&email).await?),
            };
            Ok::<_, laravel::Error>((email, password, hashed))
        })
        .await?;
        Box::pin(db::transaction(async |_| {
            let mut made = Vec::with_capacity(wanted.len());
            for (email, password, hashed) in &wanted {
                let user = create!(User {
                    name: email.split('@').next().unwrap_or_default(),
                    email,
                    password: hashed,
                })
                .await?;
                auth_api::ensure_profile(user.id).await?;
                let key = auth_api::ensure_access_key(user.id).await?;
                if let Some(plan) = &self.plan {
                    delivery::hand_out(user.id, plan, Lasts::Until(self.expires), self.quota_bytes).await?;
                }
                made.push(Made {
                    email: email.clone(),
                    password: password.clone(),
                    expired_at: (self.expires > 0).then_some(self.expires),
                    created_at: user.created_at.as_second(),
                    key,
                });
            }
            Ok(made)
        }))
        .await
    }
}

/// Block or release one account by its number, or block all that the page's filter leaves.
pub async fn user_ban(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    if body.get("filter").is_some() || body.get("id").is_none() {
        let filters = Filter::of_body(&body)?;
        if filters.is_empty() {
            return Err(refused("برای مسدودسازی گروهی باید حداقل یک فیلتر مشخص شود"));
        }
        let count = Search::filtered(&filters)?.block().await?;
        tracing::warn!(target: "irboard::security", admin_id = admin.user.id, count, "accounts blocked by filter");
        return Ok(Json(json!({ "data": true, "count": count })));
    }
    let id = body.get("id").and_then(j_u64).unwrap_or(0);
    if id == admin.user.id {
        return Err(refused("نمی‌توانید حساب خودتان را مسدود کنید."));
    }
    User::find_or_fail(id).await?;
    let mut profile = auth_api::ensure_profile(id).await?;
    let banned = body.get("banned").and_then(j_bool).unwrap_or(!profile.banned);
    update!(profile { banned }).await?;
    if banned {
        auth_api::revoke_all_sessions(id).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn user_delete(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let id = body.get("id").and_then(j_u64).unwrap_or(0);
    user_removal::delete_user(admin.user.id, id).await?;
    Ok(Json(json!({ "data": true })))
}

/// Delete all that the page's filter leaves, administrators excepted.
pub async fn user_bulk_delete(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let filters = Filter::of_body(&body)?;
    if filters.is_empty() {
        return Err(refused("برای حذف گروهی، حداقل یک فیلتر معتبر الزامی است."));
    }
    let found = Search::filtered(&filters)?.without_administrators().ids().await?;
    let deleted = user_removal::delete_users(admin.user.id, &found).await?;
    Ok(Json(json!({ "data": deleted })))
}

pub async fn user_reset_secret(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let id = body.get("id").and_then(j_u64).unwrap_or(0);
    User::find_or_fail(id).await?;
    access::issue(id, true).await?;
    Ok(Json(json!({ "data": true })))
}

/// The accounts the page's filter leaves, or all of them, as a file for a spreadsheet.
pub async fn user_dump_csv(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Response> {
    let body = body.map_or(Value::Null, |axum::Json(body)| body);
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let found = Search::filtered(&Filter::of_body(&body)?)?.sorted("id", true);
    let name = format!(
        "users-{}.csv",
        calendar::date_time(laravel::now().timestamp().as_second()).replace([' ', ':'], "-")
    );
    Ok(csv_file(accounts::csv(&found.get().await?).await?, &name))
}

/// Write to one address, or to everybody the page's filter leaves: without a filter that is all.
pub async fn user_send_mail(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let (subject, content) = letter(&body)?;
    if body.get("filter").is_some() {
        let emails = Search::filtered(&Filter::of_body(&body)?)?.emails().await?;
        let count = emails.len();
        auth_api::queue_letters(emails, subject, content)?;
        return Ok(Json(json!({ "data": true, "count": count })));
    }
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .ok_or_else(|| refused("ایمیل الزامی است."))?;
    auth_api::queue_plain_mail(email, subject, content, "notify").await?;
    Ok(Json(json!({ "data": true })))
}

/// The subject and the text of a letter to customers.
pub fn letter(body: &Value) -> laravel::Result<(&str, &str)> {
    let text = |field: &str, message: &str| {
        body.get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| refused(message))
    };
    Ok((
        text("subject", "موضوع نمی‌تواند خالی باشد")?,
        text("content", "محتوای ارسال نمی‌تواند خالی باشد")?,
    ))
}

/// Take a package out of an account's queue. One that has begun is the account's present plan, and
/// its record stays as it is.
pub async fn user_delete_reserved(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, auth_in(&body)).await?;
    let id = body
        .get("id")
        .and_then(j_u64)
        .ok_or_else(|| refused("پارامتر نامعتبر"))?;
    db::transaction(async |_| {
        let mut plan = ReservedPlan::find(id)
            .await?
            .ok_or_else(|| laravel::abort_with(404, "بسته رزرو یافت نشد"))?;
        if plan.status != 0 {
            return Err(refused("این بسته رزرو قبلاً فعال یا لغو شده است"));
        }
        update!(plan { status: 2_i32 }).await?;
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}
