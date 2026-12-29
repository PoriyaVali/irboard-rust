use crate::models::{
    Administrator, AgentItem, AgentSource, AppBanner, AppCatalogItem, AuditLog, BotChannel, BotText, CardPayment,
    Coupon, DeviceBan, Giftcard, KnowledgeArticle, LoyaltyLog, MusicSection, MusicSectionTrack, MusicTrack, Node,
    NodeExtra, Notice, Order, OrderExtra, Payment, Plan, PlanExtra, Posting, Product, ProductDelivery, ProductItem,
    ReservedPlan, ServerGroup, ServerRoute, Subscription, Ticket, TicketMessage, TunnelMap, User, UserGroup,
    UserGroupUsage, UserNetwork, UserProfile,
};
use crate::services::{
    access, auth_api, billing, commerce, content, device, media_meta, platform, protocols, settings,
};
use axum::{
    extract::{Path as UrlPath, Query as UrlQuery},
    http::HeaderMap,
};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    hash,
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
    Ok(Json(json!({ "data": ["default"] })))
}

pub async fn config_test_mail(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    auth_api::send_plain_mail(
        &admin.user.email,
        "آزمایش ایمیل ایربورد",
        "تنظیمات ایمیل با موفقیت کار می‌کند.",
        "notify",
    )
    .await?;
    Ok(Json(json!({ "data": true })))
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
    let _ = laravel::http::client::post(&url)
        .json(json!({ "url": hook }))
        .accept_json()
        .await;
    Ok(Json(json!({ "data": true, "webhook_url": hook })))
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
    let renew = body.get("renew").and_then(Value::as_bool).unwrap_or(true);
    let carry = body.get("carry_over_days").and_then(Value::as_bool).unwrap_or(false);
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
            let _ = NodeExtra::query().filter(NodeExtra::node_id.eq(id)).delete().await;
            let _ = TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await;
            Node::query().filter(Node::id.eq(id)).delete().await?;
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
    let addon_enabled = body.get("addon_enabled").and_then(Value::as_bool).unwrap_or(false);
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
    ServerGroup::query().filter(ServerGroup::id.eq(id)).delete().await?;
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
    let enable = body.get("enable").and_then(Value::as_bool);
    let is_on = protocols::toggle_tunnel(id, enable).await?;
    Ok(Json(json!({ "data": { "id": id, "is_on": is_on } })))
}

pub async fn tunnel_unregister(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

// ── Users, Staff Tree, Loyalty, Extra Groups, Group Pricing, Device Security ──

pub async fn user_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let search = q.get("search").map(|s| s.trim().to_ascii_lowercase());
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
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let mut rows = Vec::new();
    for u in users {
        if let Some(ref s) = search
            && !s.is_empty()
            && !u.email.to_ascii_lowercase().contains(s)
            && !u.name.to_ascii_lowercase().contains(s)
        {
            continue;
        }
        let p = profiles.get(&u.id);
        let sub = subs.get(&u.id);
        let bal = billing::balance(u.id).await?;
        rows.push(json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": bal,
            "commission_balance": p.map(|x| x.commission_balance).unwrap_or(0),
            "is_admin": admins.contains(&u.id),
            "is_staff": p.map(|x| x.is_staff).unwrap_or(false),
            "banned": p.map(|x| x.banned).unwrap_or(false),
            "discount": p.map(|x| x.discount).unwrap_or(0),
            "loyalty_points": p.map(|x| x.loyalty_points).unwrap_or(0),
            "device_count": p.map(|x| x.device_count).unwrap_or(0),
            "plan_id": sub.map(|s| s.plan_id),
            "expired_at": sub.map(|s| s.expires),
            "u": sub.map(|s| s.uploaded).unwrap_or(0),
            "d": sub.map(|s| (s.used_bytes - s.uploaded).max(0)).unwrap_or(0),
            "transfer_enable": sub.map(|s| s.quota_bytes).unwrap_or(0),
            "created_at": u.created_at.as_second(),
        }));
    }
    let total = rows.len();
    Ok(Json(json!({ "data": rows, "total": total })))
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
    Ok(Json(json!({
        "data": {
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": bal,
            "profile": p,
            "subscription": sub,
        }
    })))
}

