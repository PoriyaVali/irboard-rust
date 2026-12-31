use crate::models::{AppBanner, AppCatalogItem, Plan, PlanExtra, Setting};
use laravel::{
    cache,
    http::client,
    model::{create, update},
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn rule_file_path(filename: &str) -> PathBuf {
    let candidate = laravel::config().app.resource_path(format!("rules/{filename}"));
    if candidate.exists() {
        candidate
    } else {
        Path::new("resources/rules").join(filename)
    }
}

pub async fn get(key: &str) -> laravel::Result<Option<String>> {
    Ok(Setting::first_where(Setting::key.eq(key)).await?.map(|s| s.value))
}

pub async fn get_or(key: &str, default: &str) -> laravel::Result<String> {
    Ok(get(key).await?.unwrap_or_else(|| default.to_owned()))
}

pub async fn get_i64(key: &str, default: i64) -> laravel::Result<i64> {
    Ok(get(key)
        .await?
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(default))
}

pub async fn get_bool(key: &str, default: bool) -> laravel::Result<bool> {
    Ok(get(key)
        .await?
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(default))
}

pub async fn set(key: &str, value: impl Into<String>) -> laravel::Result<()> {
    let value = value.into();
    if let Some(mut row) = Setting::first_where(Setting::key.eq(key)).await? {
        update!(row { value: &value }).await?;
    } else {
        create!(Setting { key, value: &value }).await?;
    }
    if key == "subscribe_path" {
        let _ = cache::forget(super::subscription_links::PATH_CACHE).await;
    } else if key == "secure_path" {
        let _ = cache::forget(crate::http::middleware::secure_path::SECURE_PATH_CACHE_KEY).await;
    } else if matches!(
        key,
        "mirror_secret" | "payment_proxy_secret" | "payment_proxy_url" | "payment_proxy_enable"
    ) {
        let _ = cache::forget(crate::services::commerce::PAYMENT_PROXY_KEY_CACHE).await;
        let _ = cache::forget(crate::services::commerce::PAYMENT_PROXY_HEALTH_CACHE).await;
    }
    Ok(())
}

pub async fn all_map() -> laravel::Result<BTreeMap<String, String>> {
    let rows = Setting::query().get().await?;
    Ok(rows.into_iter().map(|s| (s.key, s.value)).collect())
}

pub async fn save_bulk(entries: &Map<String, Value>) -> laravel::Result<()> {
    for (k, v) in entries {
        if k.is_empty() || k.len() > 120 {
            continue;
        }
        let serialized = match v {
            Value::Null => String::new(),
            Value::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            Value::Array(arr) if k == "email_whitelist_suffix" => arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(","),
            other => other.to_string(),
        };
        set(k, serialized).await?;
    }
    Ok(())
}

fn map_str(map: &BTreeMap<String, String>, key: &str, default: &str) -> String {
    map.get(key)
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn map_i64(map: &BTreeMap<String, String>, key: &str, default: i64) -> i64 {
    map.get(key)
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(default)
}

fn map_json(map: &BTreeMap<String, String>, key: &str, default: Value) -> Value {
    map.get(key)
        .and_then(|v| serde_json::from_str::<Value>(v).ok())
        .unwrap_or(default)
}

pub const DEFAULT_EMAIL_SUFFIXES: &str =
    "gmail.com,qq.com,163.com,yahoo.com,sina.com,126.com,outlook.com,yeah.net,foxmail.com";

pub async fn guest_config() -> laravel::Result<Value> {
    let m = all_map().await?;
    let email_whitelist_enable = map_i64(&m, "email_whitelist_enable", 0);
    let suffixes = if email_whitelist_enable != 0 {
        let raw = map_str(&m, "email_whitelist_suffix", DEFAULT_EMAIL_SUFFIXES);
        json!(
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        )
    } else {
        json!(0)
    };
    Ok(json!({
        "tos_url": m.get("tos_url").cloned(),
        "is_email_verify": i64::from(map_i64(&m, "email_verify", 0) != 0),
        "is_invite_force": i64::from(map_i64(&m, "invite_force", 0) != 0),
        "email_whitelist_suffix": suffixes,
        "is_recaptcha": i64::from(map_i64(&m, "recaptcha_enable", 0) != 0),
        "recaptcha_site_key": m.get("recaptcha_site_key").cloned(),
        "app_description": map_str(&m, "app_description", "Irboard"),
        "app_url": map_str(&m, "app_url", &laravel::config().app.url),
        "logo": m.get("logo").cloned(),
    }))
}

pub async fn user_comm_config() -> laravel::Result<Value> {
    let m = all_map().await?;
    let withdraw_methods = map_json(&m, "commission_withdraw_method", json!(["کارت بانکی", "USDT"]));
    Ok(json!({
        "is_telegram": map_i64(&m, "telegram_bot_enable", 0),
        "telegram_discuss_link": m.get("telegram_discuss_link").cloned(),
        "stripe_pk": m.get("stripe_pk_live").cloned(),
        "withdraw_methods": withdraw_methods,
        "withdraw_close": map_i64(&m, "withdraw_close_enable", 0),
        "currency": map_str(&m, "currency", "IRR"),
        "currency_symbol": map_str(&m, "currency_symbol", "تومان"),
        "commission_distribution_enable": map_i64(&m, "commission_distribution_enable", 0),
        "commission_distribution_l1": map_i64(&m, "commission_distribution_l1", 10),
        "commission_distribution_l2": map_i64(&m, "commission_distribution_l2", 5),
        "commission_distribution_l3": map_i64(&m, "commission_distribution_l3", 2),
    }))
}

pub async fn admin_config(filter_key: Option<&str>) -> laravel::Result<Value> {
    let m = all_map().await?;
    let data = json!({
        "ticket": {
            "ticket_status": map_i64(&m, "ticket_status", 0),
        },
        "deposit": {
            "deposit_bounus": map_json(&m, "deposit_bounus", json!([])),
        },
        "invite": {
            "invite_force": map_i64(&m, "invite_force", 0),
            "invite_commission": map_i64(&m, "invite_commission", 10),
            "invite_gen_limit": map_i64(&m, "invite_gen_limit", 5),
            "invite_never_expire": map_i64(&m, "invite_never_expire", 0),
            "commission_first_time_enable": map_i64(&m, "commission_first_time_enable", 1),
            "commission_auto_check_enable": map_i64(&m, "commission_auto_check_enable", 1),
            "commission_withdraw_limit": map_i64(&m, "commission_withdraw_limit", 100000),
            "commission_withdraw_method": map_json(&m, "commission_withdraw_method", json!(["کارت بانکی", "USDT"])),
            "withdraw_close_enable": map_i64(&m, "withdraw_close_enable", 0),
            "commission_distribution_enable": map_i64(&m, "commission_distribution_enable", 0),
            "commission_distribution_l1": map_i64(&m, "commission_distribution_l1", 10),
            "commission_distribution_l2": map_i64(&m, "commission_distribution_l2", 5),
            "commission_distribution_l3": map_i64(&m, "commission_distribution_l3", 2),
            "loyalty_enable": map_i64(&m, "loyalty_enable", 0),
            "loyalty_toman_per_point": map_i64(&m, "loyalty_toman_per_point", 1000),
            "loyalty_gb_points": map_i64(&m, "loyalty_gb_points", 100),
            "loyalty_day_points": map_i64(&m, "loyalty_day_points", 150),
            "loyalty_point_toman": map_i64(&m, "loyalty_point_toman", 40),
            "loyalty_daily_limit": map_i64(&m, "loyalty_daily_limit", 3),
            "loyalty_streak3_points": map_i64(&m, "loyalty_streak3_points", 100),
            "loyalty_streak6_points": map_i64(&m, "loyalty_streak6_points", 300),
        },
        "site": {
            "logo": m.get("logo").cloned(),
            "force_https": map_i64(&m, "force_https", 0),
            "stop_register": map_i64(&m, "stop_register", 0),
            "app_name": map_str(&m, "app_name", &laravel::config().app.name),
            "app_description": map_str(&m, "app_description", "Irboard"),
            "app_url": map_str(&m, "app_url", &laravel::config().app.url),
            "frontend_url": m.get("frontend_url").cloned(),
            "subscribe_url": m.get("subscribe_url").cloned(),
            "subscribe_path": m.get("subscribe_path").cloned(),
            "try_out_plan_id": map_i64(&m, "try_out_plan_id", 0),
            "try_out_hour": map_i64(&m, "try_out_hour", 1),
            "tos_url": m.get("tos_url").cloned(),
            "currency": map_str(&m, "currency", "IRR"),
            "currency_symbol": map_str(&m, "currency_symbol", "تومان"),
        },
        "subscribe": {
            "plan_change_enable": map_i64(&m, "plan_change_enable", 1),
            "reset_traffic_method": map_i64(&m, "reset_traffic_method", 0),
            "surplus_enable": map_i64(&m, "surplus_enable", 1),
            "allow_new_period": map_i64(&m, "allow_new_period", 0),
            "show_info_to_server_enable": map_i64(&m, "show_info_to_server_enable", 0),
            "show_subscribe_method": map_i64(&m, "show_subscribe_method", 0),
            "show_subscribe_expire": map_i64(&m, "show_subscribe_expire", 5),
            "subscribe_serve_ips": map_i64(&m, "subscribe_serve_ips", 0),
        },
        "frontend": {
            "frontend_theme": map_str(&m, "frontend_theme", "default"),
            "frontend_theme_sidebar": map_str(&m, "frontend_theme_sidebar", "light"),
            "frontend_theme_header": map_str(&m, "frontend_theme_header", "dark"),
            "frontend_theme_color": map_str(&m, "frontend_theme_color", "default"),
            "frontend_background_url": m.get("frontend_background_url").cloned(),
        },
        "server": {
            "server_api_url": m.get("server_api_url").cloned(),
            "server_token": m.get("server_token").cloned(),
            "server_pull_interval": map_i64(&m, "server_pull_interval", 60),
            "server_push_interval": map_i64(&m, "server_push_interval", 60),
            "server_node_report_min_traffic": map_i64(&m, "server_node_report_min_traffic", 0),
            "server_device_online_min_traffic": map_i64(&m, "server_device_online_min_traffic", 0),
            "device_limit_mode": map_i64(&m, "device_limit_mode", 0),
        },
        "email": {
            "email_template": map_str(&m, "email_template", "default"),
            "email_host": m.get("email_host").cloned(),
            "email_port": m.get("email_port").cloned(),
            "email_username": m.get("email_username").cloned(),
            "email_encryption": m.get("email_encryption").cloned(),
            "email_from_address": m.get("email_from_address").cloned(),
        },
        "telegram": {
            "telegram_bot_enable": map_i64(&m, "telegram_bot_enable", 0),
            "bot_enabled": map_i64(&m, "bot_enabled", map_i64(&m, "telegram_bot_enable", 0)),
            "telegram_bot_token": m.get("telegram_bot_token").cloned(),
            "telegram_bot_username": m.get("telegram_bot_username").cloned(),
            "telegram_discuss_link": m.get("telegram_discuss_link").cloned(),
            "payment_proxy_enable": map_i64(&m, "payment_proxy_enable", 0),
            "payment_proxy_url": m.get("payment_proxy_url").cloned(),
            "payment_proxy_secret": m.get("payment_proxy_secret").cloned(),
            "mirror_secret": m.get("mirror_secret").cloned(),
            "payment_transit_enable": map_i64(&m, "payment_transit_enable", 0),
            "payment_transit_url": m.get("payment_transit_url").cloned(),
            "usd_pricing_enabled": map_i64(&m, "usd_pricing_enabled", 0),
            "test_duration": map_i64(&m, "test_duration", 24),
            "test_limit": map_i64(&m, "test_limit", 1),
            "test_volume": map_i64(&m, "test_volume", 1),
        },
        "app": {
            "windows_version": map_str(&m, "windows_version", "1.0.0"),
            "windows_download_url": m.get("windows_download_url").cloned(),
            "macos_version": map_str(&m, "macos_version", "1.0.0"),
            "macos_download_url": m.get("macos_download_url").cloned(),
            "android_version": map_str(&m, "android_version", "1.0.0"),
            "android_download_url": m.get("android_download_url").cloned(),
        },
        "safe": {
            "email_verify": map_i64(&m, "email_verify", 0),
            "safe_mode_enable": map_i64(&m, "safe_mode_enable", 0),
            "secure_path": map_str(&m, "secure_path", "admin"),
            "frontend_login_path": m.get("frontend_login_path").cloned(),
            "email_whitelist_enable": map_i64(&m, "email_whitelist_enable", 0),
            "email_whitelist_suffix": map_str(&m, "email_whitelist_suffix", "gmail.com,outlook.com,yahoo.com"),
            "email_gmail_limit_enable": map_i64(&m, "email_gmail_limit_enable", 0),
            "recaptcha_enable": map_i64(&m, "recaptcha_enable", 0),
            "recaptcha_site_key": m.get("recaptcha_site_key").cloned(),
            "recaptcha_key": m.get("recaptcha_key").cloned(),
            "register_limit_by_ip_enable": map_i64(&m, "register_limit_by_ip_enable", 0),
            "register_limit_count": map_i64(&m, "register_limit_count", 3),
            "register_limit_expire": map_i64(&m, "register_limit_expire", 60),
            "password_limit_enable": map_i64(&m, "password_limit_enable", 1),
            "password_limit_count": map_i64(&m, "password_limit_count", 5),
            "password_limit_expire": map_i64(&m, "password_limit_expire", 60),
        }
    });
    if let Some(section) = filter_key
        && let Some(sub) = data.get(section)
    {
        return Ok(json!({ section: sub }));
    }
    Ok(data)
}

pub fn strip_json_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let ch = bytes[i];
        if in_string {
            out.push(ch);
            if ch == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i]);
            } else if ch == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if ch == b'"' {
            in_string = true;
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == b'#' || (ch == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if i < bytes.len() {
                out.push(b'\n');
                i += 1;
            }
            continue;
        }
        if ch == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        out.push(ch);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn flatten_app_settings(map: &Map<String, Value>) -> Map<String, Value> {
    let mut flat = Map::new();
    for (k, v) in map {
        if k.starts_with('_') {
            continue;
        }
        if let Value::Object(nested) = v {
            for (nk, nv) in nested {
                if !nk.starts_with('_') {
                    flat.insert(nk.clone(), nv.clone());
                }
            }
        } else {
            flat.insert(k.clone(), v.clone());
        }
    }
    flat
}

pub async fn build_app_config() -> laravel::Result<(Value, String)> {
    let custom = rule_file_path("custom.dm-app.json");
    let default = rule_file_path("default.dm-app.json");
    let path = if custom.exists() { custom } else { default };
    let mut doc = if path.exists() {
        let raw = tokio::fs::read_to_string(&path).await.unwrap_or_default();
        let stripped = strip_json_comments(&raw);
        let parsed: Value = serde_json::from_str(&stripped).unwrap_or_else(|_| json!({ "version": 1, "settings": {} }));
        let mut out = Map::new();
        out.insert(
            "version".into(),
            json!(parsed.get("version").and_then(Value::as_i64).unwrap_or(1)),
        );
        let flat = parsed
            .get("settings")
            .and_then(Value::as_object)
            .map(flatten_app_settings)
            .unwrap_or_default();
        out.insert("settings".into(), Value::Object(flat));
        if let Some(force) = parsed.get("force")
            && (force == &Value::Bool(true) || force.as_array().is_some_and(|a| !a.is_empty()))
        {
            out.insert("force".into(), force.clone());
        }
        if let Some(ops) = parsed.get("operators").and_then(Value::as_object) {
            let mut op_out = Map::new();
            for (name, section) in ops {
                let key = name.trim().to_ascii_lowercase();
                if key.is_empty() || key.starts_with('_') {
                    continue;
                }
                if let Some(obj) = section.as_object() {
                    let settings = obj
                        .get("settings")
                        .and_then(Value::as_object)
                        .map(flatten_app_settings)
                        .unwrap_or_else(|| {
                            let mut clone = obj.clone();
                            clone.remove("force");
                            flatten_app_settings(&clone)
                        });
                    if !settings.is_empty() {
                        let mut entry = Map::new();
                        entry.insert("settings".into(), Value::Object(settings));
                        if let Some(f) = obj.get("force")
                            && (f == &Value::Bool(true) || f.as_array().is_some_and(|a| !a.is_empty()))
                        {
                            entry.insert("force".into(), f.clone());
                        }
                        op_out.insert(key, Value::Object(entry));
                    }
                }
            }
            if !op_out.is_empty() {
                out.insert("operators".into(), Value::Object(op_out));
            }
        }
        for map_key in ["operator_codes", "operator_asns"] {
            if let Some(obj) = parsed.get(map_key).and_then(Value::as_object) {
                let mut clean = Map::new();
                for (k, v) in obj {
                    if !k.starts_with('_')
                        && let Some(s) = v.as_str()
                        && !s.trim().is_empty()
                    {
                        clean.insert(k.trim().to_owned(), Value::String(s.trim().to_ascii_lowercase()));
                    }
                }
                if !clean.is_empty() {
                    out.insert(map_key.into(), Value::Object(clean));
                }
            }
        }
        Value::Object(out)
    } else {
        json!({ "version": 0, "settings": {} })
    };

    let banners = AppBanner::query()
        .filter(AppBanner::show.eq(true))
        .order_by(AppBanner::sort.asc())
        .order_by(AppBanner::id.asc())
        .get()
        .await?;
    let apps = AppCatalogItem::query()
        .filter(AppCatalogItem::show.eq(true))
        .order_by(AppCatalogItem::sort.asc())
        .order_by(AppCatalogItem::id.asc())
        .get()
        .await?;

    if !banners.is_empty() || !apps.is_empty() {
        let b_list: Vec<Value> = banners
            .iter()
            .filter(|b| b.image_url.starts_with("https://"))
            .map(|b| {
                let mut row = json!({ "image": b.image_url });
                if let Some(link) = b.link_url.as_deref().filter(|l| !l.is_empty()) {
                    row["link"] = json!(link);
                }
                if !b.title.is_empty() {
                    row["title"] = json!(b.title);
                }
                row
            })
            .collect();
        let a_list: Vec<Value> = apps
            .iter()
            .filter(|a| a.download_url.starts_with("https://"))
            .map(|a| {
                let platforms: Vec<String> = serde_json::from_str(&a.platforms_json).unwrap_or_default();
                let mut row = json!({
                    "id": a.slug,
                    "name": a.name,
                    "url": a.download_url,
                });
                if !a.description.is_empty() {
                    row["description"] = json!(a.description);
                }
                if let Some(icon) = a.icon.as_deref().filter(|i| i.starts_with("https://")) {
                    row["icon"] = json!(icon);
                }
                if !a.version.is_empty() {
                    row["version"] = json!(a.version);
                }
                if !a.size.is_empty() {
                    row["size"] = json!(a.size);
                }
                if !platforms.is_empty() {
                    row["platforms"] = json!(platforms);
                }
                row
            })
            .collect();
        let mut store = Map::new();
        if !b_list.is_empty() {
            store.insert("banners".into(), Value::Array(b_list));
        }
        if !a_list.is_empty() {
            store.insert("apps".into(), Value::Array(a_list));
        }
        if !store.is_empty() {
            doc["store"] = Value::Object(store);
        }
    }

    let etag = format!("\"{}\"", crate::services::access::hash(&doc.to_string()));
    Ok((doc, etag))
}

pub async fn current_exchange_rate() -> laravel::Result<i64> {
    let rate = get_i64("exchange_rate_usd", 80_000).await?;
    Ok(rate.max(1))
}

pub async fn refresh_exchange_rate(override_rate: Option<i64>) -> laravel::Result<i64> {
    if let Some(rate) = override_rate {
        if !(1_000..=10_000_000).contains(&rate) {
            return Err(laravel::abort_with(422, "نرخ دلار خارج از بازهٔ مجاز است."));
        }
        set("exchange_rate_usd", rate.to_string()).await?;
        set(
            "exchange_rate_updated_at",
            laravel::now().timestamp().as_second().to_string(),
        )
        .await?;
        return Ok(rate);
    }

    if let Some(url) = get("exchange_relay_url")
        .await?
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        && let Ok(resp) = client::get(&url).accept_json().await
        && resp.successful()
        && let Ok(body) = resp.json::<Value>()
        && let Some(rate) = body
            .get("rate")
            .or_else(|| body.pointer("/data/rate"))
            .and_then(Value::as_i64)
        && (1_000..=10_000_000).contains(&rate)
    {
        set("exchange_rate_usd", rate.to_string()).await?;
        set(
            "exchange_rate_updated_at",
            laravel::now().timestamp().as_second().to_string(),
        )
        .await?;
        return Ok(rate);
    }

    current_exchange_rate().await
}

pub async fn sync_plan_usd_prices() -> laravel::Result<usize> {
    if !get_bool("usd_pricing_enabled", false).await? {
        return Ok(0);
    }
    let rate = current_exchange_rate().await?;
    let extras = PlanExtra::query().get().await?;
    let mut updated = 0;
    for mut extra in extras {
        if extra.last_exchange_rate == rate {
            continue;
        }
        let Ok(usd_map) = serde_json::from_str::<BTreeMap<String, f64>>(&extra.usd_prices_json) else {
            continue;
        };
        if usd_map.is_empty() {
            continue;
        }
        let round_1000 = |usd: f64| -> i64 { ((usd * rate as f64) / 1000.0).floor() as i64 * 1000 };
        let mp = usd_map.get("month_price").map(|&v| round_1000(v)).or(extra.month_price);
        let qp = usd_map
            .get("quarter_price")
            .map(|&v| round_1000(v))
            .or(extra.quarter_price);
        let hp = usd_map
            .get("half_year_price")
            .map(|&v| round_1000(v))
            .or(extra.half_year_price);
        let yp = usd_map.get("year_price").map(|&v| round_1000(v)).or(extra.year_price);
        let typ = usd_map
            .get("two_year_price")
            .map(|&v| round_1000(v))
            .or(extra.two_year_price);
        let thyp = usd_map
            .get("three_year_price")
            .map(|&v| round_1000(v))
            .or(extra.three_year_price);
        let op = usd_map
            .get("onetime_price")
            .map(|&v| round_1000(v))
            .or(extra.onetime_price);
        let rp = usd_map.get("reset_price").map(|&v| round_1000(v)).or(extra.reset_price);
        let plan_id = extra.plan_id;
        update!(extra {
            month_price: mp,
            quarter_price: qp,
            half_year_price: hp,
            year_price: yp,
            two_year_price: typ,
            three_year_price: thyp,
            onetime_price: op,
            reset_price: rp,
            last_exchange_rate: rate,
        })
        .await?;
        if let Some(base_price) = mp
            && let Some(mut plan) = Plan::find(plan_id).await?
        {
            update!(plan { price: base_price }).await?;
        }
        updated += 1;
    }
    Ok(updated)
}
