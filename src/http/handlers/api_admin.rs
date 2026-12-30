use crate::models::{
    Administrator, AgentItem, AgentSource, AppBanner, AppCatalogItem, BotChannel, BotText, CardPayment, Coupon,
    DailyStat, DeviceBan, Giftcard, KnowledgeArticle, LoyaltyLog, MusicSection, MusicSectionTrack, MusicTrack, Node,
    NodeExtra, Notice, Order, OrderExtra, Payment, Plan, PlanExtra, Posting, Product, ProductDelivery, ProductItem,
    ReservedPlan, ServerGroup, ServerRoute, Subscription, Ticket, TicketMessage, TunnelMap, User, UserGroup,
    UserGroupUsage, UserNetwork, UserProfile,
};
use crate::services::{
    access, auth_api, billing, commerce, content, device, logging, media_meta, platform, protocols, settings,
};
use axum::{
    extract::{Path as UrlPath, Query as UrlQuery},
    http::HeaderMap,
};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    cache, hash,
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

fn b_auth(b: &Value) -> Option<&str> {
    b.get("auth_data").and_then(Value::as_str)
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

/// Parse Umi/PHP `filter[i][key]`, `filter[i][condition]`, `filter[i][value]` query parameters.
fn parse_query_filters(q: &BTreeMap<String, String>) -> Vec<(String, String, String)> {
    let mut by_idx: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
    for (k, v) in q {
        let Some(rest) = k.strip_prefix("filter[") else {
            continue;
        };
        let Some((idx_s, field_rest)) = rest.split_once("][") else {
            continue;
        };
        let Ok(idx) = idx_s.parse::<usize>() else {
            continue;
        };
        let field = field_rest.trim_end_matches(']');
        let entry = by_idx
            .entry(idx)
            .or_insert_with(|| (String::new(), "=".to_owned(), String::new()));
        match field {
            "key" => entry.0 = v.trim().to_owned(),
            "condition" => entry.1 = v.trim().to_owned(),
            "value" => entry.2 = v.trim().to_owned(),
            _ => {}
        }
    }
    by_idx.into_values().filter(|(k, _, _)| !k.is_empty()).collect()
}

// ── Config, Exchange Rate, Bot Settings & SmartBot ─────────────────────────

pub async fn config_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(
        json!({ "data": settings::admin_config(q.get("key").map(String::as_str)).await? }),
    ))
}

pub async fn config_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(obj) = body.as_object() {
        settings::save_bulk(obj).await?;
    }
    auth_api::record_audit(
        Some(admin.user.id),
        "POST",
        "/admin/config/save",
        &auth_api::client_ip(&headers),
        200,
        "config updated",
    )
    .await;
    Ok(Json(json!({ "data": true })))
}

pub async fn bot_setting_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let m = settings::all_map().await?;
    let pick = |k: &str, d: &str| m.get(k).cloned().unwrap_or_else(|| d.to_owned());
    Ok(Json(json!({
        "data": {
            "bot_enabled": pick("bot_enabled", &pick("telegram_bot_enable", "0")),
            "telegram_bot_enable": pick("telegram_bot_enable", "0"),
            "telegram_bot_token": pick("telegram_bot_token", ""),
            "telegram_bot_username": pick("telegram_bot_username", ""),
            "payment_proxy_enable": pick("payment_proxy_enable", "0"),
            "payment_proxy_url": pick("payment_proxy_url", ""),
            "payment_proxy_secret": pick("payment_proxy_secret", ""),
            "mirror_secret": pick("mirror_secret", ""),
            "test_duration": pick("test_duration", "24"),
            "test_limit": pick("test_limit", "1"),
            "test_volume": pick("test_volume", "1"),
            "usd_pricing_enabled": pick("usd_pricing_enabled", "0"),
        }
    })))
}

pub async fn bot_setting_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(obj) = body.as_object() {
        settings::save_bulk(obj).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn config_email_templates(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": ["default", "classic"] })))
}

pub async fn config_theme_templates(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": ["default", "irboard"] })))
}

pub async fn config_test_mail(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    let target = body
        .as_ref()
        .and_then(|b| b.get("email").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&admin.user.email);
    let subject = "آزمایش ایمیل ایربورد";
    let res = auth_api::send_plain_mail(target, subject, "تنظیمات ایمیل با موفقیت کار می‌کند.", "notify").await;
    let err = res.as_ref().err().map(ToString::to_string);
    Ok(Json(json!({
        "data": res.is_ok(),
        "log": {
            "email": target,
            "subject": subject,
            "template_name": "notify",
            "error": err,
        }
    })))
}

pub async fn config_set_telegram_webhook(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let token = body
        .get("telegram_bot_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(settings::get("telegram_bot_token").await?)
        .ok_or_else(|| laravel::abort_with(422, "توکن ربات تلگرام الزامی است."))?;
    settings::set("telegram_bot_token", &token).await?;
    let base = settings::get_or("app_url", &laravel::config().app.url).await?;
    let hook = format!(
        "{}/api/v1/guest/telegram/webhook?access_token={}",
        base.trim_end_matches('/'),
        access::hash(&token)
    );
    let url = format!("https://api.telegram.org/bot{token}/setWebhook");
    let (ok, status_code) = match laravel::http::client::post(&url)
        .json(json!({ "url": hook }))
        .accept_json()
        .await
    {
        Ok(resp) => {
            let code = resp.status().as_u16();
            let success = resp.successful();
            if !success {
                tracing::warn!(target: "irboard::telegram", status = code, "setWebhook returned non-2xx");
            }
            (success, code)
        }
        Err(err) => {
            tracing::warn!(target: "irboard::telegram", error = %err, "setWebhook request failed");
            (false, 0)
        }
    };
    Ok(Json(json!({ "data": ok, "webhook_url": hook, "status": status_code })))
}

pub async fn exchange_rate_current(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({
        "data": {
            "rate": settings::current_exchange_rate().await?,
            "updated_at": settings::get_i64("exchange_rate_updated_at", 0).await?,
            "usd_pricing_enabled": settings::get_bool("usd_pricing_enabled", false).await?,
        }
    })))
}

pub async fn exchange_rate_refresh(
    headers: HeaderMap,
    body: Option<axum::Json<Value>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    let override_rate = body.as_ref().and_then(|b| b.get("rate").and_then(Value::as_i64));
    let rate = settings::refresh_exchange_rate(override_rate).await?;
    let synced = settings::sync_plan_usd_prices().await?;
    Ok(Json(json!({ "data": { "rate": rate, "synced_plans": synced } })))
}

pub async fn smartbot_get(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let texts = BotText::query().order_by(BotText::platform.asc()).get().await?;
    Ok(Json(json!({
        "data": {
            "texts": texts,
            "send_credentials": settings::get_bool("smartbot_send_credentials", true).await?,
            "notify_all_admins": settings::get_bool("notify_all_admins", false).await?,
            "backup_all_admins": settings::get_bool("backup_all_admins", false).await?,
        }
    })))
}

pub async fn smartbot_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    for key in ["send_credentials", "notify_all_admins", "backup_all_admins"] {
        if let Some(v) = body.get(key) {
            let db_key = if key == "send_credentials" {
                "smartbot_send_credentials"
            } else {
                key
            };
            let b = v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0);
            settings::set(db_key, if b { "1" } else { "0" }).await?;
        }
    }
    if let Some(arr) = body.get("texts").and_then(Value::as_array) {
        for item in arr {
            let Some(platform) = item
                .get("platform")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            let text_body = item.get("body").and_then(Value::as_str).unwrap_or("");
            let image_url = item.get("image_url").and_then(Value::as_str).map(ToOwned::to_owned);
            let file_id = item.get("file_id").and_then(Value::as_str).map(ToOwned::to_owned);
            let download_url = item.get("download_url").and_then(Value::as_str).map(ToOwned::to_owned);
            if let Some(mut existing) = BotText::first_where(BotText::platform.eq(platform)).await? {
                update!(existing {
                    title,
                    body: text_body,
                    image_url,
                    file_id,
                    download_url,
                })
                .await?;
            } else {
                create!(BotText {
                    platform,
                    title,
                    body: text_body,
                    image_url,
                    file_id,
                    download_url,
                })
                .await?;
            }
        }
    }
    Ok(Json(json!({ "data": true })))
}

// ── Plans & Custom Plans ───────────────────────────────────────────────────

pub async fn plan_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let plans = Plan::query().order_by(Plan::id.asc()).get().await?;
    let extras: BTreeMap<u64, PlanExtra> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.plan_id, e))
        .collect();
    let mut out = Vec::new();
    for p in &plans {
        out.push(commerce::plan_to_api_json(p, extras.get(&p.id)).await);
    }
    Ok(Json(json!({ "data": out })))
}

pub async fn plan_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 80)
        .ok_or_else(|| laravel::abort_with(422, "نام پلن الزامی است."))?;
    let quota_gib = body
        .get("transfer_enable")
        .or_else(|| body.get("quota_gib"))
        .and_then(Value::as_i64)
        .unwrap_or(50)
        .clamp(1, 1_000_000);
    let months = body.get("months").and_then(Value::as_i64).unwrap_or(1) as i32;
    let month_price = body.get("month_price").and_then(Value::as_i64);
    let price = body
        .get("price")
        .and_then(Value::as_i64)
        .or(month_price)
        .unwrap_or(0)
        .max(0);
    let enabled = body
        .get("show")
        .or_else(|| body.get("enabled"))
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(1) != 0))
        .unwrap_or(true);
    let plan = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut p = Plan::find_or_fail(id).await?;
        update!(p {
            name,
            quota_gib,
            months,
            price,
            enabled,
        })
        .await?;
        p
    } else {
        create!(Plan {
            name,
            quota_gib,
            months,
            price,
            enabled,
        })
        .await?
    };
    let group_id = body.get("group_id").and_then(Value::as_i64);
    let content = body.get("content").and_then(Value::as_str).unwrap_or("");
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let capacity_limit = body.get("capacity_limit").and_then(Value::as_i64).map(|v| v as i32);
    let speed_limit = body.get("speed_limit").and_then(Value::as_i64).map(|v| v as i32);
    let device_limit = body.get("device_limit").and_then(Value::as_i64).map(|v| v as i32);
    let reset_method = body
        .get("reset_traffic_method")
        .and_then(Value::as_i64)
        .map(|v| v as i32);
    let renew = body.get("renew").and_then(j_bool).unwrap_or(true);
    let carry = body.get("carry_over_days").and_then(j_bool).unwrap_or(false);
    let qp = body.get("quarter_price").and_then(Value::as_i64);
    let hp = body.get("half_year_price").and_then(Value::as_i64);
    let yp = body.get("year_price").and_then(Value::as_i64);
    let typ = body.get("two_year_price").and_then(Value::as_i64);
    let thyp = body.get("three_year_price").and_then(Value::as_i64);
    let op = body.get("onetime_price").and_then(Value::as_i64);
    let rp = body.get("reset_price").and_then(Value::as_i64);
    let usd_json = body
        .get("usd_prices")
        .map(Value::to_string)
        .unwrap_or_else(|| "{}".into());

    if let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await? {
        update!(ex {
            group_id,
            content,
            sort,
            capacity_limit,
            speed_limit,
            device_limit,
            reset_traffic_method: reset_method,
            renew,
            show: enabled,
            carry_over_days: carry,
            month_price: month_price.or(Some(price)),
            quarter_price: qp,
            half_year_price: hp,
            year_price: yp,
            two_year_price: typ,
            three_year_price: thyp,
            onetime_price: op,
            reset_price: rp,
            usd_prices_json: &usd_json,
        })
        .await?;
    } else {
        create!(PlanExtra {
            plan_id: plan.id,
            group_id,
            content,
            sort,
            capacity_limit,
            speed_limit,
            device_limit,
            reset_traffic_method: reset_method,
            renew,
            show: enabled,
            carry_over_days: carry,
            month_price: month_price.or(Some(price)),
            quarter_price: qp,
            half_year_price: hp,
            year_price: yp,
            two_year_price: typ,
            three_year_price: thyp,
            onetime_price: op,
            reset_price: rp,
            usd_prices_json: &usd_json,
            last_exchange_rate: 0_i64,
            custom_key: None::<String>,
        })
        .await?;
    }
    Ok(Json(json!({ "data": plan.id })))
}

pub async fn plan_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut plan = Plan::find_or_fail(id).await?;
    if let Some(show) = body
        .get("show")
        .or_else(|| body.get("enabled"))
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
    {
        update!(plan { enabled: show }).await?;
        if let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(id)).await? {
            update!(ex { show }).await?;
        }
    }
    if let Some(renew) = body
        .get("renew")
        .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
        && let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(id)).await?
    {
        update!(ex { renew }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn plan_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut plan = Plan::find_or_fail(id).await?;
    update!(plan { enabled: false }).await?;
    if let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(id)).await? {
        update!(ex { show: false }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn plan_sort(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(ids) = body.get("plan_ids").and_then(Value::as_array) {
        for (idx, val) in ids.iter().enumerate() {
            if let Some(pid) = val.as_u64()
                && let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(pid)).await?
            {
                update!(ex { sort: idx as i32 }).await?;
            }
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn plan_custom_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::custom_plan_catalogue().await? })))
}

pub async fn plan_custom_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    for (src, dst) in [
        ("enabled", "custom_plan_enabled"),
        ("base_usd", "custom_plan_base_usd"),
        ("min_gb", "custom_plan_min_gb"),
        ("max_gb", "custom_plan_max_gb"),
        ("min_days", "custom_plan_min_days"),
        ("max_days", "custom_plan_max_days"),
        ("group_id", "custom_plan_group_id"),
        ("device_limit", "custom_plan_device_limit"),
        ("speed_limit", "custom_plan_speed_limit"),
    ] {
        if let Some(v) = body.get(src) {
            let s = match v {
                Value::Bool(b) => if *b { "1" } else { "0" }.into(),
                Value::String(st) => st.clone(),
                other => other.to_string(),
            };
            settings::set(dst, s).await?;
        }
    }
    Ok(Json(json!({ "data": commerce::custom_plan_catalogue().await? })))
}