pub async fn user_update(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut user = User::find_or_fail(id).await?;
    let mut prof = auth_api::ensure_profile(id).await?;
    if let Some(pw) = body.get("password").and_then(Value::as_str).filter(|s| s.len() >= 8) {
        let hashed = hash::make(pw).await?;
        update!(user { password: hashed }).await?;
        auth_api::revoke_all_sessions(id).await?;
    }
    let banned = body.get("banned").and_then(Value::as_bool).unwrap_or(prof.banned);
    let is_staff = body.get("is_staff").and_then(Value::as_bool).unwrap_or(prof.is_staff);
    let discount = body
        .get("discount")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(prof.discount);
    let device_limit = body
        .get("device_limit")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(prof.device_limit);
    let speed_limit = body
        .get("speed_limit")
        .and_then(Value::as_i64)
        .map(|v| v as i32)
        .unwrap_or(prof.speed_limit);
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
        remarks: &remarks,
    })
    .await?;
    if banned {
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
    }
    if let Some(is_adm) = body.get("is_admin").and_then(Value::as_bool) {
        if is_adm && !Administrator::check(id).await? {
            create!(Administrator { user_id: id }).await?;
        } else if !is_adm {
            Administrator::query()
                .filter(Administrator::user_id.eq(id))
                .delete()
                .await?;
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
        let email = if count == 1 && body.get("email").and_then(Value::as_str).is_some() {
            body["email"].as_str().unwrap().trim().to_ascii_lowercase()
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
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let mut prof = auth_api::ensure_profile(id).await?;
    let next = body.get("banned").and_then(Value::as_bool).unwrap_or(!prof.banned);
    update!(prof { banned: next }).await?;
    if next {
        auth_api::revoke_all_sessions(id).await?;
    }
    Ok(Json(json!({ "data": true })))
}

pub async fn user_reset_secret(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    access::issue(id, true).await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn user_dump_csv(headers: HeaderMap, body: Option<axum::Json<Value>>) -> laravel::Result<Response> {
    let _admin = auth_api::require_admin(&headers, body.as_ref().and_then(|b| b_auth(b))).await?;
    let users = User::query().order_by(User::id.asc()).get().await?;
    let mut csv = String::from("id,name,email,created_at\n");
    for u in users {
        csv.push_str(&format!(
            "{},\"{}\",\"{}\",{}\n",
            u.id,
            u.name.replace('"', "\"\""),
            u.email,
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
    auth_api::send_plain_mail(email, subject, content, "notify").await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn user_delete_reserved(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    ReservedPlan::query().filter(ReservedPlan::id.eq(id)).delete().await?;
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
    Ok(Json(
        json!({ "data": { "points": prof.loyalty_points, "streak": prof.loyalty_streak, "logs": logs } }),
    ))
}

pub async fn user_loyalty_adjust(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    let delta = body.get("points").and_then(Value::as_i64).unwrap_or(0);
    let reason = body.get("reason").and_then(Value::as_str).unwrap_or("اصلاح مدیریت");
    let next = commerce::admin_adjust_loyalty(uid, delta, reason).await?;
    Ok(Json(json!({ "data": { "points": next } })))
}

pub async fn user_group_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let uid = q.get("user_id").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let grants = UserGroup::query().filter(UserGroup::user_id.eq(uid)).get().await?;
    Ok(Json(json!({ "data": grants })))
}

pub async fn user_group_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let uid = body.get("user_id").and_then(Value::as_u64).unwrap_or(0);
    let gid = body.get("group_id").and_then(Value::as_u64).unwrap_or(0);
    let remove = body.get("remove").and_then(Value::as_bool).unwrap_or(false);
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

pub async fn group_pricing_usage(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = UserGroupUsage::query()
        .order_by(UserGroupUsage::id.desc())
        .limit(100)
        .get()
        .await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn staff_tree(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let staff_profiles = UserProfile::query()
        .filter(UserProfile::is_staff.eq(true))
        .get()
        .await?;
    let mut rows = Vec::new();
    for sp in staff_profiles {
        if let Some(u) = User::find(sp.user_id).await? {
            let sub_count = UserProfile::query()
                .filter(UserProfile::invite_user_id.eq(Some(u.id as i64)))
                .get()
                .await?
                .len();
            rows.push(json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "discount": sp.discount,
                "sub_users": sub_count,
                "balance": billing::balance(u.id).await?,
            }));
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
    let orders = Order::query().order_by(Order::id.desc()).limit(200).get().await?;
    let extras: BTreeMap<u64, OrderExtra> = OrderExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.order_id, e))
        .collect();
    let rows: Vec<Value> = orders
        .into_iter()
        .map(|o| {
            let ex = extras.get(&o.id);
            json!({
                "id": o.id,
                "user_id": o.user_id,
                "plan_id": o.plan_id,
                "name": o.name,
                "trade_no": ex.map(|e| e.trade_no.clone()).unwrap_or_else(|| format!("ORD{}", o.id)),
                "period": ex.map(|e| e.period.clone()).unwrap_or_else(|| "month_price".into()),
                "total_amount": o.amount,
                "status": o.status,
                "created_at": o.created_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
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
    let rows = Payment::query().order_by(Payment::sort.asc()).get().await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn payment_methods_list(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    Ok(Json(json!({ "data": ["ZibalPayment", "Card2Card"] })))
}

pub async fn payment_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("درگاه پرداخت");
    let payment = body.get("payment").and_then(Value::as_str).unwrap_or("ZibalPayment");
    let cfg = body.get("config").map(Value::to_string).unwrap_or_else(|| "{}".into());
    let enable = body.get("enable").and_then(Value::as_bool).unwrap_or(true);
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
    let rows = query.order_by(CardPayment::id.desc()).limit(100).get().await?;
    Ok(Json(json!({ "data": rows })))
}

pub async fn card_stats(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let all = CardPayment::query().get().await?;
    let claimed = all.iter().filter(|c| c.status == "claimed").count();
    let verified = all.iter().filter(|c| c.status == "verified").count();
    let rejected = all.iter().filter(|c| c.status == "rejected").count();
    let total_verified_amount: i64 = all
        .iter()
        .filter(|c| c.status == "verified")
        .map(|c| c.paid_amount.unwrap_or(c.expected_amount))
        .sum();
    Ok(Json(json!({
        "data": {
            "claimed": claimed,
            "verified": verified,
            "rejected": rejected,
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
    Ok(Json(json!({ "data": rows })))
}

pub async fn coupon_generate(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or("کوپن تخفیف");
    let ctype = body.get("type").and_then(Value::as_i64).unwrap_or(2) as i32;
    let value = body.get("value").and_then(Value::as_i64).unwrap_or(10);
    let now = laravel::now().timestamp().as_second();
    let started_at = body.get("started_at").and_then(Value::as_i64).unwrap_or(now - 60);
    let ended_at = body.get("ended_at").and_then(Value::as_i64).unwrap_or(now + 30 * 86400);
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
        limit_use: body.get("limit_use").and_then(Value::as_i64).map(|v| v as i32),
        limit_use_with_user: body
            .get("limit_use_with_user")
            .and_then(Value::as_i64)
            .map(|v| v as i32),
        limit_plan_ids: &body
            .get("limit_plan_ids")
            .map(Value::to_string)
            .unwrap_or_else(|| "[]".into()),
        limit_period: &body
            .get("limit_period")
            .map(Value::to_string)
            .unwrap_or_else(|| "[]".into()),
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
    Coupon::query().filter(Coupon::id.eq(id)).delete().await?;
    Ok(Json(json!({ "data": true })))
}

pub async fn giftcard_fetch(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = Giftcard::query().order_by(Giftcard::id.desc()).limit(200).get().await?;
    Ok(Json(json!({ "data": rows })))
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
    Giftcard::query().filter(Giftcard::id.eq(id)).delete().await?;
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
    let mode = match body.get("delivery_mode").and_then(Value::as_str).unwrap_or("stock") {
        "manual" => "manual",
        "unlimited" => "unlimited",
        _ => "stock",
    };
    let fields = content::normalize_product_fields(body.get("fields").unwrap_or(&json!([])));
    let fields_json = Value::Array(fields).to_string();
    let unlimited_sealed = if mode == "unlimited"
        && let Some(data) = body.get("unlimited_data")
    {
        Some(content::seal_json(data)?)
    } else {
        None
    };
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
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
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
    let sort = body.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32;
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
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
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
    if let Some(en) = body.get("enabled").and_then(Value::as_bool) {
        settings::set("music_enabled", if en { "1" } else { "0" }).await?;
    }
    if let Some(ao) = body.get("active_only").and_then(Value::as_bool) {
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
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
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
    let id = body.get("id").and_then(Value::as_u64).unwrap_or(0);
    let _ = MusicSectionTrack::query()
        .filter(MusicSectionTrack::track_id.eq(id))
        .delete()
        .await;
    MusicTrack::query().filter(MusicTrack::id.eq(id)).delete().await?;
    content::bump_music_rev().await?;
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
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let auto = body.get("auto").and_then(Value::as_bool).unwrap_or(false);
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
    let publish_now = body.get("publish").and_then(Value::as_bool).unwrap_or(false);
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
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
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
    let show = body.get("show").and_then(Value::as_bool).unwrap_or(true);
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

pub async fn stat_server_today(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    Ok(Json(json!({ "data": platform::stat_server_rank(today).await? })))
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

pub async fn system_status(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let cfg = laravel::config();
    let session_driver = format!("{:?}", cfg.session.driver).to_ascii_lowercase();
    let uses_redis = cfg.cache.default == "redis" || session_driver == "redis" || cfg.queue.default == "redis";
    let redis_ok = if uses_redis {
        let ping = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let Ok(mut conn) = laravel::redis::default_connection() else {
                return false;
            };
            let res: Result<String, _> = laravel::redis::client::cmd("PING").query_async(&mut conn).await;
            res.is_ok_and(|pong| pong.eq_ignore_ascii_case("PONG"))
        })
        .await;
        Some(ping.unwrap_or(false))
    } else {
        None
    };
    let redis_connections: Vec<&str> = cfg.redis.connections.keys().map(String::as_str).collect();
    Ok(Json(json!({
        "data": {
            "schedule": true,
            "horizon": true,
            "engine": "laravel-rust",
            "version": laravel::VERSION,
            "time": laravel::now().timestamp().as_second(),
            "stack": {
                "database": cfg.database.default,
                "cache": cfg.cache.default,
                "session": session_driver,
                "queue": cfg.queue.default,
                "redis_connections": redis_connections,
                "redis_ok": redis_ok,
            },
        }
    })))
}

pub async fn system_logs(
    headers: HeaderMap,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, q_auth(&q)).await?;
    let rows = AuditLog::query().order_by(AuditLog::id.desc()).limit(200).get().await?;
    Ok(Json(json!({ "data": rows })))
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
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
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
    let enabled = body.get("enabled").and_then(Value::as_bool).unwrap_or(true);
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

pub async fn system_backup(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, b_auth(&body)).await?;
    Ok(Json(json!({ "data": platform::send_scheduled_backup().await? })))
}
