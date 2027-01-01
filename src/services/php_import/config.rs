//! Settings: `config/v2board.php`, what `.env` says besides, and those PHP has in tables of their own.

use super::{dump::Dump, report::Report};
use crate::{
    http::middleware::secure_path::sanitize_secure_path,
    services::{calendar, exchange, settings},
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// What PHP does without a setting, where this panel does something else.
const DEFAULTS: [(&str, &str); 11] = [
    ("app_name", "V2Board"),
    ("app_description", "V2Board is best!"),
    ("currency", "CNY"),
    ("currency_symbol", "¥"),
    ("commission_withdraw_method", r#"["支付宝","USDT","Paypal"]"#),
    (
        "email_whitelist_suffix",
        "gmail.com,qq.com,163.com,yahoo.com,sina.com,126.com,outlook.com,yeah.net,foxmail.com",
    ),
    ("frontend_login_path", "index.html"),
    ("bot_enabled", "0"),
    ("test_duration", "1"),
    ("test_limit", "1"),
    ("test_volume", "500"),
];

/// The only theme of the admin panel and the website there is here.
const THEME: &str = "default";

pub async fn bring(dump: &Dump, now: i64, report: &mut Report) -> laravel::Result<()> {
    const CONFIG: &str = "config";
    let none = Map::new();
    let config = dump.head(CONFIG).as_object().unwrap_or(&none);
    let env = |key: &str| dump.head("env")[key].as_str().unwrap_or("").to_owned();
    let mut found: BTreeMap<String, String> = BTreeMap::new();

    settings::save_bulk(config).await?;
    report.came(CONFIG, config.len());
    let has = |key: &str| config.get(key).is_some_and(|value| !value.is_null());
    found.extend(
        DEFAULTS
            .iter()
            .filter(|(key, _)| !has(key))
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );

    let path = ["secure_path", "frontend_admin_path"]
        .iter()
        .find_map(|key| config.get(*key)?.as_str())
        .map_or_else(
            || format!("{:08x}", crc32(env("APP_KEY").as_bytes())),
            ToOwned::to_owned,
        );
    let accepted = sanitize_secure_path(&path);
    if accepted == path.trim_matches('/') {
        report.note(format!("نشانی پنل مدیریت همان /{accepted} است."));
    } else {
        report.changed(
            CONFIG,
            "مسیر پنل مدیریت بود و در نسخهٔ تازه پذیرفته نیست؛ مسیر admin شد",
            &path,
        );
    }
    found.insert("secure_path".into(), accepted);

    // Without a mail server of the panel's own, PHP sends with the one `.env` names.
    if !has("email_host") && !matches!(env("MAIL_HOST").as_str(), "" | "smtp.mailtrap.io") {
        let named = |key: &str| Some(env(key)).filter(|value| value != "null").unwrap_or_default();
        found.extend([
            ("email_host".into(), named("MAIL_HOST")),
            ("email_port".into(), named("MAIL_PORT")),
            ("email_username".into(), named("MAIL_USERNAME")),
            ("email_password".into(), named("MAIL_PASSWORD")),
            ("email_encryption".into(), named("MAIL_ENCRYPTION")),
            ("email_from_address".into(), named("MAIL_FROM_ADDRESS")),
        ]);
    }
    for (name, key) in [
        ("GOOGLE_ID", "google_client_id"),
        ("GOOGLE_SECRET", "google_client_secret"),
        ("GOOGLE_REDIRECT_URI", "google_redirect_uri"),
        ("MIRROR_SYNC_SECRET", "mirror_secret"),
        ("EXCHANGE_RELAY_URL", exchange::RELAY_URL),
    ] {
        if !env(name).is_empty() {
            found.insert(key.into(), env(name));
        }
    }

    for (name, theme) in dump.head("themes").as_object().unwrap_or(&none) {
        found.insert(format!("theme_config:{name}"), theme.to_string());
    }
    if let Some(theme) = config.get("frontend_theme").and_then(Value::as_str)
        && theme != THEME
    {
        report.changed(
            CONFIG,
            "قالب سایت بود و در نسخهٔ تازه نیست؛ قالب پیش‌فرض گذاشته شد",
            theme,
        );
    }
    found.insert("frontend_theme".into(), THEME.into());

    // The day whose traffic was started anew last (`commerce::reset_monthly_traffic`): PHP does it at midnight.
    let exported_at = dump.head("exported_at").as_i64().filter(|at| *at <= now).unwrap_or(now);
    found.insert("traffic_reset_day".into(), calendar::day_start(exported_at).to_string());

    bring_tables(dump, &mut found, report)?;
    for (key, value) in found {
        settings::set(&key, value).await?;
    }
    Ok(())
}

/// The settings PHP keeps in tables of their own. Those of the bot have the same names here.
fn bring_tables(dump: &Dump, found: &mut BTreeMap<String, String>, report: &mut Report) -> laravel::Result<()> {
    const BOT: &str = "v2_bot_settings";
    const MUSIC: &str = "v2_music_setting";
    const AGENT: &str = "v2_agent_setting";
    for setting in dump.rows(BOT)? {
        let setting = setting?;
        let key = setting.text("key");
        if key.starts_with("bot_pw:") {
            report.left(
                BOT,
                "رمزی بود که ربات برای یک حساب ساخته بود؛ رمز خود حساب همان است",
                "",
            );
        } else if key.starts_with("tgfile") {
            report.left(BOT, "نشانی یک فایل در تلگرام بود و خودش دوباره ساخته می‌شود", "");
        } else {
            report.came(BOT, 1);
            found.insert(key, setting.text("value"));
        }
    }
    for setting in dump.rows(MUSIC)? {
        let setting = setting?;
        report.came(MUSIC, 1);
        found.insert(format!("music_{}", setting.text("name")), setting.text("value"));
    }
    for setting in dump.rows(AGENT)? {
        let setting = setting?;
        let keys: &[&str] = match setting.text("name").as_str() {
            "notify" => &["agent_notify"],
            "ai" => &["agent_ai_enable"],
            "ai_learn" => &["agent_ai_learn"],
            "ai_min_score" => &["agent_ai_min_score", "agent_min_score"],
            _ => {
                report.left(AGENT, "یادداشت خود کارگزار بود", setting.text("name"));
                continue;
            }
        };
        report.came(AGENT, 1);
        for key in keys {
            found.insert((*key).to_owned(), setting.text("value"));
        }
    }
    // The dollar rate prices were last worked out with, until the market is asked.
    let mut last = None;
    for prices in dump.rows("v2_plan_prices")? {
        let prices = prices?;
        let at = prices.maybe_time("price_updated_at");
        let read = (
            at.unwrap_or_else(|| prices.time("updated_at")),
            prices.int("last_exchange_rate"),
        );
        if read.1 > 0 && last.is_none_or(|last| last < read) {
            last = Some(read);
        }
    }
    if let Some((at, rate)) = last {
        let reading = json!({"rate": rate, "source": "php", "at": at});
        found.insert(exchange::LAST_GOOD.into(), reading.to_string());
    }
    Ok(())
}

/// PHP's `hash('crc32b', …)`: the path of the admin panel when nobody has chosen one.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_admin_path_is_the_one_php_works_out() {
        // hash('crc32b', 'The quick brown fox jumped over the lazy dog.')
        assert_eq!(crc32(b"The quick brown fox jumped over the lazy dog."), 0x82a3_4642);
        assert_eq!(crc32(b""), 0);
    }
}