pub async fn plan_custom_preview(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let base_usd = body.get("base_usd").and_then(Value::as_f64).unwrap_or(1.5);
    let rate = settings::current_exchange_rate().await?;
    let samples = [(20, 30), (50, 30), (100, 30), (100, 90), (200, 180)];
    let rows: Vec<Value> = samples
        .into_iter()
        .map(|(gb, days)| {
            let usd = base_usd * commerce::custom_factor(gb, days);
            let toman = ((usd * rate as f64) / 1000.0).floor() as i64 * 1000;
            json!({ "volume_gb": gb, "duration_days": days, "usd": (usd * 100.0).round() / 100.0, "price": toman })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}

// ── Servers (ALL 25 Protocols), Groups, Routes & Tunnels ───────────────────

pub async fn server_protocols(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": protocols::protocol_catalog() })))
}

pub async fn server_get_nodes(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let nodes = protocols::load_full_nodes().await?;
    let data: Vec<Value> = nodes.iter().map(protocols::FullNode::to_admin_json).collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn server_sort(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(sorts) = body.get("sorts").and_then(Value::as_array) {
        for (idx, item) in sorts.iter().enumerate() {
            if let Some(id) = item.get("value").or_else(|| item.get("id")).and_then(Value::as_u64)
                && let Some(mut ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await?
            {
                update!(ex { sort: idx as i32 }).await?;
            }
        }
    } else if let Some(obj) = body.as_object() {
        // Support PHP format: { "vless": { "1": 0, "2": 1 }, ... }
        for (k, v) in obj {
            if k == "auth_data" {
                continue;
            }
            if let Some(map) = v.as_object() {
                for (id_str, order_val) in map {
                    if let (Ok(id), Some(sort)) = (id_str.parse::<u64>(), order_val.as_i64())
                        && let Some(mut ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await?
                    {
                        update!(ex { sort: sort as i32 }).await?;
                    }
                }
            }
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn server_proto_action(
    headers: HeaderMap,
    UrlPath((proto, action)): UrlPath<(String, String)>,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    match action.as_str() {
        "save" => {
            let saved = protocols::save_node(&proto, &body).await?;
            Ok(Json(json!({ "data": saved.to_admin_json() })))
        }
        "update" => {
            let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
            let mut node = Node::find_or_fail(id).await?;
            if let Some(show) = body
                .get("show")
                .or_else(|| body.get("enabled"))
                .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0))
            {
                update!(node { enabled: show }).await?;
                if let Some(mut ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await? {
                    update!(ex { show }).await?;
                }
            }
            Ok(Json(json!({ "data": true })))
        }
        "copy" => {
            let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
            let orig = Node::find_or_fail(id).await?;
            let orig_ex = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await?;
            let full = protocols::FullNode {
                node: orig,
                extra: orig_ex,
            };
            let mut clone_json = full.to_admin_json();
            if let Some(obj) = clone_json.as_object_mut() {
                obj.remove("id");
                obj.insert("name".into(), json!(format!("{} (کپی)", full.node.name)));
            }
            let copied = protocols::save_node(&proto, &clone_json).await?;
            Ok(Json(json!({ "data": copied.to_admin_json() })))
        }
        "drop" => {
            let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
            protocols::drop_node(id).await?;
            Ok(Json(json!({ "data": true })))
        }
        _ => Err(laravel::abort(404)),
    }
}

pub async fn server_group_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let groups = ServerGroup::query().order_by(ServerGroup::id.asc()).get().await?;
    Ok(Json(json!({ "data": groups })))
}

pub async fn server_group_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "نام گروه الزامی است."))?;
    let addon_enabled = body.get("addon_enabled").and_then(j_bool).unwrap_or(false);
    let price_per_gb = body.get("price_per_gb").and_then(Value::as_i64).unwrap_or(0).max(0);
    let addon_note = body.get("addon_note").and_then(Value::as_str).unwrap_or("");
    let group = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut g = ServerGroup::find_or_fail(id).await?;
        update!(g {
            name,
            addon_enabled,
            price_per_gb,
            addon_note,
        })
        .await?;
        g
    } else {
        create!(ServerGroup {
            name,
            addon_enabled,
            price_per_gb,
            addon_note,
        })
        .await?
    };
    Ok(Json(json!({ "data": group })))
}

pub async fn server_group_drop(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    protocols::drop_server_group(id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn server_route_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let routes = ServerRoute::query().order_by(ServerRoute::id.asc()).get().await?;
    Ok(Json(json!({ "data": routes })))
}

pub async fn server_route_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let remarks = body.get("remarks").and_then(Value::as_str).unwrap_or("قانون مسیریابی");
    let action = body.get("action").and_then(Value::as_str).unwrap_or("block");
    let match_rules = body.get("match").map(Value::to_string).unwrap_or_else(|| "[]".into());
    let action_value = body.get("action_value").and_then(Value::as_str).map(ToOwned::to_owned);
    let route = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut r = ServerRoute::find_or_fail(id).await?;
        update!(r {
            remarks,
            match_rules: &match_rules,
            action,
            action_value,
        })
        .await?;
        r
    } else {
        create!(ServerRoute {
            remarks,
            match_rules: &match_rules,
            action,
            action_value,
        })
        .await?
    };
    Ok(Json(json!({ "data": route })))
}

pub async fn server_route_drop(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    ServerRoute::query().filter(ServerRoute::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn tunnel_status(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let probe = q.get("probe").is_some_and(|v| v == "1" || v == "true");
    Ok(Json(json!({ "data": protocols::tunnel_status(probe).await? })))
}

pub async fn tunnel_register(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let direct = body.get("direct_host").and_then(Value::as_str).unwrap_or("");
    let tunnel = body.get("tunnel_ip").and_then(Value::as_str).unwrap_or("");
    protocols::register_tunnel(id, direct, tunnel).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn tunnel_toggle(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let enable = body.get("enable").or_else(|| body.get("on")).and_then(j_bool);
    let is_on = protocols::toggle_tunnel(id, enable).await?;
    Ok(Json(json!({ "data": { "id": id, "is_on": is_on } })))
}

pub async fn tunnel_unregister(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let force = body.get("force").and_then(j_bool).unwrap_or(false);
    if let Some(map) = TunnelMap::first_where(TunnelMap::node_id.eq(id)).await?
        && let Some(mut node) = Node::find(id).await?
        && node.host == map.tunnel_ip
    {
        if force {
            update!(node { host: &map.direct_host }).await?;
        } else {
            return Err(laravel::abort_with(
                400,
                "ابتدا تانل را به حالت مستقیم برگردانید یا force=true ارسال کنید.",
            ));
        }
    }
    TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

// ── Users, Staff Tree, Loyalty, Extra Groups, Group Pricing, Device Security ──

pub async fn load_balance_map() -> laravel::Result<BTreeMap<u64, i64>> {
    let mut map: BTreeMap<u64, i64> = BTreeMap::new();
    let postings = Posting::query().get().await?;
    for p in postings {
        *map.entry(p.user_id).or_default() += p.amount;
    }
    Ok(map)
}

pub async fn user_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let search = q.get("search").map(|s| s.trim().to_ascii_lowercase());
    let filter_status = q.get("status").map(|s| s.trim().to_ascii_lowercase());
    let users = User::query().order_by(User::id.desc()).get().await?;
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();
    let subs: BTreeMap<u64, Subscription> = Subscription::query()
        .get()
        .await?
        .into_iter()
        .map(|s| (s.user_id, s))
        .collect();
    let plans: BTreeMap<u64, String> = Plan::query().get().await?.into_iter().map(|p| (p.id, p.name)).collect();
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let balances = load_balance_map().await?;
    let query_filters = parse_query_filters(&q);
    let mut rows = Vec::new();
    for u in users {
        if let Some(ref s) = search
            && !s.is_empty()
            && !u.email.to_ascii_lowercase().contains(s)
            && !u.name.to_ascii_lowercase().contains(s)
            && !u.id.to_string().contains(s)
        {
            continue;
        }
        let p = profiles.get(&u.id);
        let is_admin = admins.contains(&u.id);
        let is_staff = p.map(|x| x.is_staff).unwrap_or(false);
        let banned = p.map(|x| x.banned).unwrap_or(false);
        if let Some(ref st) = filter_status {
            match st.as_str() {
                "banned" if !banned => continue,
                "staff" if !is_staff => continue,
                "admin" if !is_admin => continue,
                _ => {}
            }
        }
        let sub = subs.get(&u.id);
        let bal = *balances.get(&u.id).unwrap_or(&0);
        if !query_filters.is_empty() {
            let mut ok_all = true;
            for (fk, fc, fv) in &query_filters {
                let fv_i64 = fv.parse::<i64>().ok();
                let matches = match fk.as_str() {
                    "id" => fv_i64.is_some_and(|n| cmp_i64(u.id as i64, fc, n)),
                    "email" => cmp_str(&u.email, fc, fv),
                    "remarks" => cmp_str(p.map(|x| x.remarks.as_str()).unwrap_or(""), fc, fv),
                    "banned" => fv_i64.is_some_and(|n| cmp_i64(i64::from(banned), fc, n)),
                    "is_admin" => fv_i64.is_some_and(|n| cmp_i64(i64::from(is_admin), fc, n)),
                    "is_staff" => fv_i64.is_some_and(|n| cmp_i64(i64::from(is_staff), fc, n)),
                    "plan_id" => fv_i64.is_some_and(|n| cmp_i64(sub.map(|s| s.plan_id as i64).unwrap_or(0), fc, n)),
                    "balance" => fv_i64.is_some_and(|n| cmp_i64(bal, fc, n)),
                    "expired_at" => fv_i64.is_some_and(|n| cmp_i64(sub.map(|s| s.expires).unwrap_or(0), fc, n)),
                    "invite_user_id" => {
                        fv_i64.is_some_and(|n| cmp_i64(p.and_then(|x| x.invite_user_id).unwrap_or(0), fc, n))
                    }
                    "telegram_id" => fv_i64.is_some_and(|n| cmp_i64(p.and_then(|x| x.telegram_id).unwrap_or(0), fc, n)),
                    _ => true,
                };
                if !matches {
                    ok_all = false;
                    break;
                }
            }
            if !ok_all {
                continue;
            }
        }
        let plan_name = sub.and_then(|s| plans.get(&s.plan_id)).cloned();
        rows.push(json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": bal,
            "commission_balance": p.map(|x| x.commission_balance).unwrap_or(0),
            "is_admin": is_admin,
            "is_staff": is_staff,
            "banned": banned,
            "discount": p.map(|x| x.discount).unwrap_or(0),
            "device_limit": p.map(|x| x.device_limit).unwrap_or(0),
            "speed_limit": p.map(|x| x.speed_limit).unwrap_or(0),
            "remarks": p.map(|x| x.remarks.as_str()).unwrap_or(""),
            "loyalty_points": p.map(|x| x.loyalty_points).unwrap_or(0),
            "device_count": p.map(|x| x.device_count).unwrap_or(0),
            "plan_id": sub.map(|s| s.plan_id),
            "plan_name": plan_name,
            "expired_at": sub.map(|s| s.expires),
            "u": sub.map(|s| s.uploaded).unwrap_or(0),
            "d": sub.map(|s| (s.used_bytes - s.uploaded).max(0)).unwrap_or(0),
            "transfer_enable": sub.map(|s| s.quota_bytes).unwrap_or(0),
            "created_at": u.created_at.as_second(),
        }));
    }
    let total = rows.len();
    let current = q
        .get("current")
        .or_else(|| q.get("page"))
        .and_then(|s| s.parse::<usize>().ok());
    let page_size = q
        .get("pageSize")
        .or_else(|| q.get("page_size"))
        .and_then(|s| s.parse::<usize>().ok());
    let data = if let (Some(c), Some(ps)) = (current, page_size) {
        let size = ps.clamp(1, 200);
        let start = (c.max(1) - 1).saturating_mul(size).min(total);
        let end = start.saturating_add(size).min(total);
        rows[start..end].to_vec()
    } else {
        rows
    };
    Ok(Json(json!({ "data": data, "total": total })))
}

pub async fn user_by_id(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let id = q.get("id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let u = User::find_or_fail(id).await?;
    let p = auth_api::ensure_profile(u.id).await?;
    let sub = Subscription::first_where(Subscription::user_id.eq(u.id)).await?;
    let bal = billing::balance(u.id).await?;
    let is_admin = Administrator::check(u.id).await?;
    let reserved = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(u.id))
        .get()
        .await?;
    let networks = UserNetwork::query()
        .filter(UserNetwork::user_id.eq(u.id))
        .order_by(UserNetwork::seen_at.desc())
        .limit(20)
        .get()
        .await?;
    Ok(Json(json!({
        "data": {
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": bal,
            "is_admin": is_admin,
            "is_staff": p.is_staff,
            "banned": p.banned,
            "profile": p,
            "subscription": sub,
            "reserved_plans": reserved,
            "networks": networks,
        }
    })))
}

pub async fn user_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut user = User::find_or_fail(id).await?;
    let mut prof = auth_api::ensure_profile(id).await?;
    if let Some(name) = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 80)
    {
        update!(user { name }).await?;
    }
    if let Some(email) = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.contains('@') && s.len() <= 254)
        && email != user.email
    {
        if User::first_where(User::email.eq(&email)).await?.is_some() {
            return Err(laravel::abort_with(422, "این ایمیل قبلاً ثبت شده است."));
        }
        update!(user { email: &email }).await?;
    }
    if let Some(pw) = body.get("password").and_then(Value::as_str).filter(|s| s.len() >= 8) {
        let hashed = hash::make(pw).await?;
        update!(user { password: hashed }).await?;
        auth_api::revoke_all_sessions(id).await?;
    }
    let banned = body.get("banned").and_then(j_bool).unwrap_or(prof.banned);
    if id == admin.user.id && banned {
        return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را مسدود کنید."));
    }
    let is_staff = body.get("is_staff").and_then(j_bool).unwrap_or(prof.is_staff);
    let demoted_staff = prof.is_staff && !is_staff;
    let discount = body
        .get("discount")
        .and_then(Value::as_i64)
        .map(|v| v.clamp(0, 100) as i32)
        .unwrap_or(prof.discount);
    let device_limit = body
        .get("device_limit")
        .and_then(Value::as_i64)
        .map(|v| v.max(0) as i32)
        .unwrap_or(prof.device_limit);
    let speed_limit = body
        .get("speed_limit")
        .and_then(Value::as_i64)
        .map(|v| v.max(0) as i32)
        .unwrap_or(prof.speed_limit);
    let commission_balance = body
        .get("commission_balance")
        .and_then(Value::as_i64)
        .unwrap_or(prof.commission_balance);
    let telegram_id = if body.get("telegram_id").is_some() {
        body.get("telegram_id").and_then(Value::as_i64)
    } else {
        prof.telegram_id
    };
    let remarks = body
        .get("remarks")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or(prof.remarks.clone());
    update!(prof {
        banned,
        is_staff,
        discount,
        device_limit,
        speed_limit,
        commission_balance,
        telegram_id,
        remarks: &remarks,
    })
    .await?;
    if banned || demoted_staff {
        auth_api::revoke_all_sessions(id).await?;
    }
    if let Some(credit_delta) = body.get("credit_amount").and_then(Value::as_i64).filter(|&a| a != 0) {
        let reference = format!("admin_credit:{}:{}:{}", admin.user.id, id, Uuid::new_v4().simple());
        create!(Posting {
            user_id: id,
            amount: credit_delta,
            reference: &reference,
        })
        .await?;
    } else if let Some(target_bal) = body.get("balance").and_then(Value::as_i64) {
        let current_bal = billing::balance(id).await?;
        let delta = target_bal - current_bal;
        if delta != 0 {
            let reference = format!("admin_balance:{}:{}:{}", admin.user.id, id, Uuid::new_v4().simple());
            create!(Posting {
                user_id: id,
                amount: delta,
                reference: &reference,
            })
            .await?;
        }
    }
    if let Some(is_adm) = body.get("is_admin").and_then(j_bool) {
        if id == admin.user.id && !is_adm {
            return Err(laravel::abort_with(422, "نمی‌توانید دسترسی مدیریت خودتان را بردارید."));
        }
        if is_adm && !Administrator::check(id).await? {
            create!(Administrator { user_id: id }).await?;
        } else if !is_adm {
            Administrator::query()
                .filter(Administrator::user_id.eq(id))
                .delete()
                .await?;
            auth_api::revoke_all_sessions(id).await?;
        }
    }
    if let Some(pid) = body.get("plan_id").and_then(Value::as_u64).filter(|&p| p > 0)
        && let Some(plan) = Plan::find(pid).await?
    {
        let now = laravel::now().timestamp().as_second();
        let quota_bytes = body
            .get("transfer_enable")
            .and_then(Value::as_i64)
            .filter(|&q| q > 0)
            .unwrap_or(plan.quota_gib * protocols::BYTES_PER_GB);
        let expires = body
            .get("expired_at")
            .and_then(Value::as_i64)
            .filter(|&t| t > 0)
            .unwrap_or(now + i64::from(plan.months) * 30 * 86_400);
        if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(id)).await? {
            let uploaded = body.get("u").and_then(Value::as_i64).unwrap_or(sub.uploaded).max(0);
            let used_bytes = if let Some(d) = body.get("d").and_then(Value::as_i64) {
                uploaded + d.max(0)
            } else {
                sub.used_bytes
            };
            update!(sub {
                plan_id: pid,
                quota_bytes,
                expires,
                uploaded,
                used_bytes,
            })
            .await?;
        } else {
            let days = ((expires - now) / 86_400).max(1) as i32;
            commerce::apply_plan_to_user(id, pid, "month_price", quota_bytes, days, Some(plan.months), now).await?;
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn user_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let count = body
        .get("generate_count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 50);
    let domain = body
        .get("email_suffix")
        .and_then(Value::as_str)
        .unwrap_or("example.org");
    let prefix = body.get("email_prefix").and_then(Value::as_str).unwrap_or("user");
    let password = body.get("password").and_then(Value::as_str).unwrap_or("Irboard-2026");
    let plan_id = body.get("plan_id").and_then(Value::as_u64);
    let now = laravel::now().timestamp().as_second();
    let mut created = Vec::new();
    for i in 0..count {
        let email = if count == 1
            && let Some(explicit) = body
                .get("email")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        {
            explicit
        } else {
            format!("{prefix}-{}-{i}@{domain}", &Uuid::new_v4().simple().to_string()[..6])
        };
        if User::first_where(User::email.eq(&email)).await?.is_some() {
            continue;
        }
        let pw = hash::make(password).await?;
        let u = create!(User {
            name: prefix,
            email: &email,
            password: pw,
        })
        .await?;
        auth_api::ensure_profile(u.id).await?;
        auth_api::ensure_access_key(u.id).await?;
        if let Some(pid) = plan_id
            && let Some(p) = Plan::find(pid).await?
        {
            commerce::apply_plan_to_user(
                u.id,
                p.id,
                "month_price",
                p.quota_gib * protocols::BYTES_PER_GB,
                p.months * 30,
                Some(p.months),
                now,
            )
            .await?;
        }
        created.push(json!({ "id": u.id, "email": u.email }));
    }
    Ok(Json(json!({ "data": created })))
}

pub async fn user_ban(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    if id == admin.user.id {
        return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را مسدود کنید."));
    }
    let _user = User::find_or_fail(id).await?;
    let mut prof = auth_api::ensure_profile(id).await?;
    let next = body.get("banned").and_then(j_bool).unwrap_or(!prof.banned);
    update!(prof { banned: next }).await?;
    if next {
        auth_api::revoke_all_sessions(id).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn user_delete(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    platform::drop_user(admin.user.id, id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn user_reset_secret(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let _user = User::find_or_fail(id).await?;
    access::issue(id, true).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn user_dump_csv(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Response> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    let users = User::query().order_by(User::id.asc()).get().await?;
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();
    let subs: BTreeMap<u64, Subscription> = Subscription::query()
        .get()
        .await?
        .into_iter()
        .map(|s| (s.user_id, s))
        .collect();
    let balances = load_balance_map().await?;
    let mut csv = String::from(
        "id,name,email,balance,commission_balance,plan_id,quota_bytes,used_bytes,expired_at,banned,is_staff,created_at\n",
    );
    for u in users {
        let p = profiles.get(&u.id);
        let s = subs.get(&u.id);
        let bal = *balances.get(&u.id).unwrap_or(&0);
        csv.push_str(&format!(
            "{},\"{}\",\"{}\",{},{},{},{},{},{},{},{},{}\n",
            u.id,
            u.name.replace('"', "\"\""),
            u.email,
            bal,
            p.map(|x| x.commission_balance).unwrap_or(0),
            s.map(|x| x.plan_id).unwrap_or(0),
            s.map(|x| x.quota_bytes).unwrap_or(0),
            s.map(|x| x.used_bytes).unwrap_or(0),
            s.map(|x| x.expires).unwrap_or(0),
            i32::from(p.map(|x| x.banned).unwrap_or(false)),
            i32::from(p.map(|x| x.is_staff).unwrap_or(false)),
            u.created_at.as_second()
        ));
    }
    Ok(Response::new(csv)
        .with_header("Content-Type", "text/csv; charset=utf-8")
        .with_header("Content-Disposition", "attachment; filename=\"users.csv\""))
}

pub async fn user_send_mail(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .ok_or_else(|| laravel::abort_with(422, "ایمیل الزامی است."))?;
    let subject = body.get("subject").and_then(Value::as_str).unwrap_or("پیام مدیریت");
    let content = body.get("content").and_then(Value::as_str).unwrap_or("");
    auth_api::queue_plain_mail(email, subject, content, "notify").await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn user_delete_reserved(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    if let Some(mut rp) = ReservedPlan::find(id).await? {
        if rp.status == 0 {
            update!(rp { status: 2_i32 }).await?;
        } else {
            ReservedPlan::query().filter(ReservedPlan::id.eq(id)).delete().await?;
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn user_loyalty_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let uid = q.get("user_id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let prof = auth_api::ensure_profile(uid).await?;
    let logs = LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(uid))
        .order_by(LoyaltyLog::id.desc())
        .limit(50)
        .get()
        .await?;
    let total = logs.len();
    Ok(Json(json!({
        "data": { "points": prof.loyalty_points, "streak": prof.loyalty_streak, "logs": logs, "total": total },
        "points": prof.loyalty_points,
        "total": total,
    })))
}

pub async fn user_loyalty_adjust(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    let delta = body.get("points").and_then(Value::as_i64).unwrap_or(0);
    let reason = body
        .get("reason")
        .or_else(|| body.get("note"))
        .and_then(Value::as_str)
        .unwrap_or("اصلاح مدیریت");
    let next = commerce::admin_adjust_loyalty(uid, delta, reason).await?;
    Ok(Json(json!({ "data": { "points": next } })))
}

pub async fn user_group_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let uid = if let Some(email) = q
        .get("email")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        User::first_where(User::email.eq(&email))
            .await?
            .map(|u| u.id)
            .unwrap_or(0)
    } else {
        q.get("user_id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)
    };
    let grants = UserGroup::query().filter(UserGroup::user_id.eq(uid)).get().await?;
    Ok(Json(json!({ "data": grants })))
}

pub async fn user_group_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    if let Some(arr) = body.get("group_ids").and_then(Value::as_array) {
        let wanted: BTreeSet<u64> = arr.iter().filter_map(Value::as_u64).collect();
        UserGroup::query().filter(UserGroup::user_id.eq(uid)).delete().await?;
        for gid in wanted {
            create!(UserGroup {
                user_id: uid,
                group_id: gid,
                is_paid: false,
                unbilled_bytes: 0_i64,
                expired_at: body.get("expired_at").and_then(Value::as_i64),
            })
            .await?;
        }
        return Ok(Json(json!({ "data": true })));
    }
    let gid = body.get("group_id").and_then(Value::as_u64).unwrap_or(0);
    let remove = body.get("remove").and_then(j_bool).unwrap_or(false);
    if remove {
        UserGroup::query()
            .filter(UserGroup::user_id.eq(uid) & UserGroup::group_id.eq(gid))
            .delete()
            .await?;
    } else if let Some(mut existing) = UserGroup::query()
        .filter(UserGroup::user_id.eq(uid) & UserGroup::group_id.eq(gid))
        .first()
        .await?
    {
        let exp = body.get("expired_at").and_then(Value::as_i64);
        update!(existing { expired_at: exp }).await?;
    } else {
        create!(UserGroup {
            user_id: uid,
            group_id: gid,
            is_paid: false,
            unbilled_bytes: 0_i64,
            expired_at: body.get("expired_at").and_then(Value::as_i64),
        })
        .await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn group_pricing_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let groups = ServerGroup::query().order_by(ServerGroup::id.asc()).get().await?;
    let grants = UserGroup::query().get().await?;
    let usages = UserGroupUsage::query().get().await?;
    let now_day = {
        let n = laravel::now().timestamp().as_second();
        (n - n % 86400) - 30 * 86400
    };
    let rows: Vec<Value> = groups
        .into_iter()
        .map(|g| {
            let subscribers = grants.iter().filter(|ug| ug.group_id == g.id).count();
            let recent: Vec<&UserGroupUsage> = usages
                .iter()
                .filter(|u| u.group_id == g.id && u.day >= now_day)
                .collect();
            let bytes_30d: i64 = recent.iter().map(|u| u.bytes).sum();
            let earned_30d: i64 = recent.iter().map(|u| u.charged).sum();
            json!({
                "id": g.id,
                "name": g.name,
                "addon_enabled": g.addon_enabled,
                "price_per_gb": g.price_per_gb,
                "addon_note": g.addon_note,
                "subscribers": subscribers,
                "gb_30d": ((bytes_30d as f64) / 1_073_741_824.0 * 100.0).round() / 100.0,
                "earned_30d": earned_30d,
            })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn group_pricing_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body
        .get("id")
        .or_else(|| body.get("group_id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut g = ServerGroup::find_or_fail(id).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&g.name)
        .to_owned();
    let addon_enabled = body.get("addon_enabled").and_then(j_bool).unwrap_or(g.addon_enabled);
    let price_per_gb = body
        .get("price_per_gb")
        .and_then(Value::as_i64)
        .unwrap_or(g.price_per_gb)
        .max(0);
    let addon_note = body
        .get("addon_note")
        .and_then(Value::as_str)
        .unwrap_or(&g.addon_note)
        .to_owned();
    update!(g {
        name: &name,
        addon_enabled,
        price_per_gb,
        addon_note: &addon_note,
    })
    .await?;
    Ok(Json(json!({ "data": g })))
}

pub async fn group_pricing_usage(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let gid_filter = q.get("group_id").and_then(|s| s.parse::<u64>().ok());
    let email_filter = q
        .get("email")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let users: BTreeMap<u64, String> = User::query()
        .get()
        .await?
        .into_iter()
        .map(|u| (u.id, u.email))
        .collect();
    let groups: BTreeMap<u64, String> = ServerGroup::query()
        .get()
        .await?
        .into_iter()
        .map(|g| (g.id, g.name))
        .collect();
    let rows = UserGroupUsage::query()
        .order_by(UserGroupUsage::id.desc())
        .limit(200)
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .filter(|r| gid_filter.is_none_or(|g| r.group_id == g))
        .filter(|r| {
            email_filter.as_deref().is_none_or(|ef| {
                users
                    .get(&r.user_id)
                    .is_some_and(|e| e.to_ascii_lowercase().contains(ef))
            })
        })
        .map(|r| {
            json!({
                "id": r.id,
                "user_id": r.user_id,
                "email": users.get(&r.user_id).cloned().unwrap_or_default(),
                "group_id": r.group_id,
                "group_name": groups.get(&r.group_id).cloned().unwrap_or_default(),
                "bytes": r.bytes,
                "gb": ((r.bytes as f64) / 1_073_741_824.0 * 1000.0).round() / 1000.0,
                "charged": r.charged,
                "amount": r.charged,
                "day": r.day,
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn staff_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let balances = load_balance_map().await?;
    let profiles = UserProfile::query().get().await?;
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let users: BTreeMap<u64, User> = User::query().get().await?.into_iter().map(|u| (u.id, u)).collect();
    let mut rows = Vec::new();
    for p in &profiles {
        let is_adm = admins.contains(&p.user_id);
        if !is_adm && !p.is_staff {
            continue;
        }
        if let Some(u) = users.get(&p.user_id) {
            let sub_count = profiles
                .iter()
                .filter(|x| x.invite_user_id == Some(u.id as i64))
                .count();
            rows.push(json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "is_admin": is_adm,
                "is_staff": p.is_staff,
                "discount": p.discount,
                "sub_users": sub_count,
                "balance": *balances.get(&u.id).unwrap_or(&0),
            }));
        }
    }
    Ok(Json(json!({ "data": rows })))
}

pub async fn staff_tree(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let balances = load_balance_map().await?;
    let profiles = UserProfile::query().get().await?;
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let users: BTreeMap<u64, User> = User::query().get().await?.into_iter().map(|u| (u.id, u)).collect();
    let mut admin_nodes = Vec::new();
    let mut orphan_staff = Vec::new();
    let mut flat_staff = Vec::new();
    for p in &profiles {
        if !p.is_staff {
            continue;
        }
        if let Some(u) = users.get(&p.user_id) {
            let sub_count = profiles
                .iter()
                .filter(|x| x.invite_user_id == Some(u.id as i64))
                .count();
            let entry = json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "discount": p.discount,
                "sub_users": sub_count,
                "balance": *balances.get(&u.id).unwrap_or(&0),
                "invite_user_id": p.invite_user_id,
            });
            flat_staff.push(entry.clone());
            if !p.invite_user_id.is_some_and(|inv| admins.contains(&(inv as u64))) {
                orphan_staff.push(entry);
            }
        }
    }
    for &aid in &admins {
        if let Some(u) = users.get(&aid) {
            let children: Vec<Value> = flat_staff
                .iter()
                .filter(|s| s["invite_user_id"].as_i64() == Some(aid as i64))
                .cloned()
                .collect();
            admin_nodes.push(json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "staff": children,
            }));
        }
    }
    Ok(Json(json!({
        "data": flat_staff,
        "tree": { "admins": admin_nodes, "orphan_staff": orphan_staff },
    })))
}

pub async fn staff_users(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let sid = q.get("staff_id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let profiles = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(sid)))
        .get()
        .await?;
    let mut rows = Vec::new();
    for p in profiles {
        if let Some(u) = User::find(p.user_id).await? {
            rows.push(json!({ "id": u.id, "name": u.name, "email": u.email, "banned": p.banned }));
        }
    }
    Ok(Json(json!({ "data": rows })))
}

pub async fn device_identity_shared(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": device::shared_devices().await? })))
}

pub async fn device_identity_lookup(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let hash = q.get("hash").map(String::as_str).unwrap_or("");
    Ok(Json(json!({ "data": device::lookup_hash(hash).await? })))
}

pub async fn device_identity_networks(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = UserNetwork::query()
        .order_by(UserNetwork::seen_at.desc())
        .limit(200)
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn device_identity_bans(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = DeviceBan::query()
        .order_by(DeviceBan::id.desc())
        .limit(100)
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn device_identity_ban(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let hash = body
        .get("hash")
        .or_else(|| body.get("device_id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let reason = body.get("reason").and_then(Value::as_str).unwrap_or("");
    let mut uids: Vec<u64> = body
        .get("user_ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if uids.is_empty() && !hash.trim().is_empty() {
        let lookup = device::lookup_hash(hash).await?;
        uids = lookup
            .iter()
            .filter_map(|a| a.get("user_id").and_then(Value::as_u64))
            .collect();
    }
    let ban = device::ban_device(admin.user.id, hash, &uids, reason).await?;
    Ok(Json(json!({ "data": ban })))
}

pub async fn device_identity_revert(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    device::revert_ban(id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn device_identity_forget(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    let hash = body.get("hash").and_then(Value::as_str).unwrap_or("");
    device::forget_device(uid, hash).await?;
    Ok(Json(json!({ "data": true })))
}

// ── Orders, Payments, Card-to-Card, Coupons & Giftcards ────────────────────

pub async fn order_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let status_filter = q
        .get("status")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let search = q
        .get("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let orders = Order::query().order_by(Order::id.desc()).limit(500).get().await?;
    let extras: BTreeMap<u64, OrderExtra> = OrderExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.order_id, e))
        .collect();
    let users: BTreeMap<u64, String> = User::query()
        .get()
        .await?
        .into_iter()
        .map(|u| (u.id, u.email))
        .collect();
    let plans: BTreeMap<u64, String> = Plan::query().get().await?.into_iter().map(|p| (p.id, p.name)).collect();
    let query_filters = parse_query_filters(&q);
    let rows: Vec<Value> = orders
        .into_iter()
        .filter(|o| {
            status_filter
                .as_deref()
                .is_none_or(|st| o.status.eq_ignore_ascii_case(st))
        })
        .filter(|o| {
            search.as_deref().is_none_or(|s| {
                let tno = extras.get(&o.id).map(|e| e.trade_no.as_str()).unwrap_or("");
                let email = users.get(&o.user_id).map(String::as_str).unwrap_or("");
                tno.to_ascii_lowercase().contains(s)
                    || email.to_ascii_lowercase().contains(s)
                    || o.name.to_ascii_lowercase().contains(s)
                    || o.id.to_string().contains(s)
            })
        })
        .filter(|o| {
            if query_filters.is_empty() {
                return true;
            }
            let ex = extras.get(&o.id);
            let tno = ex.map(|e| e.trade_no.as_str()).unwrap_or("");
            let email = users.get(&o.user_id).map(String::as_str).unwrap_or("");
            query_filters.iter().all(|(fk, fc, fv)| {
                let fv_i64 = fv.parse::<i64>().ok();
                match fk.as_str() {
                    "id" => fv_i64.is_some_and(|n| cmp_i64(o.id as i64, fc, n)),
                    "user_id" => fv_i64.is_some_and(|n| cmp_i64(o.user_id as i64, fc, n)),
                    "plan_id" => fv_i64.is_some_and(|n| cmp_i64(o.plan_id as i64, fc, n)),
                    "trade_no" => cmp_str(tno, fc, fv),
                    "email" => cmp_str(email, fc, fv),
                    "status" => cmp_str(&o.status, fc, fv),
                    "total_amount" => fv_i64.is_some_and(|n| cmp_i64(o.amount, fc, n)),
                    _ => true,
                }
            })
        })
        .map(|o| {
            let ex = extras.get(&o.id);
            json!({
                "id": o.id,
                "user_id": o.user_id,
                "email": users.get(&o.user_id).cloned().unwrap_or_default(),
                "plan_id": o.plan_id,
                "plan_name": plans.get(&o.plan_id).cloned().unwrap_or_else(|| o.name.clone()),
                "name": o.name,
                "trade_no": ex.map(|e| e.trade_no.clone()).unwrap_or_else(|| format!("ORD{}", o.id)),
                "period": ex.map(|e| e.period.clone()).unwrap_or_else(|| "month_price".into()),
                "total_amount": o.amount,
                "status": o.status,
                "created_at": o.created_at.as_second(),
            })
        })
        .collect();
    let total = rows.len();
    let current = q
        .get("current")
        .or_else(|| q.get("page"))
        .and_then(|s| s.parse::<usize>().ok());
    let page_size = q
        .get("pageSize")
        .or_else(|| q.get("page_size"))
        .and_then(|s| s.parse::<usize>().ok());
    let data = if let (Some(c), Some(ps)) = (current, page_size) {
        let size = ps.clamp(1, 200);
        let start = (c.max(1) - 1).saturating_mul(size).min(total);
        let end = start.saturating_add(size).min(total);
        rows[start..end].to_vec()
    } else {
        rows
    };
    Ok(Json(json!({ "data": data, "total": total })))
}

pub async fn order_detail(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let order_id = if let Some(tno) = body.get("trade_no").and_then(Value::as_str) {
        OrderExtra::first_where(OrderExtra::trade_no.eq(tno))
            .await?
            .ok_or_else(|| laravel::abort(404))?
            .order_id
    } else {
        body.get("id").and_then(Value::as_u64).unwrap_or(0)
    };
    let o = Order::find_or_fail(order_id).await?;
    let ex = OrderExtra::first_where(OrderExtra::order_id.eq(o.id)).await?;
    let user = User::find(o.user_id).await?;
    let comms = crate::models::CommissionLog::query()
        .filter(crate::models::CommissionLog::trade_no.eq(ex.as_ref().map(|e| e.trade_no.as_str()).unwrap_or("")))
        .get()
        .await?;
    Ok(Json(json!({
        "data": {
            "order": o,
            "extra": ex,
            "user_email": user.map(|u| u.email),
            "commission_log": comms,
        }
    })))
}

pub async fn order_assign(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let plan_id = body.get("plan_id").and_then(Value::as_u64).unwrap_or(0);
    let period = body.get("period").and_then(Value::as_str).unwrap_or("month_price");
    let email = body
        .get("email")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| laravel::abort_with(422, "ایمیل کاربر الزامی است."))?;
    let user = User::first_where(User::email.eq(&email))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد."))?;
    let plan = Plan::find_or_fail(plan_id).await?;
    let amount = body
        .get("total_amount")
        .and_then(Value::as_i64)
        .unwrap_or(plan.price)
        .max(0);
    let order = create!(Order {
        user_id: user.id,
        plan_id: plan.id,
        name: &plan.name,
        amount,
        status: "pending",
    })
    .await?;
    let trade_no = format!("ADM-{}", Uuid::new_v4().simple().to_string()[..12].to_uppercase());
    create!(OrderExtra {
        order_id: order.id,
        trade_no: &trade_no,
        period,
        order_type: 1_i32,
        coupon_id: None::<i64>,
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        payment_id: None::<i64>,
        callback_no: None::<String>,
        is_gift: false,
        gift_coupon_id: None::<i64>,
        gift_code: None::<String>,
        custom_snapshot: None::<String>,
        product_id: None::<i64>,
        product_snapshot: None::<String>,
        exchange_rate: settings::current_exchange_rate().await.unwrap_or(600_000),
        source: "admin",
        paid_at: None::<i64>,
        commission_status: 0_i32,
        commission_balance: 0_i64,
        invite_user_id: None::<i64>,
    })
    .await?;
    if body.get("mark_paid").and_then(j_bool).unwrap_or(true) {
        commerce::open_order(order.id, Some("admin_assign"), false).await?;
    }
    Ok(Json(json!({ "data": trade_no, "order_id": order.id })))
}

pub async fn order_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let order_id = if let Some(tno) = body.get("trade_no").and_then(Value::as_str) {
        OrderExtra::first_where(OrderExtra::trade_no.eq(tno))
            .await?
            .ok_or_else(|| laravel::abort(404))?
            .order_id
    } else {
        body.get("id").and_then(Value::as_u64).unwrap_or(0)
    };
    let mut order = Order::find_or_fail(order_id).await?;
    if let Some(status) = body.get("status").and_then(Value::as_str) {
        update!(order { status }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn order_paid(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let order_id = if let Some(tno) = body.get("trade_no").and_then(Value::as_str) {
        OrderExtra::first_where(OrderExtra::trade_no.eq(tno))
            .await?
            .ok_or_else(|| laravel::abort(404))?
            .order_id
    } else {
        body.get("id").and_then(Value::as_u64).unwrap_or(0)
    };
    commerce::open_order(order_id, Some("admin_manual"), false).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn order_cancel(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let order_id = if let Some(tno) = body.get("trade_no").and_then(Value::as_str) {
        OrderExtra::first_where(OrderExtra::trade_no.eq(tno))
            .await?
            .ok_or_else(|| laravel::abort(404))?
            .order_id
    } else {
        body.get("id").and_then(Value::as_u64).unwrap_or(0)
    };
    commerce::cancel_order_by_id(0, order_id, true).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn payment_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let app_url = settings::get_or("app_url", &laravel::config().app.url).await?;
    let base = app_url.trim_end_matches('/');
    let rows = Payment::query().order_by(Payment::sort.asc()).get().await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|p| {
            let domain = p
                .notify_domain
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(base)
                .trim_end_matches('/');
            let notify_url = format!("{domain}/api/v1/guest/payment/notify/{}/{}", p.payment, p.uuid);
            json!({
                "id": p.id,
                "uuid": p.uuid,
                "payment": p.payment,
                "name": p.name,
                "icon": p.icon,
                "config_json": p.config_json,
                "notify_domain": p.notify_domain,
                "notify_url": notify_url,
                "handling_fee_fixed": p.handling_fee_fixed,
                "handling_fee_percent": p.handling_fee_percent,
                "enable": p.enable,
                "sort": p.sort,
            })
        })
        .collect();
    Ok(Json(json!({ "data": out })))
}

pub async fn payment_methods_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": ["ZibalPayment", "Card2Card"] })))
}

pub async fn payment_form(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let method = body.get("payment").and_then(Value::as_str).unwrap_or("ZibalPayment");
    let form = if method == "Card2Card" {
        json!({
            "card_number": { "label": "شماره کارت", "type": "input" },
            "card_holder": { "label": "نام صاحب کارت", "type": "input" },
            "bank_name": { "label": "نام بانک", "type": "input" },
        })
    } else {
        json!({
            "merchant": { "label": "مرچنت کد زیبال", "type": "input" },
            "description": { "label": "توضیحات پرداخت", "type": "input" },
        })
    };
    Ok(Json(json!({ "data": form })))
}

pub async fn payment_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut row = Payment::find_or_fail(id).await?;
    let next = body.get("enable").and_then(j_bool).unwrap_or(!row.enable);
    update!(row { enable: next }).await?;
    Ok(Json(json!({ "data": true, "enable": next })))
}

pub async fn payment_sort(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(ids) = body.get("ids").and_then(Value::as_array) {
        for (idx, val) in ids.iter().enumerate() {
            if let Some(id) = val.as_u64()
                && let Some(mut p) = Payment::find(id).await?
            {
                update!(p { sort: idx as i32 }).await?;
            }
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn payment_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("درگاه پرداخت");
    let payment = body.get("payment").and_then(Value::as_str).unwrap_or("ZibalPayment");
    let cfg = body.get("config").map(Value::to_string).unwrap_or_else(|| "{}".into());
    let enable = body.get("enable").and_then(j_bool).unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let row = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut p = Payment::find_or_fail(id).await?;
        update!(p {
            name,
            payment,
            config_json: &cfg,
            enable,
            sort,
        })
        .await?;
        p
    } else {
        create!(Payment {
            uuid: &Uuid::new_v4().simple().to_string(),
            payment,
            name,
            icon: body.get("icon").and_then(Value::as_str).map(ToOwned::to_owned),
            config_json: &cfg,
            notify_domain: body.get("notify_domain").and_then(Value::as_str).map(ToOwned::to_owned),
            handling_fee_fixed: body.get("handling_fee_fixed").and_then(Value::as_i64),
            handling_fee_percent: body
                .get("handling_fee_percent")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            enable,
            sort,
        })
        .await?
    };
    Ok(Json(json!({ "data": row })))
}

pub async fn payment_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    Payment::query().filter(Payment::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn card_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let mut query = CardPayment::query();
    if let Some(st) = q.get("status").filter(|s| !s.is_empty()) {
        query = query.filter(CardPayment::status.eq(st));
    }
    if let Some(uid) = q.get("user_id").and_then(|s| s.parse::<u64>().ok()) {
        query = query.filter(CardPayment::user_id.eq(uid));
    }
    let search = q
        .get("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let users: BTreeMap<u64, String> = User::query()
        .get()
        .await?
        .into_iter()
        .map(|u| (u.id, u.email))
        .collect();
    let rows = query.order_by(CardPayment::id.desc()).limit(200).get().await?;
    let data: Vec<Value> = rows
        .into_iter()
        .filter(|cp| {
            search.as_deref().is_none_or(|s| {
                let email = users.get(&cp.user_id).map(String::as_str).unwrap_or("");
                cp.trade_no.to_ascii_lowercase().contains(s)
                    || cp
                        .tracking_number
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(s)
                    || email.to_ascii_lowercase().contains(s)
            })
        })
        .map(|cp| {
            json!({
                "id": cp.id,
                "order_id": cp.order_id,
                "user_id": cp.user_id,
                "email": users.get(&cp.user_id).cloned().unwrap_or_default(),
                "trade_no": cp.trade_no,
                "expected_amount": cp.expected_amount,
                "paid_amount": cp.paid_amount,
                "tracking_number": cp.tracking_number,
                "status": cp.status,
                "reject_reason": cp.reject_reason,
                "receipt_path": cp.receipt_path,
                "created_at": cp.created_at.as_second(),
            })
        })
        .collect();
    let total = data.len();
    Ok(Json(json!({ "data": data, "total": total })))
}

pub async fn card_detail(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let id = q.get("id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let cp = CardPayment::find_or_fail(id).await?;
    let user = User::find(cp.user_id).await?;
    Ok(Json(json!({
        "data": {
            "card_payment": cp,
            "user_email": user.map(|u| u.email),
        }
    })))
}

pub async fn card_stats(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let all = CardPayment::query().get().await?;
    let pending = all.iter().filter(|c| c.status == "pending").count();
    let claimed = all.iter().filter(|c| c.status == "claimed").count();
    let verified = all.iter().filter(|c| c.status == "verified").count();
    let rejected = all.iter().filter(|c| c.status == "rejected").count();
    let expired = all.iter().filter(|c| c.status == "expired").count();
    let total_verified_amount: i64 = all
        .iter()
        .filter(|c| c.status == "verified")
        .map(|c| c.paid_amount.unwrap_or(c.expected_amount))
        .sum();
    Ok(Json(json!({
        "data": {
            "pending": pending,
            "claimed": claimed,
            "verified": verified,
            "rejected": rejected,
            "expired": expired,
            "total_verified_amount": total_verified_amount,
        }
    })))
}

pub async fn card_verify_full(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    commerce::card_verify_full(admin.user.id, id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn card_verify_different(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let amount = body
        .get("actual_amount")
        .or_else(|| body.get("paid_amount"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    commerce::card_verify_different(admin.user.id, id, amount).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn card_reject(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let reason = body.get("reason").and_then(Value::as_str).unwrap_or("رد توسط مدیر");
    commerce::card_reject(admin.user.id, id, reason).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn coupon_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = Coupon::query().order_by(Coupon::id.desc()).limit(200).get().await?;
    let total = rows.len();
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn coupon_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut row = Coupon::find_or_fail(id).await?;
    let next = body.get("show").and_then(j_bool).unwrap_or(!row.show);
    update!(row { show: next }).await?;
    Ok(Json(json!({ "data": true, "show": next })))
}

pub async fn coupon_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("کوپن تخفیف");
    let ctype = body.get("type").and_then(Value::as_i64).unwrap_or(2) as i32;
    let value = body.get("value").and_then(Value::as_i64).unwrap_or(10);
    let now = laravel::now().timestamp().as_second();
    let started_at = body.get("started_at").and_then(Value::as_i64).unwrap_or(now - 60);
    let ended_at = body.get("ended_at").and_then(Value::as_i64).unwrap_or(now + 30 * 86400);
    let limit_use = body.get("limit_use").and_then(Value::as_i64).map(|v| v as i32);
    let limit_use_with_user = body
        .get("limit_use_with_user")
        .and_then(Value::as_i64)
        .map(|v| v as i32);
    let limit_plan_ids = body
        .get("limit_plan_ids")
        .map(Value::to_string)
        .unwrap_or_else(|| "[]".into());
    let limit_period = body
        .get("limit_period")
        .map(Value::to_string)
        .unwrap_or_else(|| "[]".into());
    if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut c = Coupon::find_or_fail(id).await?;
        let show = body.get("show").and_then(j_bool).unwrap_or(c.show);
        update!(c {
            name,
            coupon_type: ctype,
            value,
            show,
            limit_use,
            limit_use_with_user,
            limit_plan_ids: &limit_plan_ids,
            limit_period: &limit_period,
            started_at,
            ended_at,
        })
        .await?;
        return Ok(Json(json!({ "data": c })));
    }
    let count = body
        .get("generate_count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 50);
    if count > 1 {
        let mut created = Vec::new();
        for _ in 0..count {
            let code = Uuid::new_v4().simple().to_string()[..8].to_uppercase();
            let c = create!(Coupon {
                code: &code,
                name,
                coupon_type: ctype,
                value,
                show: true,
                limit_use,
                limit_use_with_user,
                limit_plan_ids: &limit_plan_ids,
                limit_period: &limit_period,
                owner_user_id: None::<i64>,
                is_gift: false,
                gift_plan_id: None::<i64>,
                gift_period: None::<String>,
                gift_custom_snapshot: None::<String>,
                used_count: 0_i32,
                started_at,
                ended_at,
            })
            .await?;
            created.push(c);
        }
        return Ok(Json(json!({ "data": created })));
    }
    let code = body
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string()[..8].to_uppercase());
    let coupon = create!(Coupon {
        code: &code,
        name,
        coupon_type: ctype,
        value,
        show: true,
        limit_use,
        limit_use_with_user,
        limit_plan_ids: &limit_plan_ids,
        limit_period: &limit_period,
        owner_user_id: None::<i64>,
        is_gift: false,
        gift_plan_id: None::<i64>,
        gift_period: None::<String>,
        gift_custom_snapshot: None::<String>,
        used_count: 0_i32,
        started_at,
        ended_at,
    })
    .await?;
    Ok(Json(json!({ "data": coupon })))
}

pub async fn coupon_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    commerce::drop_coupon(id).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn giftcard_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = Giftcard::query().order_by(Giftcard::id.desc()).limit(200).get().await?;
    let total = rows.len();
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn giftcard_generate(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let count = body
        .get("generate_count")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 50);
    let name = body.get("name").and_then(Value::as_str).unwrap_or("کارت هدیه");
    let ctype = body.get("type").and_then(Value::as_i64).unwrap_or(1) as i32;
    let value = body.get("value").and_then(Value::as_i64).unwrap_or(10_000);
    let limit_use = body.get("limit_use").and_then(Value::as_i64).unwrap_or(1).max(1) as i32;
    let plan_id = body.get("plan_id").and_then(Value::as_i64);
    let now = laravel::now().timestamp().as_second();
    let started_at = body.get("started_at").and_then(Value::as_i64).unwrap_or(now - 60);
    let ended_at = body.get("ended_at").and_then(Value::as_i64).unwrap_or(now + 90 * 86400);
    let mut created = Vec::new();
    for _ in 0..count {
        let code = if count == 1 {
            body.get("code")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("GC-{}", Uuid::new_v4().simple().to_string()[..10].to_uppercase()))
        } else {
            format!("GC-{}", Uuid::new_v4().simple().to_string()[..10].to_uppercase())
        };
        let gc = create!(Giftcard {
            code: &code,
            name,
            card_type: ctype,
            value,
            plan_id,
            limit_use,
            used_count: 0_i32,
            started_at,
            ended_at,
        })
        .await?;
        created.push(gc);
    }
    Ok(Json(json!({ "data": created })))
}

pub async fn giftcard_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    commerce::drop_giftcard(id).await?;
    Ok(Json(json!({ "data": true })))
}

// ── Digital Products, Appstore, Music, Agents, Notices, Knowledge, Tickets ──

pub async fn product_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let products = Product::query()
        .order_by(Product::sort.asc())
        .order_by(Product::id.desc())
        .get()
        .await?;
    let stocks = content::product_stock_counts().await?;
    let rows: Vec<Value> = products
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "category": p.category,
                "description": p.description,
                "icon": p.icon,
                "price": p.price,
                "delivery_mode": p.delivery_mode,
                "fields": serde_json::from_str::<Value>(&p.fields_json).unwrap_or_else(|_| json!([])),
                "stock": *stocks.get(&p.id).unwrap_or(&0),
                "show": p.show,
                "sort": p.sort,
            })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn product_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "نام محصول الزامی است."))?;
    let category = body.get("category").and_then(Value::as_str).unwrap_or("general");
    let description = body.get("description").and_then(Value::as_str).unwrap_or("");
    let price = body.get("price").and_then(Value::as_i64).unwrap_or(0).max(0);
    let mode = match body
        .get("delivery_mode")
        .or_else(|| body.get("delivery"))
        .and_then(Value::as_str)
        .unwrap_or("stock")
    {
        "manual" => "manual",
        "unlimited" => "unlimited",
        _ => "stock",
    };
    let fields = content::normalize_product_fields(body.get("fields").unwrap_or(&json!([])));
    let fields_json = Value::Array(fields).to_string();
    let unlimited_sealed = if mode == "unlimited"
        && let Some(data) = body.get("unlimited_data").or_else(|| body.get("content"))
    {
        Some(content::seal_json(data)?)
    } else {
        None
    };
    let show = body.get("show").and_then(j_bool).unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let prod = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut p = Product::find_or_fail(id).await?;
        let next_sealed = unlimited_sealed.or(p.unlimited_sealed.clone());
        update!(p {
            name,
            category,
            description,
            price,
            delivery_mode: mode,
            fields_json: &fields_json,
            unlimited_sealed: next_sealed,
            show,
            sort,
        })
        .await?;
        p
    } else {
        create!(Product {
            name,
            category,
            description,
            icon: body.get("icon").and_then(Value::as_str).map(ToOwned::to_owned),
            price,
            delivery_mode: mode,
            fields_json: &fields_json,
            unlimited_sealed,
            show,
            sort,
        })
        .await?
    };
    Ok(Json(json!({ "data": prod.id })))
}

pub async fn product_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut p = Product::find_or_fail(id).await?;
    update!(p { show: false }).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn product_import(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let pid = body.get("product_id").and_then(Value::as_u64).unwrap_or(0);
    let text = body
        .get("text")
        .or_else(|| body.get("raw"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let product = Product::find_or_fail(pid).await?;
    let fields: Vec<Value> = serde_json::from_str(&product.fields_json).unwrap_or_default();
    let (units, rejected) = content::parse_product_import(&fields, text);
    for u in &units {
        let sealed = content::seal_json(u)?;
        create!(ProductItem {
            product_id: pid,
            sealed_data: &sealed,
            status: 0_i32,
            order_id: None::<i64>,
            reserved_at: None::<i64>,
            sold_at: None::<i64>,
        })
        .await?;
    }
    Ok(Json(
        json!({ "data": { "imported": units.len(), "rejected": rejected } }),
    ))
}

pub async fn product_items(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let pid = q.get("product_id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let rows = ProductItem::query()
        .filter(ProductItem::product_id.eq(pid))
        .order_by(ProductItem::id.desc())
        .limit(200)
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "status": r.status,
                "order_id": r.order_id,
                "data": content::open_json(Some(&r.sealed_data)),
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn product_deliveries(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = ProductDelivery::query()
        .order_by(ProductDelivery::id.desc())
        .limit(100)
        .get()
        .await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|d| {
            json!({
                "id": d.id,
                "order_id": d.order_id,
                "user_id": d.user_id,
                "product_id": d.product_id,
                "status": d.status,
                "delivered_at": d.delivered_at,
                "data": content::open_json(d.sealed_data.as_deref()),
            })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

pub async fn product_deliver(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut del = ProductDelivery::find_or_fail(id).await?;
    let default_payload = json!({});
    let payload = body.get("data").unwrap_or(&default_payload);
    let sealed = content::seal_json(payload)?;
    let now = laravel::now().timestamp().as_second();
    update!(del {
        sealed_data: Some(sealed),
        status: 1_i32,
        delivered_at: Some(now),
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn appstore_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": content::appstore_catalog_json(true).await? })))
}

pub async fn appstore_save_app(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "نام برنامه الزامی است."))?;
    let raw_url = body
        .get("download_url")
        .or_else(|| body.get("url"))
        .or_else(|| body.get("downloadUrl"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let url = content::validate_public_https_url(raw_url, false)?;
    let category = body.get("category").and_then(Value::as_str).unwrap_or("android");
    let cat_title = body
        .get("category_title")
        .and_then(Value::as_str)
        .unwrap_or(if category == "windows" {
            "ویندوز"
        } else {
            "اندروید"
        });
    let slug = body
        .get("slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{category}-{}", &Uuid::new_v4().simple().to_string()[..8]));
    let description = body.get("description").and_then(Value::as_str).unwrap_or("");
    let icon = body
        .get("icon")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("https://"))
        .map(ToOwned::to_owned);
    let version = body.get("version").and_then(Value::as_str).unwrap_or("");
    let size = body.get("size").and_then(Value::as_str).unwrap_or("");
    let platforms_json = body
        .get("platforms")
        .map(Value::to_string)
        .unwrap_or_else(|| json!([category]).to_string());
    let show = body
        .get("show")
        .or_else(|| body.get("enabled"))
        .and_then(j_bool)
        .unwrap_or(true);
    let sort = body
        .get("sort")
        .or_else(|| body.get("order"))
        .and_then(Value::as_i64)
        .unwrap_or(0) as i32;
    let app = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut row = AppCatalogItem::find_or_fail(id).await?;
        update!(row {
            category,
            category_title: cat_title,
            name,
            description,
            icon,
            download_url: &url,
            version,
            size,
            platforms_json: &platforms_json,
            show,
            sort,
        })
        .await?;
        row
    } else {
        create!(AppCatalogItem {
            slug: &slug,
            category,
            category_title: cat_title,
            name,
            description,
            icon,
            download_url: &url,
            urls_json: "{}",
            version,
            size,
            platforms_json: &platforms_json,
            external: true,
            show,
            sort,
        })
        .await?
    };
    Ok(Json(json!({ "data": app })))
}

pub async fn appstore_delete_app(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    AppCatalogItem::query()
        .filter(AppCatalogItem::id.eq(id))
        .delete()
        .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn appstore_probe_url(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let url = body.get("url").and_then(Value::as_str).unwrap_or("");
    Ok(Json(json!({ "data": content::probe_external_url(url).await? })))
}

pub async fn appstore_save_banner(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let image = content::validate_public_https_url(
        body.get("image_url")
            .or_else(|| body.get("image"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        false,
    )?;
    let title = body.get("title").and_then(Value::as_str).unwrap_or("");
    let link = content::validate_banner_link(
        body.get("link_url")
            .or_else(|| body.get("link"))
            .and_then(Value::as_str),
    );
    let show = body
        .get("show")
        .or_else(|| body.get("enabled"))
        .and_then(j_bool)
        .unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let banner = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut b = AppBanner::find_or_fail(id).await?;
        update!(b {
            title,
            image_url: &image,
            link_url: link,
            show,
            sort,
        })
        .await?;
        b
    } else {
        create!(AppBanner {
            title,
            image_url: &image,
            link_url: link,
            show,
            sort,
        })
        .await?
    };
    Ok(Json(json!({ "data": banner })))
}

pub async fn appstore_delete_banner(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    AppBanner::query().filter(AppBanner::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

// ── Music Admin ────────────────────────────────────────────────────────────

pub async fn music_admin_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let sections = MusicSection::query().order_by(MusicSection::sort.asc()).get().await?;
    let tracks = MusicTrack::query().order_by(MusicTrack::id.desc()).get().await?;
    let links = MusicSectionTrack::query().get().await?;
    let cfg = content::music_settings().await?;
    Ok(Json(json!({
        "data": {
            "settings": cfg,
            "sections": sections,
            "tracks": tracks,
            "links": links,
        }
    })))
}

pub async fn music_admin_settings(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(en) = body.get("enabled").and_then(j_bool) {
        settings::set("music_enabled", if en { "1" } else { "0" }).await?;
    }
    if let Some(ao) = body.get("active_only").and_then(j_bool) {
        settings::set("music_active_only", if ao { "1" } else { "0" }).await?;
    }
    if let Some(dl) = body.get("daily_limit").and_then(Value::as_i64) {
        settings::set("music_daily_limit", dl.clamp(0, 1000).to_string()).await?;
    }
    if let Some(hosts) = body.get("hosts").and_then(Value::as_str) {
        settings::set("music_hosts", hosts).await?;
    }
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": content::music_settings().await? })))
}

pub async fn music_section_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "نام بخش الزامی است."))?;
    let icon = body.get("icon").and_then(Value::as_str).unwrap_or("music");
    let show = body.get("show").and_then(j_bool).unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let sec = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut s = MusicSection::find_or_fail(id).await?;
        update!(s { name, icon, show, sort }).await?;
        s
    } else {
        create!(MusicSection {
            name,
            icon,
            image: body.get("image").and_then(Value::as_str).map(ToOwned::to_owned),
            color: body.get("color").and_then(Value::as_str).map(ToOwned::to_owned),
            show,
            sort,
        })
        .await?
    };
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": sec })))
}

pub async fn music_section_drop(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let _ = MusicSectionTrack::query()
        .filter(MusicSectionTrack::section_id.eq(id))
        .delete()
        .await;
    MusicSection::query().filter(MusicSection::id.eq(id)).delete().await?;
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn music_section_tracks(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let sid = body.get("section_id").and_then(Value::as_u64).unwrap_or(0);
    let _ = MusicSectionTrack::query()
        .filter(MusicSectionTrack::section_id.eq(sid))
        .delete()
        .await;
    if let Some(arr) = body.get("track_ids").and_then(Value::as_array) {
        for (idx, val) in arr.iter().enumerate() {
            if let Some(tid) = val.as_u64() {
                create!(MusicSectionTrack {
                    section_id: sid,
                    track_id: tid,
                    sort: idx as i32,
                })
                .await?;
            }
        }
    }
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn music_track_stream(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "عنوان آهنگ الزامی است."))?;
    let stream_url = content::validate_public_https_url(
        body.get("stream_url")
            .or_else(|| body.get("url"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        true,
    )?;
    let artist = body.get("artist").and_then(Value::as_str).unwrap_or("");
    let album = body.get("album").and_then(Value::as_str).unwrap_or("");
    let format = if stream_url.to_ascii_lowercase().ends_with(".m4a") {
        "m4a"
    } else {
        "mp3"
    };
    let hash = content::hex_sha256(stream_url.as_bytes());
    let track = if let Some(mut existing) = MusicTrack::first_where(MusicTrack::hash.eq(&hash)).await? {
        update!(existing {
            title,
            artist,
            album,
            stream_url: Some(stream_url),
            lyrics: body.get("lyrics").and_then(Value::as_str).map(ToOwned::to_owned),
        })
        .await?;
        existing
    } else {
        create!(MusicTrack {
            title,
            artist,
            album,
            hash: &hash,
            format,
            size: body.get("size").and_then(Value::as_i64).unwrap_or(0),
            duration: body.get("duration").and_then(Value::as_i64).unwrap_or(0) as i32,
            cover: body.get("cover").and_then(Value::as_str).map(ToOwned::to_owned),
            color: body.get("color").and_then(Value::as_str).map(ToOwned::to_owned),
            lyrics: body.get("lyrics").and_then(Value::as_str).map(ToOwned::to_owned),
            stream_url: Some(stream_url),
            show: true,
            play_count: 0_i64,
            like_count: 0_i64,
            download_count: 0_i64,
        })
        .await?
    };
    if let Some(secs) = body.get("sections").and_then(Value::as_array) {
        for s in secs {
            if let Some(sid) = s.as_u64()
                && MusicSectionTrack::query()
                    .filter(MusicSectionTrack::section_id.eq(sid) & MusicSectionTrack::track_id.eq(track.id))
                    .first()
                    .await?
                    .is_none()
            {
                let _ = create!(MusicSectionTrack {
                    section_id: sid,
                    track_id: track.id,
                    sort: 0_i32,
                })
                .await;
            }
        }
    }
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": track })))
}

pub async fn music_track_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let mut ids: Vec<u64> = body
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if let Some(single) = body.get("id").and_then(Value::as_u64)
        && !ids.contains(&single)
    {
        ids.push(single);
    }
    for id in ids {
        content::drop_music_track(id).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn music_upload_begin(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let filename = body.get("filename").and_then(Value::as_str).unwrap_or("track.mp3");
    let format = body.get("format").and_then(Value::as_str).unwrap_or("mp3");
    let size = body.get("size").and_then(Value::as_i64).unwrap_or(1024);
    let up = content::begin_music_upload(admin.user.id, filename, format, size).await?;
    Ok(Json(json!({ "data": { "upload_id": up.upload_id } })))
}

pub async fn music_upload_piece(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("upload_id").and_then(Value::as_str).unwrap_or("");
    let b64 = body.get("data_base64").and_then(Value::as_str).unwrap_or("");
    let bytes = BASE64_STANDARD
        .decode(b64)
        .map_err(|_| laravel::abort_with(422, "قطعه فایل نامعتبر است."))?;
    let received = content::append_music_piece(uid, &bytes).await?;
    Ok(Json(json!({ "data": { "received": received } })))
}

pub async fn music_upload_finish(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("upload_id").and_then(Value::as_str).unwrap_or("");
    let title = body.get("title").and_then(Value::as_str).unwrap_or("قطعه جدید");
    let artist = body.get("artist").and_then(Value::as_str).unwrap_or("");
    let album = body.get("album").and_then(Value::as_str).unwrap_or("");
    let track = content::finish_music_upload(uid, title, artist, album).await?;
    Ok(Json(json!({ "data": track })))
}

// ── Music & App AI Agents Admin ────────────────────────────────────────────

pub async fn agent_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let kind = if q.get("kind").map(String::as_str) == Some("apps") {
        "apps"
    } else {
        "music"
    };
    let sources = AgentSource::query()
        .filter(AgentSource::kind.eq(kind))
        .order_by(AgentSource::id.desc())
        .get()
        .await?;
    let items = AgentItem::query()
        .filter(AgentItem::kind.eq(kind))
        .order_by(AgentItem::id.desc())
        .limit(100)
        .get()
        .await?;
    Ok(Json(json!({
        "data": {
            "kind": kind,
            "sources": sources,
            "items": items,
            "model": content::agent_model_status().await?,
        }
    })))
}

pub async fn agent_items(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let kind = if q.get("kind").map(String::as_str) == Some("apps") {
        "apps"
    } else {
        "music"
    };
    let mut query = AgentItem::query().filter(AgentItem::kind.eq(kind));
    if let Some(st) = q.get("state").filter(|s| !s.is_empty()) {
        query = query.filter(AgentItem::state.eq(st));
    }
    let items = query.order_by(AgentItem::id.desc()).limit(100).get().await?;
    Ok(Json(json!({ "data": items })))
}

pub async fn agent_source_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let kind = if body.get("kind").and_then(Value::as_str) == Some("apps") {
        "apps"
    } else {
        "music"
    };
    let name = body.get("name").and_then(Value::as_str).unwrap_or("منبع جدید");
    let address = content::validate_public_https_url(body.get("address").and_then(Value::as_str).unwrap_or(""), true)?;
    let wanted = body.get("wanted").and_then(Value::as_str).unwrap_or("");
    let enabled = body.get("enabled").and_then(j_bool).unwrap_or(true);
    let auto = body.get("auto").and_then(j_bool).unwrap_or(false);
    let every = body
        .get("every")
        .and_then(Value::as_i64)
        .unwrap_or(360)
        .clamp(15, 10080) as i32;
    let per_day = body.get("per_day").and_then(Value::as_i64).unwrap_or(10).clamp(1, 200) as i32;
    let opts = body.get("options").map(Value::to_string).unwrap_or_else(|| "{}".into());
    let src = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut s = AgentSource::find_or_fail(id).await?;
        update!(s {
            name,
            address: &address,
            wanted,
            enabled,
            auto,
            every,
            per_day,
            options_json: &opts,
        })
        .await?;
        s
    } else {
        create!(AgentSource {
            kind,
            name,
            address: &address,
            wanted,
            enabled,
            auto,
            every,
            per_day,
            options_json: &opts,
            last_run_at: None::<i64>,
            last_error: None::<String>,
        })
        .await?
    };
    Ok(Json(json!({ "data": src })))
}

pub async fn agent_source_drop(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let _ = AgentItem::query().filter(AgentItem::source_id.eq(id)).delete().await;
    AgentSource::query().filter(AgentSource::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn agent_source_test(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let kind = if body.get("kind").and_then(Value::as_str) == Some("apps") {
        "apps"
    } else {
        "music"
    };
    let addr = body.get("address").and_then(Value::as_str).unwrap_or("");
    Ok(Json(json!({ "data": content::agent_test_source(kind, addr).await? })))
}

pub async fn agent_source_run(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let added = content::agent_run_source(id).await?;
    Ok(Json(json!({ "data": { "added": added } })))
}

pub async fn agent_item_accept(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let mut ids: Vec<u64> = body
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if let Some(single) = body.get("id").and_then(Value::as_u64)
        && !ids.contains(&single)
    {
        ids.push(single);
    }
    let mut published = Vec::new();
    for id in ids {
        published.push(content::publish_agent_item(id, Some(&body)).await?);
    }
    Ok(Json(json!({ "data": published })))
}

pub async fn agent_item_refuse(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let mut ids: Vec<u64> = body
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();
    if let Some(single) = body.get("id").and_then(Value::as_u64)
        && !ids.contains(&single)
    {
        ids.push(single);
    }
    for id in ids {
        if let Some(mut item) = AgentItem::find(id).await? {
            let k = item.kind.clone();
            let n = item.name.clone();
            let u = item.url.clone();
            update!(item { state: "refused" }).await?;
            let _ = content::agent_learn(&k, &n, &u, false).await;
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn agent_item_again(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let publish_now = body.get("publish").and_then(j_bool).unwrap_or(false);
    let mut out = Vec::new();
    if let Some(arr) = body.get("ids").and_then(Value::as_array) {
        for v in arr {
            if let Some(id) = v.as_u64()
                && let Some(mut item) = AgentItem::find(id).await?
            {
                if publish_now {
                    out.push(content::publish_agent_item(id, None).await?);
                } else {
                    update!(item { state: "waiting" }).await?;
                    out.push(json!({ "id": id, "state": "waiting" }));
                }
            }
        }
    }
    Ok(Json(json!({ "data": out })))
}

pub async fn agent_model_status(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": content::agent_model_status().await? })))
}

pub async fn agent_model_update(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let action = body.get("action").and_then(Value::as_str).unwrap_or("");
    let model = body.get("model").and_then(Value::as_str).unwrap_or("auto");
    let endpoint = body.get("endpoint").and_then(Value::as_str);
    Ok(Json(
        json!({ "data": content::agent_model_update(action, model, endpoint).await? }),
    ))
}

// ── Notices, Knowledge, Tickets, Stats & System ────────────────────────────

pub async fn notice_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = Notice::query().order_by(Notice::id.desc()).get().await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn notice_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let title = body.get("title").and_then(Value::as_str).unwrap_or("اطلاعیه");
    let content = body.get("content").and_then(Value::as_str).unwrap_or("");
    let show = body.get("show").and_then(j_bool).unwrap_or(true);
    let target_email = body
        .get("target_email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let img_url = body.get("img_url").and_then(Value::as_str).map(ToOwned::to_owned);
    let tags = body.get("tags").map(Value::to_string).unwrap_or_else(|| "[]".into());
    let row = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut n = Notice::find_or_fail(id).await?;
        update!(n {
            title,
            content,
            img_url,
            tags: &tags,
            show,
            target_email,
        })
        .await?;
        n
    } else {
        create!(Notice {
            title,
            content,
            img_url,
            tags: &tags,
            show,
            target_email,
        })
        .await?
    };
    Ok(Json(json!({ "data": row })))
}

pub async fn notice_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    Notice::query().filter(Notice::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn knowledge_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = KnowledgeArticle::query()
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.desc())
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn knowledge_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let title = body.get("title").and_then(Value::as_str).unwrap_or("راهنما");
    let category = body.get("category").and_then(Value::as_str).unwrap_or("عمومی");
    let language = body.get("language").and_then(Value::as_str).unwrap_or("fa-IR");
    let body_text = body.get("body").and_then(Value::as_str).unwrap_or("");
    let show = body.get("show").and_then(j_bool).unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
    let art = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut a = KnowledgeArticle::find_or_fail(id).await?;
        update!(a {
            language,
            category,
            title,
            body: body_text,
            sort,
            show,
        })
        .await?;
        a
    } else {
        create!(KnowledgeArticle {
            language,
            category,
            title,
            body: body_text,
            sort,
            show,
        })
        .await?
    };
    Ok(Json(json!({ "data": art })))
}

pub async fn knowledge_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    KnowledgeArticle::query()
        .filter(KnowledgeArticle::id.eq(id))
        .delete()
        .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn ticket_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    if let Some(id) = q.get("id").and_then(|s| s.parse::<u64>().ok()) {
        let t = Ticket::find_or_fail(id).await?;
        let msgs = TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(id))
            .order_by(TicketMessage::id.asc())
            .get()
            .await?;
        return Ok(Json(json!({ "data": { "ticket": t, "message": msgs } })));
    }
    let rows = Ticket::query().order_by(Ticket::id.desc()).limit(200).get().await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn ticket_reply(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let msg = body
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "پیام الزامی است."))?;
    let ticket = Ticket::find_or_fail(id).await?;
    if ticket.closed {
        return Err(laravel::abort_with(422, "تیکت بسته شده است."));
    }
    create!(TicketMessage {
        ticket_id: id,
        user_id: admin.user.id,
        message: msg,
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn ticket_close(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut ticket = Ticket::find_or_fail(id).await?;
    update!(ticket { closed: true }).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn stat_override(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": platform::stat_overview().await? })))
}

pub async fn stat_order(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": platform::stat_order_series().await? })))
}

pub async fn stat_server_today(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    Ok(Json(json!({ "data": platform::stat_server_rank(today).await? })))
}

pub async fn server_traffic_top15(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let days = q
        .get("days")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .clamp(1, 90);
    let now = laravel::now().timestamp().as_second();
    let since = (now - now % 86400) - (days - 1) * 86400;
    Ok(Json(json!({ "data": platform::stat_server_rank_since(since).await? })))
}

pub async fn stat_server_last(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let yesterday = (now - now % 86400) - 86400;
    Ok(Json(json!({ "data": platform::stat_server_rank(yesterday).await? })))
}

pub async fn stat_user_today(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let days = q
        .get("days")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .clamp(1, 90);
    let now = laravel::now().timestamp().as_second();
    let since = (now - now % 86400) - (days - 1) * 86400;
    Ok(Json(json!({ "data": platform::stat_user_rank(since).await? })))
}

pub async fn stat_user_last(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let yesterday = (now - now % 86400) - 86400;
    Ok(Json(json!({ "data": platform::stat_user_rank(yesterday).await? })))
}

pub async fn stat_user_history(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let uid = q.get("user_id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let rows = crate::models::TrafficLog::query()
        .filter(crate::models::TrafficLog::user_id.eq(uid))
        .order_by(crate::models::TrafficLog::day.desc())
        .limit(90)
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn system_status(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": logging::queue_and_system_metrics().await? })))
}

pub async fn system_logs(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(logging::query_system_logs(&q).await?))
}

pub async fn system_clear_logs(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    let target = body
        .as_ref()
        .and_then(|b| b.get("target").and_then(Value::as_str))
        .unwrap_or("system");
    let older_than_days = body
        .as_ref()
        .and_then(|b| b.get("older_than_days").and_then(Value::as_i64));
    let removed = logging::clear_logs(target, older_than_days).await?;
    Ok(Json(json!({ "data": true, "removed": removed })))
}

pub async fn system_mail_logs(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(logging::query_mail_logs(&q).await?))
}

pub async fn system_log_files(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let file = q.get("file").map(String::as_str);
    let lines = q.get("lines").and_then(|s| s.parse::<usize>().ok()).unwrap_or(120);
    Ok(Json(json!({ "data": logging::tail_log_files(file, lines).await? })))
}

pub async fn system_clear_cache(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    cache::flush().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn system_queue_stats(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let metrics = logging::queue_and_system_metrics().await?;
    Ok(Json(json!({
        "data": {
            "queue_driver": metrics["stack"]["queue"],
            "redis_ok": metrics["stack"]["redis_ok"],
            "queue_depths": metrics["queue_depths"],
            "failed_jobs": metrics["failed_jobs"],
            "status": metrics["horizon"],
        }
    })))
}

pub async fn system_queue_workload(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let metrics = logging::queue_and_system_metrics().await?;
    let default_depth = metrics["queue_depths"]["default"].as_i64().unwrap_or(0);
    let high_depth = metrics["queue_depths"]["high"].as_i64().unwrap_or(0);
    Ok(Json(json!({
        "data": [
            { "name": "redis:high", "length": high_depth, "processes": 4 },
            { "name": "redis:default", "length": default_depth, "processes": 4 },
        ]
    })))
}

pub async fn system_queue_masters(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let metrics = logging::queue_and_system_metrics().await?;
    Ok(Json(json!({
        "data": {
            "irboard-queue": {
                "status": if metrics["horizon"].as_bool().unwrap_or(false) { "running" } else { "degraded" },
                "connection": metrics["stack"]["queue"],
                "supervisors": ["high", "default"],
            }
        }
    })))
}

pub async fn system_node_ports(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let nodes = Node::query().order_by(Node::port.asc()).get().await?;
    let rows: Vec<Value> = nodes
        .into_iter()
        .map(|n| json!({ "id": n.id, "name": n.name, "protocol": n.protocol, "host": n.host, "port": n.port, "enabled": n.enabled }))
        .collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn notice_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut n = Notice::find_or_fail(id).await?;
    let next = body.get("show").and_then(j_bool).unwrap_or(!n.show);
    update!(n { show: next }).await?;
    Ok(Json(json!({ "data": true, "show": next })))
}

pub async fn knowledge_categories(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = KnowledgeArticle::query().get().await?;
    let cats: BTreeSet<String> = rows.into_iter().map(|a| a.category).collect();
    Ok(Json(json!({ "data": cats })))
}

pub async fn knowledge_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut a = KnowledgeArticle::find_or_fail(id).await?;
    let next = body.get("show").and_then(j_bool).unwrap_or(!a.show);
    update!(a { show: next }).await?;
    Ok(Json(json!({ "data": true, "show": next })))
}

pub async fn knowledge_sort(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(ids) = body.get("knowledge_ids").and_then(Value::as_array) {
        for (idx, val) in ids.iter().enumerate() {
            if let Some(id) = val.as_u64()
                && let Some(mut a) = KnowledgeArticle::find(id).await?
            {
                update!(a { sort: idx as i32 }).await?;
            }
        }
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn product_item_update(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut item = ProductItem::find_or_fail(id).await?;
    if let Some(data) = body.get("data") {
        let sealed = content::seal_json(data)?;
        update!(item { sealed_data: &sealed }).await?;
    }
    if let Some(st) = body.get("status").and_then(Value::as_i64) {
        update!(item { status: st as i32 }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn product_item_drop(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    ProductItem::query().filter(ProductItem::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn music_stats(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let tracks = MusicTrack::query().get().await?;
    let sections = MusicSection::query().get().await?.len();
    let total_plays: i64 = tracks.iter().map(|t| t.play_count).sum();
    let total_likes: i64 = tracks.iter().map(|t| t.like_count).sum();
    let total_downloads: i64 = tracks.iter().map(|t| t.download_count).sum();
    Ok(Json(json!({
        "data": {
            "tracks": tracks.len(),
            "sections": sections,
            "plays": total_plays,
            "likes": total_likes,
            "downloads": total_downloads,
        }
    })))
}

pub async fn music_section_sort(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    if let Some(ids) = body.get("ids").and_then(Value::as_array) {
        for (idx, val) in ids.iter().enumerate() {
            if let Some(id) = val.as_u64()
                && let Some(mut s) = MusicSection::find(id).await?
            {
                update!(s { sort: idx as i32 }).await?;
            }
        }
        content::bump_music_rev().await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn music_track_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut track = MusicTrack::find_or_fail(id).await?;
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&track.title)
        .to_owned();
    let artist = body
        .get("artist")
        .and_then(Value::as_str)
        .unwrap_or(&track.artist)
        .to_owned();
    let album = body
        .get("album")
        .and_then(Value::as_str)
        .unwrap_or(&track.album)
        .to_owned();
    let show = body.get("show").and_then(j_bool).unwrap_or(track.show);
    let lyrics = if body.get("lyrics").is_some() {
        body.get("lyrics").and_then(Value::as_str).map(ToOwned::to_owned)
    } else {
        track.lyrics.clone()
    };
    update!(track {
        title: &title,
        artist: &artist,
        album: &album,
        show,
        lyrics,
    })
    .await?;
    content::bump_music_rev().await?;
    Ok(Json(json!({ "data": track })))
}

pub async fn music_upload_cancel(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body
        .get("upload_id")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(mut up) = crate::models::MusicUpload::first_where(crate::models::MusicUpload::upload_id.eq(uid)).await?
    {
        let _ = storage::delete(&up.temp_path).await;
        update!(up { status: "cancelled" }).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn agent_settings_save(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    for key in [
        "agent_notify",
        "agent_ai_enable",
        "agent_ai_learn",
        "agent_ai_min_score",
    ] {
        if let Some(v) = body.get(key) {
            let s = match v {
                Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
                Value::String(st) => st.clone(),
                other => other.to_string(),
            };
            settings::set(key, s).await?;
        }
    }
    if body.get("reset_brain").and_then(j_bool).unwrap_or(false) {
        let _ = settings::set("agent_brain_music", "{}").await;
        let _ = settings::set("agent_brain_apps", "{}").await;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn device_identity_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let profiles = UserProfile::query()
        .filter(UserProfile::device_count.gt(0))
        .order_by(UserProfile::device_count.desc())
        .limit(100)
        .get()
        .await?;
    let users: BTreeMap<u64, String> = User::query()
        .get()
        .await?
        .into_iter()
        .map(|u| (u.id, u.email))
        .collect();
    let rows: Vec<Value> = profiles
        .into_iter()
        .map(|p| {
            json!({
                "user_id": p.user_id,
                "email": users.get(&p.user_id).cloned().unwrap_or_default(),
                "banned": p.banned,
                "device_count": p.device_count,
                "devices": serde_json::from_str::<Value>(&p.device_ids).unwrap_or_else(|_| json!([])),
            })
        })
        .collect();
    let total = rows.len();
    Ok(Json(json!({ "data": rows, "total": total })))
}

pub async fn card_receipt_download(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Response> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let id = q.get("id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let cp = CardPayment::find_or_fail(id).await?;
    let path = cp.receipt_path.ok_or_else(|| laravel::abort(404))?;
    let bytes = storage::get(&path)
        .await
        .map_err(|_| laravel::abort(404))?
        .as_ref()
        .to_vec();
    Ok(Response::new(bytes).with_header("Content-Type", "application/octet-stream"))
}

pub async fn payment_proxy_check(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::payment_proxy_check().await? })))
}

pub async fn payment_health(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": commerce::payment_health_check().await? })))
}

pub async fn payment_check_pending(
    headers: HeaderMap,
    body: Option<axum::Json<Value>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    Ok(Json(json!({ "data": commerce::check_pending_payments().await? })))
}

pub async fn bot_channel_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = BotChannel::query().order_by(BotChannel::id.asc()).get().await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn bot_channel_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let chat_id = body
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| laravel::abort_with(422, "شناسه کانال الزامی است."))?;
    let title = body.get("title").and_then(Value::as_str).unwrap_or("کانال").trim();
    let invite_link = body.get("invite_link").and_then(Value::as_str).unwrap_or("").trim();
    let enabled = body.get("enabled").and_then(j_bool).unwrap_or(true);
    let ch = if let Some(id) = body.get("id").and_then(Value::as_u64) {
        let mut row = BotChannel::find_or_fail(id).await?;
        update!(row {
            chat_id,
            title,
            invite_link,
            enabled,
        })
        .await?;
        row
    } else {
        create!(BotChannel {
            chat_id,
            title,
            invite_link,
            enabled,
        })
        .await?
    };
    Ok(Json(json!({ "data": ch })))
}

pub async fn bot_channel_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    BotChannel::query().filter(BotChannel::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn agent_inspect_package(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let bytes = if let Some(b64) = body.get("data_base64").and_then(Value::as_str) {
        BASE64_STANDARD
            .decode(b64.trim())
            .map_err(|_| laravel::abort_with(422, "دادهٔ base64 معتبر نیست."))?
    } else if let Some(raw_url) = body.get("url").and_then(Value::as_str) {
        let url = content::validate_public_https_url(raw_url, true)?;
        let resp = laravel::http::client::get(&url)
            .await
            .map_err(|_| laravel::abort_with(502, "دریافت فایل نصب ممکن نشد."))?;
        if !resp.successful() {
            return Err(laravel::abort_with(502, "دانلود فایل ناموفق بود."));
        }
        resp.bytes().to_vec()
    } else {
        return Err(laravel::abort_with(422, "فایل یا نشانی اینترنتی الزامی است."));
    };
    let Some(parsed) = media_meta::parse_package_bytes(&bytes) else {
        return Err(laravel::abort_with(422, "فرمت فایل نصب (APK/EXE/MSI) معتبر نیست."));
    };
    Ok(Json(json!({ "data": parsed.to_json() })))
}

pub async fn system_backup(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    Ok(Json(json!({ "data": platform::send_scheduled_backup().await? })))
}

pub async fn music_track_probe(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let raw_url = body.get("url").and_then(Value::as_str).unwrap_or("");
    let url = content::validate_public_https_url(raw_url, true)?;
    Ok(Json(json!({ "data": content::probe_external_url(&url).await? })))
}

pub async fn music_track_change(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let ids: Vec<u64> = body
        .get("ids")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).filter(|&id| id > 0).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return Err(laravel::abort_with(422, "لیست شناسه‌های ترک الزامی است."));
    }
    let show = body.get("show").and_then(j_bool);
    let add_section = body.get("add_section").and_then(Value::as_u64).filter(|&s| s > 0);
    let remove_section = body.get("remove_section").and_then(Value::as_u64).filter(|&s| s > 0);
    let mut updated = 0usize;
    for id in ids {
        let Some(mut track) = MusicTrack::find(id).await? else {
            continue;
        };
        if let Some(vis) = show {
            update!(track { show: vis }).await?;
        }
        if let Some(sid) = add_section
            && MusicSection::find(sid).await?.is_some()
            && MusicSectionTrack::query()
                .filter(MusicSectionTrack::section_id.eq(sid) & MusicSectionTrack::track_id.eq(track.id))
                .first()
                .await?
                .is_none()
        {
            let _ = create!(MusicSectionTrack {
                section_id: sid,
                track_id: track.id,
                sort: 0_i32,
            })
            .await?;
        }
        if let Some(sid) = remove_section {
            let _ = MusicSectionTrack::query()
                .filter(MusicSectionTrack::section_id.eq(sid) & MusicSectionTrack::track_id.eq(track.id))
                .delete()
                .await?;
        }
        updated += 1;
    }
    if updated > 0 {
        content::bump_music_rev().await?;
    }
    Ok(Json(json!({ "data": { "updated": updated } })))
}

pub async fn stat_ranking(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    let start_at = q
        .get("start_at")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|ts| ts - ts.rem_euclid(86400))
        .unwrap_or(today);
    let kind = q.get("type").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    let data = match kind.as_str() {
        "user" | "users" | "user_today" | "user_last" => platform::stat_user_rank(start_at).await?,
        _ => platform::stat_server_rank_since(start_at).await?,
    };
    Ok(Json(json!({ "data": data })))
}

pub async fn stat_record(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    let start_at = q
        .get("start_at")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(today - 29 * 86400);
    let end_at = q.get("end_at").and_then(|s| s.parse::<i64>().ok()).unwrap_or(now);
    let kind = q.get("type").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    let rows = DailyStat::query()
        .filter(DailyStat::day.ge(start_at) & DailyStat::day.le(end_at))
        .order_by(DailyStat::day.asc())
        .get()
        .await?;
    let mut out = Vec::new();
    for r in rows {
        match kind.as_str() {
            "paid_total" => out.push(json!({ "type": "مبلغ پرداختی", "date": r.day, "value": r.paid_total })),
            "paid_count" => out.push(json!({ "type": "تعداد پرداخت", "date": r.day, "value": r.paid_count })),
            "order_total" => out.push(json!({ "type": "مبلغ سفارش", "date": r.day, "value": r.order_total })),
            "order_count" => out.push(json!({ "type": "تعداد سفارش", "date": r.day, "value": r.order_count })),
            "commission_total" => {
                out.push(json!({ "type": "مبلغ کمیسیون", "date": r.day, "value": r.commission_total }))
            }
            "commission_count" => {
                out.push(json!({ "type": "تعداد کمیسیون", "date": r.day, "value": r.commission_count }))
            }
            "register_count" => out.push(json!({ "type": "ثبت‌نام", "date": r.day, "value": r.register_count })),
            "invite_count" => out.push(json!({ "type": "دعوت", "date": r.day, "value": r.invite_count })),
            "transfer_used_total" => {
                out.push(json!({ "type": "ترافیک مصرفی", "date": r.day, "value": r.transfer_used_total }))
            }
            _ => out.push(json!({
                "id": r.id,
                "day": r.day,
                "order_count": r.order_count,
                "order_total": r.order_total,
                "commission_count": r.commission_count,
                "commission_total": r.commission_total,
                "paid_count": r.paid_count,
                "paid_total": r.paid_total,
                "register_count": r.register_count,
                "invite_count": r.invite_count,
                "transfer_used_total": r.transfer_used_total,
            })),
        }
    }
    Ok(Json(json!({ "data": out })))
}

fn load_default_theme_config() -> Value {
    if let Ok(raw) = std::fs::read_to_string("public/theme/default/config.json")
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
        && val.get("configs").and_then(Value::as_array).is_some()
    {
        return val;
    }
    json!({
        "name": "default",
        "description": "پوسته پیش‌فرض Umi آیاربرد",
        "version": "1.7.5",
        "configs": [
            { "field_name": "theme_color", "field_type": "select", "label": "رنگ قالب", "default_value": "default" },
            { "field_name": "background_url", "field_type": "input", "label": "نشانی پس‌زمینه", "default_value": "" },
            { "field_name": "theme_sidebar", "field_type": "select", "label": "حالت منو", "default_value": "light" },
            { "field_name": "theme_header", "field_type": "select", "label": "حالت هدر", "default_value": "dark" },
            { "field_name": "custom_html", "field_type": "textarea", "label": "HTML سفارشی", "default_value": "" }
        ]
    })
}

fn known_themes() -> BTreeMap<&'static str, Value> {
    let mut map = BTreeMap::new();
    map.insert("default", load_default_theme_config());
    map.insert(
        "irboard",
        json!({
            "name": "Irboard React",
            "description": "پوسته اصلی مدرن و راست‌چین آیاربرد",
            "version": "2.0.0",
            "configs": [
                { "field_name": "theme_sidebar", "field_type": "select", "label": "حالت منو", "default_value": "light" },
                { "field_name": "theme_header", "field_type": "select", "label": "حالت هدر", "default_value": "light" },
                { "field_name": "theme_color", "field_type": "select", "label": "رنگ قالب", "default_value": "default" },
                { "field_name": "background_url", "field_type": "input", "label": "نشانی پس‌زمینه", "default_value": "" },
                { "field_name": "custom_html", "field_type": "textarea", "label": "HTML سفارشی", "default_value": "" }
            ]
        }),
    );
    map.insert(
        "v2board",
        json!({
            "name": "V2Board Classic",
            "description": "پوسته سازگار با تنظیمات کلاسیک V2Board",
            "version": "1.7.4",
            "configs": [
                { "field_name": "theme_sidebar", "field_type": "select", "label": "حالت منو", "default_value": "light" },
                { "field_name": "theme_header", "field_type": "select", "label": "حالت هدر", "default_value": "light" },
                { "field_name": "theme_color", "field_type": "select", "label": "رنگ قالب", "default_value": "default" },
                { "field_name": "background_url", "field_type": "input", "label": "نشانی پس‌زمینه", "default_value": "" }
            ]
        }),
    );
    map
}

fn validate_theme_name(name: &str) -> laravel::Result<&'static str> {
    match name.trim() {
        "default" => Ok("default"),
        "irboard" => Ok("irboard"),
        "v2board" => Ok("v2board"),
        _ => Err(laravel::abort_with(422, "نام قالب معتبر نیست.")),
    }
}

pub async fn theme_get_themes(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let active = settings::get_or("frontend_theme", "default").await?;
    let themes = known_themes();
    Ok(Json(json!({
        "data": {
            "themes": themes,
            "active": active,
        }
    })))
}

pub async fn theme_get_config(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = validate_theme_name(body.get("name").and_then(Value::as_str).unwrap_or(""))?;
    let raw = settings::get_or(&format!("theme_config:{name}"), "{}").await?;
    let mut merged = serde_json::Map::new();
    if let Some(schema) = known_themes().get(name)
        && let Some(fields) = schema.get("configs").and_then(Value::as_array)
    {
        for field in fields {
            if let Some(fname) = field.get("field_name").and_then(Value::as_str) {
                let def = field
                    .get("default_value")
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
                merged.insert(fname.to_owned(), def);
            }
        }
    }
    if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&raw) {
        for (k, v) in saved {
            merged.insert(k, v);
        }
    }
    Ok(Json(json!({ "data": Value::Object(merged) })))
}

pub async fn theme_save_config(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = validate_theme_name(body.get("name").and_then(Value::as_str).unwrap_or(""))?;
    let cfg_val = match body.get("config") {
        Some(Value::Object(obj)) => Value::Object(obj.clone()),
        Some(Value::String(s)) => {
            let decoded = BASE64_STANDARD
                .decode(s.trim())
                .map_err(|_| laravel::abort_with(422, "پیکربندی base64 قالب نامعتبر است."))?;
            let val: Value = serde_json::from_slice(&decoded)
                .map_err(|_| laravel::abort_with(422, "ساختار JSON قالب نامعتبر است."))?;
            if !val.is_object() {
                return Err(laravel::abort_with(422, "پیکربندی قالب باید یک آبجکت باشد."));
            }
            val
        }
        _ => return Err(laravel::abort_with(422, "پیکربندی قالب الزامی است.")),
    };
    let serialized = serde_json::to_string(&cfg_val).unwrap_or_else(|_| "{}".to_owned());
    settings::set(&format!("theme_config:{name}"), serialized).await?;
    Ok(Json(json!({ "data": cfg_val })))
}

pub async fn user_bulk_delete(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let Some(filters) = body.get("filter").and_then(Value::as_array).filter(|a| !a.is_empty()) else {
        return Err(laravel::abort_with(
            422,
            "برای حذف گروهی، حداقل یک فیلتر معتبر الزامی است.",
        ));
    };
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let users = User::query().get().await?;
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();
    let subs: BTreeMap<u64, Subscription> = Subscription::query()
        .get()
        .await?
        .into_iter()
        .map(|s| (s.user_id, s))
        .collect();
    let balances = load_balance_map().await?;
    let now = laravel::now().timestamp().as_second();

    let mut matched_ids = Vec::new();
    for u in users {
        if u.id == admin.user.id || admins.contains(&u.id) {
            continue;
        }
        let prof = profiles.get(&u.id);
        let sub = subs.get(&u.id);
        let bal = *balances.get(&u.id).unwrap_or(&0);
        let mut matches_all = true;
        for f in filters {
            let key = f.get("key").and_then(Value::as_str).unwrap_or("").trim();
            let cond = f.get("condition").and_then(Value::as_str).unwrap_or("=").trim();
            let raw_val = f.get("value");
            let val_str = raw_val
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let val_i64 = raw_val.and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
            let ok = match key {
                "id" => val_i64.is_some_and(|n| cmp_i64(u.id as i64, cond, n)),
                "email" => cmp_str(&u.email, cond, &val_str),
                "banned" => {
                    let b = prof.is_some_and(|p| p.banned) as i64;
                    val_i64.is_some_and(|n| cmp_i64(b, cond, n))
                }
                "expired_at" => {
                    let exp = sub.map(|s| s.expires).unwrap_or(0);
                    val_i64.is_some_and(|n| cmp_i64(exp, cond, n))
                }
                "expired" => {
                    let is_exp = sub.is_some_and(|s| s.expires > 0 && s.expires < now);
                    is_exp == (val_str == "1" || val_str.eq_ignore_ascii_case("true"))
                }
                "plan_id" => {
                    let pid = sub.map(|s| s.plan_id as i64).unwrap_or(0);
                    val_i64.is_some_and(|n| cmp_i64(pid, cond, n))
                }
                "balance" => val_i64.is_some_and(|n| cmp_i64(bal, cond, n)),
                "invite_user_id" => {
                    let inv = prof.and_then(|p| p.invite_user_id).unwrap_or(0);
                    val_i64.is_some_and(|n| cmp_i64(inv, cond, n))
                }
                _ => return Err(laravel::abort_with(422, "فیلتر حذف گروهی نامعتبر است.")),
            };
            if !ok {
                matches_all = false;
                break;
            }
        }
        if matches_all {
            matched_ids.push(u.id);
        }
    }

    let mut deleted = 0usize;
    for uid in matched_ids {
        if platform::drop_user(admin.user.id, uid).await.is_ok() {
            deleted += 1;
        }
    }
    Ok(Json(json!({ "data": deleted })))
}

fn cmp_i64(lhs: i64, cond: &str, rhs: i64) -> bool {
    match cond {
        "=" | "==" => lhs == rhs,
        "!=" | "<>" => lhs != rhs,
        ">" => lhs > rhs,
        ">=" => lhs >= rhs,
        "<" => lhs < rhs,
        "<=" => lhs <= rhs,
        _ => false,
    }
}

fn cmp_str(lhs: &str, cond: &str, rhs: &str) -> bool {
    let l = lhs.to_ascii_lowercase();
    let r = rhs.to_ascii_lowercase();
    match cond {
        "=" | "==" => l == r,
        "!=" | "<>" => l != r,
        "~" | "like" | "LIKE" => l.contains(&r),
        _ => false,
    }
}

pub async fn user_set_invite(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let user_id = body
        .get("user_id")
        .or_else(|| body.get("id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if user_id == 0 {
        return Err(laravel::abort_with(422, "شناسه کاربر الزامی است."));
    }
    let _user = User::find_or_fail(user_id).await?;
    let inviter_id = if let Some(raw_id) = body.get("invite_user_id") {
        if raw_id.is_null() {
            None
        } else {
            let id = raw_id.as_u64().unwrap_or(0);
            if id == 0 { None } else { Some(id) }
        }
    } else if let Some(email) = body.get("invite_email").and_then(Value::as_str) {
        let email = email.trim().to_ascii_lowercase();
        if email.is_empty() {
            None
        } else {
            let inviter = User::first_where(User::email.eq(&email))
                .await?
                .ok_or_else(|| laravel::abort_with(404, "کاربر دعوت‌کننده یافت نشد."))?;
            Some(inviter.id)
        }
    } else {
        return Err(laravel::abort_with(422, "شناسه یا ایمیل معرف الزامی است."));
    };
    if let Some(inv_id) = inviter_id {
        if inv_id == user_id {
            return Err(laravel::abort_with(422, "کاربر نمی‌تواند معرف خودش باشد."));
        }
        let _inviter = User::find_or_fail(inv_id).await?;
    }
    let mut prof = auth_api::ensure_profile(user_id).await?;
    update!(prof {
        invite_user_id: inviter_id.map(|id| id as i64),
    })
    .await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn server_config_status(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let force_https = settings::get_or("force_https", "0").await?;
    let proxy_enable = settings::get_bool("payment_proxy_enable", false).await?;
    let proxy_url = settings::get_or("payment_proxy_url", "").await?;
    let proxy_secret = settings::get_or("payment_proxy_secret", "").await?;
    let trusted = std::env::var("TRUSTED_PROXIES").unwrap_or_else(|_| "127.0.0.1,::1".to_owned());
    let has_trusted = !trusted.trim().is_empty();
    let cfg = laravel::config();
    let db_ok = cfg.database.default.eq_ignore_ascii_case("sqlite");
    let redis_ok = cfg.cache.default.eq_ignore_ascii_case("redis");
    let masked_secret = if proxy_secret.len() > 4 {
        format!("***{}", &proxy_secret[proxy_secret.len() - 4..])
    } else if !proxy_secret.is_empty() {
        "***".to_owned()
    } else {
        String::new()
    };

    let items = json!({
        "force_https": {
            "current": force_https,
            "expected": "0",
            "ok": force_https == "0",
            "label": "Force HTTPS",
            "desc": "برای کارکرد API پشت Nginx/تونل باید 0 باشد",
        },
        "trust_proxies": {
            "current": trusted,
            "expected": "127.0.0.1,::1",
            "ok": has_trusted,
            "label": "Trust Proxies",
            "desc": "لیست پروکسی‌های مورد اعتماد برای هدرهای X-Forwarded",
        },
        "sqlite_wal": {
            "current": cfg.database.default,
            "expected": "sqlite",
            "ok": db_ok,
            "label": "SQLite WAL",
            "desc": "دیتابیس بومی SQLite در حالت WAL با foreign_keys فعال",
        },
        "redis_stack": {
            "current": format!("cache={} queue={}", cfg.cache.default, cfg.queue.default),
            "expected": "redis",
            "ok": redis_ok,
            "label": "Redis Cache/Session/Queue",
            "desc": "پشتهٔ کش، نشست و صف در دیتابیس‌های مجزای Redis",
        },
        "payment_proxy": {
            "enabled": proxy_enable,
            "url": proxy_url,
            "secret": masked_secret,
            "label": "Payment Proxy",
            "desc": "پروکسی پرداخت برای محافظت از نشانی سرور اصلی",
        },
    });
    let all_ok = force_https == "0" && has_trusted && db_ok;
    Ok(Json(json!({
        "data": {
            "status": if all_ok { "ok" } else { "needs_fix" },
            "agent_alive": true,
            "agent_updated": laravel::now().timestamp().as_second(),
            "items": items,
        }
    })))
}

pub async fn server_config_apply(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let target = body.get("target").and_then(Value::as_str).unwrap_or("all");
    let mut results = serde_json::Map::new();
    if target == "all" || target == "force_https" {
        settings::set("force_https", "0").await?;
        results.insert("force_https".into(), json!("applied"));
    }
    if target == "all" || target == "payment_proxy" {
        if let Some(url) = body.get("proxy_url").and_then(Value::as_str) {
            settings::set("payment_proxy_url", url.trim()).await?;
        }
        if let Some(enable) = body.get("proxy_enable").and_then(j_bool) {
            settings::set("payment_proxy_enable", if enable { "1" } else { "0" }).await?;
        }
        results.insert("payment_proxy".into(), json!("applied"));
    }
    let _ = cache::forget(crate::http::middleware::secure_path::SECURE_PATH_CACHE_KEY).await;
    results.insert("cache".into(), json!("cleared"));
    Ok(Json(json!({
        "data": {
            "results": Value::Object(results),
            "agent_pending": false,
            "message": "تنظیمات با موفقیت اعمال شد.",
        }
    })))
}

struct MultipartPart {
    name: String,
    filename: Option<String>,
    data: Vec<u8>,
}

fn parse_multipart_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed
            .strip_prefix("boundary=")
            .or_else(|| trimmed.strip_prefix("BOUNDARY="))
        {
            let cleaned = val.trim().trim_matches('"');
            if !cleaned.is_empty() {
                return Some(cleaned.to_owned());
            }
        }
    }
    None
}

fn parse_multipart_body(body: &[u8], boundary: &str) -> Vec<MultipartPart> {
    let delim = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut pos = 0usize;
    while let Some(idx) = find_bytes(&body[pos..], &delim) {
        let start = pos + idx + delim.len();
        if body[start..].starts_with(b"--") {
            break;
        }
        let content_start = if body[start..].starts_with(b"\r\n") {
            start + 2
        } else if body[start..].starts_with(b"\n") {
            start + 1
        } else {
            start
        };
        let Some(next_idx) = find_bytes(&body[content_start..], &delim) else {
            break;
        };
        let mut chunk = &body[content_start..content_start + next_idx];
        if chunk.ends_with(b"\r\n") {
            chunk = &chunk[..chunk.len() - 2];
        } else if chunk.ends_with(b"\n") {
            chunk = &chunk[..chunk.len() - 1];
        }
        let (hdr_bytes, data_bytes, _) = if let Some(h) = find_bytes(chunk, b"\r\n\r\n") {
            (&chunk[..h], &chunk[h + 4..], 4)
        } else if let Some(h) = find_bytes(chunk, b"\n\n") {
            (&chunk[..h], &chunk[h + 2..], 2)
        } else {
            pos = content_start + next_idx;
            continue;
        };
        let headers_str = String::from_utf8_lossy(hdr_bytes);
        let mut name = String::new();
        let mut filename = None;
        for line in headers_str.lines() {
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("content-disposition:") {
                for kv in line.split(';') {
                    let kv = kv.trim();
                    if let Some(v) = kv.strip_prefix("name=") {
                        name = v.trim_matches('"').to_owned();
                    } else if let Some(v) = kv.strip_prefix("filename=") {
                        filename = Some(v.trim_matches('"').to_owned());
                    }
                }
            }
        }
        if !name.is_empty() {
            parts.push(MultipartPart {
                name,
                filename,
                data: data_bytes.to_vec(),
            });
        }
        pos = content_start + next_idx;
    }
    parts
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "app".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_human_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub async fn appstore_upload_app(request: laravel::http::Request) -> laravel::Result<Json<Value>> {
    let http_req = request.into_http();
    let (parts, body) = http_req.into_parts();
    let _admin = auth_api::require_admin(&parts.headers, None).await?;
    let ct = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let boundary = parse_multipart_boundary(ct)
        .ok_or_else(|| laravel::abort_with(422, "درخواست باید از نوع multipart/form-data باشد."))?;
    let raw = axum::body::to_bytes(body, 128 * 1024 * 1024)
        .await
        .map_err(|_| laravel::abort_with(413, "حجم فایل ارسالی بیش از حد مجاز است."))?;
    let fields = parse_multipart_body(&raw, &boundary);
    let file_part = fields
        .iter()
        .find(|p| p.name == "file")
        .ok_or_else(|| laravel::abort_with(422, "فایل نصبی معتبر ارسال نشد."))?;
    if file_part.data.is_empty() {
        return Err(laravel::abort_with(422, "فایل ارسالی خالی است."));
    }
    let parsed = media_meta::parse_package_bytes(&file_part.data)
        .ok_or_else(|| laravel::abort_with(422, "این فایل نصب‌کنندهٔ معتبر APK، EXE یا MSI نیست."))?;
    if parsed.kind == "apk" && parsed.signer_sha256.is_none() {
        return Err(laravel::abort_with(
            422,
            "این فایل APK امضای دیجیتال ندارد و روی گوشی نصب نمی‌شود.",
        ));
    }

    let orig_name = file_part.filename.as_deref().unwrap_or("app");
    let display_name = parsed.name.clone().unwrap_or_else(|| orig_name.to_owned());
    let version = parsed.version.clone().unwrap_or_else(|| {
        if parsed.version_code > 0 {
            parsed.version_code.to_string()
        } else {
            "1.0.0".to_owned()
        }
    });
    let platform = if parsed.kind == "apk" { "android" } else { "windows" };
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(&file_part.data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let safe_slug = sanitize_slug(&display_name);
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
        .take(24)
        .collect();
    let short_hash = &digest[..10];
    let file_name = if safe_ver.is_empty() {
        format!("{safe_slug}-{short_hash}.{}", parsed.kind)
    } else {
        format!("{safe_slug}-{safe_ver}-{short_hash}.{}", parsed.kind)
    };
    let rel_dir = std::path::Path::new("public/store");
    tokio::fs::create_dir_all(rel_dir)
        .await
        .map_err(|e| laravel::abort_with(500, format!("ایجاد پوشه ذخیره ناموفق بود: {e}")))?;
    let dest = rel_dir.join(&file_name);
    tokio::fs::write(&dest, &file_part.data)
        .await
        .map_err(|e| laravel::abort_with(500, format!("ذخیره فایل ناموفق بود: {e}")))?;

    let download_url = format!("/store/{file_name}");
    let size_text = format_human_size(file_part.data.len());
    let app_id = fields
        .iter()
        .find(|p| p.name == "app_id")
        .and_then(|p| std::str::from_utf8(&p.data).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let apply_now = fields
        .iter()
        .find(|p| p.name == "apply")
        .and_then(|p| std::str::from_utf8(&p.data).ok())
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    let mut updated = false;
    if app_id > 0
        && apply_now
        && let Some(mut item) = AppCatalogItem::find(app_id).await?
    {
        update!(item {
            download_url: &download_url,
            version: &version,
            size: &size_text,
        })
        .await?;
        updated = true;
    }

    Ok(Json(json!({
        "data": {
            "download_url": download_url,
            "name": display_name,
            "version": version,
            "platform": platform,
            "size": size_text,
            "hash": digest,
            "updated": updated,
        }
    })))
}
