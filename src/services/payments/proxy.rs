//! The payment proxy on the Iran server (drmobjay `public/payment_proxy.php`).
//!
//! While it is switched on it is the panel's only way to Zibal, so that Zibal sees the Iran
//! server and never this one. Nothing about it needs setting by hand:
//!
//! - Ways in: the configured URL, or the SSH tunnel the drmobjay setup creates when none is
//!   set; for a tunnel URL also the same script on the site's public address. Both end on the
//!   Iran server. A tunnel URL is reached on 127.0.0.1 but its certificate is checked against
//!   the site's name (the Zibal callback's host), which is what the certificate names.
//! - The key: derived from the mirror secret both servers already share, so nothing is copied
//!   between them. A key typed into the admin page, and the key drmobjay accepted before this,
//!   are offered after it; whichever is accepted is remembered and offered first.
//! - [`check`] asks each way in, without using Zibal's API, whether it answers, accepts the key
//!   and can reach Zibal.

use crate::models::Payment;
use crate::services::{auth_api, settings};
use laravel::{http::client, time::ToSpan};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

pub const KEY_CACHE: &str = "payment_proxy_working_key";
pub const HEALTH_CACHE: &str = "payment_proxy_health";
const ALERT_STATE_CACHE: &str = "payment_proxy_alert_state";
const ALERT_AT_CACHE: &str = "payment_proxy_alert_at";
/// Seconds between two messages about a proxy that stays broken.
const REMIND_AFTER: i64 = 3 * 3600;

const DEFAULT_URL: &str = "https://127.0.0.1:19443/payment_proxy.php";
const DERIVE_LABEL: &str = "drmobjay-payment-proxy-v1";
/// What drmobjay's payment_proxy.php accepted before keys were derived; it still does.
const LEGACY_SECRET: &str = "DrMobj_Proxy_Secret_2026_XyZ";
/// Seconds one try may take; two fit in [`super::zibal::GATEWAY_BUDGET`].
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(9);
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TRIES: usize = 4;

/// One way to the proxy.
struct Way {
    label: &'static str,
    url: String,
    /// Reach the URL's host on this address, while its certificate is checked against the host.
    resolve: Option<(String, SocketAddr)>,
}

struct Key {
    secret: String,
    kind: &'static str,
}

pub struct PaymentProxy {
    ways: Vec<Way>,
    keys: Vec<Key>,
}

/// A URL's scheme, host, port and the rest, for the few forms an admin types.
fn parts(url: &str) -> Option<(String, String, Option<u16>, String)> {
    let parsed = client::reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let mut rest = parsed.path().to_owned();
    if let Some(query) = parsed.query() {
        rest.push('?');
        rest.push_str(query);
    }
    Some((parsed.scheme().to_ascii_lowercase(), host, parsed.port(), rest))
}

/// The site a callback URL is on, when it is a domain name (a certificate names those).
fn site_of(callback: &str) -> Option<String> {
    let (_, host, _, _) = parts(callback.trim())?;
    let domain = host.contains('.')
        && host.parse::<IpAddr>().is_err()
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    domain.then_some(host)
}

fn ways(url: &str, site: Option<&str>) -> Vec<Way> {
    let Some((scheme, host, port, rest)) = parts(url) else {
        return Vec::new();
    };
    if scheme != "http" && scheme != "https" {
        return Vec::new();
    }
    let tunnel = scheme == "https" && matches!(host.as_str(), "127.0.0.1" | "localhost");
    let Some(site) = site.filter(|_| tunnel) else {
        return vec![Way {
            label: if tunnel { "tunnel" } else { "proxy" },
            url: url.to_owned(),
            resolve: None,
        }];
    };
    let port = port.unwrap_or(443);
    vec![
        Way {
            label: "tunnel",
            url: format!("https://{site}:{port}{rest}"),
            resolve: Some((site.to_owned(), SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))),
        },
        Way {
            label: "public",
            url: format!("https://{site}{rest}"),
            resolve: None,
        },
    ]
}

fn digest(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The keys to offer, the one accepted last time first.
async fn keys() -> laravel::Result<Vec<Key>> {
    let mut keys: Vec<Key> = Vec::new();
    if let Some(mirror) = settings::get("mirror_secret").await?.filter(|s| !s.trim().is_empty()) {
        let mac = auth_api::hmac_sha256(mirror.trim().as_bytes(), DERIVE_LABEL.as_bytes());
        keys.push(Key {
            secret: mac.iter().map(|b| format!("{b:02x}")).collect(),
            kind: "shared",
        });
    }
    if let Some(typed) = settings::get("payment_proxy_secret").await?
        && !typed.trim().is_empty()
    {
        keys.push(Key {
            secret: typed.trim().to_owned(),
            kind: "typed",
        });
    }
    keys.push(Key {
        secret: LEGACY_SECRET.to_owned(),
        kind: "legacy",
    });
    let mut seen = Vec::new();
    keys.retain(|key| {
        let new = !seen.contains(&key.secret);
        seen.push(key.secret.clone());
        new
    });
    if let Some(working) = laravel::cache::get::<String>(KEY_CACHE).await.ok().flatten() {
        keys.sort_by_key(|key| digest(&key.secret) != working);
    }
    Ok(keys)
}

/// Which key works, by its digest: the cache is no place for the key itself.
async fn remember(secret: &str) {
    let digest = digest(secret);
    if laravel::cache::get::<String>(KEY_CACHE).await.ok().flatten().as_deref() != Some(digest.as_str()) {
        let _ = laravel::cache::put(KEY_CACHE, &digest, 365.days()).await;
    }
}

/// The callback of the enabled Zibal method: the site that serves the proxy.
async fn zibal_callback() -> laravel::Result<Option<String>> {
    let rows = Payment::query()
        .filter(Payment::enable.eq(true))
        .order_by(Payment::sort.asc())
        .get()
        .await?;
    Ok(rows
        .iter()
        .find(|payment| super::is_zibal(payment))
        .and_then(|payment| super::text(&super::config(payment), "zibal_callback")))
}

impl PaymentProxy {
    /// `None` when the proxy is switched off. `callback` is the Zibal callback (the site that
    /// serves the proxy); without it the enabled Zibal method's is used.
    pub async fn from_settings(callback: Option<&str>) -> laravel::Result<Option<Self>> {
        if !settings::get_bool("payment_proxy_enable", false).await? {
            return Ok(None);
        }
        let callback = match callback {
            Some(url) => Some(url.to_owned()),
            None => zibal_callback().await?,
        };
        let url = settings::get("payment_proxy_url")
            .await?
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| DEFAULT_URL.to_owned());
        Ok(Some(Self {
            ways: ways(&url, callback.as_deref().and_then(site_of).as_deref()),
            keys: keys().await?,
        }))
    }

    /// Zibal's answer for `action` through the proxy, or `{}` when there was none. Never contacts
    /// Zibal any other way. A failed connection, a server error or an answer that is not Zibal's
    /// moves to the next way in (or tries the only one again); a refused key moves to the next
    /// key; all of it before `deadline`.
    pub async fn send(&self, action: &str, data: &Value, deadline: Instant) -> Value {
        if self.ways.is_empty() {
            tracing::error!(target: "irboard::payment", action, "payment proxy URL is not usable; Zibal was not contacted");
            return json!({});
        }
        let (mut way, mut key) = (0, 0);
        for attempt in 1..=MAX_TRIES {
            let left = deadline.saturating_duration_since(Instant::now());
            if left < Duration::from_secs(1) || (attempt > 1 && left < CONNECT_TIMEOUT) {
                break;
            }
            let secret = &self.keys[key].secret;
            let label = self.ways[way].label;
            let mut body = data.as_object().cloned().unwrap_or_default();
            body.insert("_action".into(), json!(action));
            body.insert("_secret".into(), json!(secret));
            let failure = match self.ways[way]
                .post(Value::Object(body), left.min(ATTEMPT_TIMEOUT))
                .await
            {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let answer: Value = response.json().unwrap_or(Value::Null);
                    // Zibal's own answer always carries "result"; anything else is the proxy's.
                    if answer.get("result").is_some() {
                        remember(secret).await;
                        return answer;
                    }
                    if status == 403 && key + 1 < self.keys.len() {
                        key += 1;
                        continue;
                    }
                    if response.client_error() {
                        tracing::error!(target: "irboard::payment", action, way = label, status,
                            error = proxy_error(&answer), "payment proxy refused the request");
                        break;
                    }
                    format!("HTTP {status}")
                }
                Err(error) => failure_label(&error).to_owned(),
            };
            tracing::warn!(target: "irboard::payment", action, way = label, attempt, failure, "payment proxy try failed");
            way = (way + 1).min(self.ways.len() - 1);
        }
        json!({})
    }

    /// One harmless request to each way in (no Zibal API call): does it answer, accept a key, and
    /// reach Zibal from Iran.
    async fn examine(&self) -> Value {
        let mut routes = Vec::new();
        for way in &self.ways {
            let mut status = "unreachable";
            let mut detail: Option<String> = None;
            for key in &self.keys {
                let ping = json!({ "_action": "ping", "_secret": key.secret });
                let response = match way.post(ping, ATTEMPT_TIMEOUT).await {
                    Ok(response) => response,
                    Err(error) => {
                        let label = failure_label(&error);
                        status = if label == "unreachable" {
                            "unreachable"
                        } else {
                            "transport_error"
                        };
                        detail = Some(label.to_owned());
                        break;
                    }
                };
                let code = response.status().as_u16();
                let answer: Value = response.json().unwrap_or(Value::Null);
                if code == 403 {
                    status = "secret_rejected";
                    continue;
                }
                if code == 400 && proxy_error(&answer) == Some("Invalid action") {
                    // The key was accepted; the proxy file predates "ping".
                    remember(&key.secret).await;
                    (status, detail) = ("ok_old_proxy", Some(key.kind.to_owned()));
                } else if response.successful() && answer.get("ok") == Some(&json!(true)) {
                    remember(&key.secret).await;
                    let reaches = answer.get("gateway") == Some(&json!(true));
                    status = if reaches { "ok" } else { "gateway_unreachable" };
                    detail = Some(key.kind.to_owned());
                } else {
                    (status, detail) = ("bad_answer", Some(format!("HTTP {code}")));
                }
                break;
            }
            routes.push(json!({ "label": way.label, "status": status, "detail": detail }));
        }
        let healthy = routes.iter().filter(|route| works(&route["status"])).count();
        let state = match healthy {
            0 => "down",
            n if n < routes.len() => "degraded",
            _ => "ok",
        };
        json!({ "ok": healthy > 0, "state": state, "routes": routes })
    }
}

impl Way {
    async fn post(&self, body: Value, timeout: Duration) -> Result<client::Response, client::Error> {
        let resolve = self.resolve.clone();
        client::post(&self.url)
            .json(body)
            .accept_json()
            .timeout(timeout)
            .configure_transport(move |transport| {
                let transport = transport.connect_timeout(CONNECT_TIMEOUT);
                match &resolve {
                    Some((host, address)) => transport.resolve(host, *address),
                    None => transport,
                }
            })
            .await
    }
}

fn works(status: &Value) -> bool {
    matches!(status.as_str(), Some("ok" | "ok_old_proxy"))
}

fn proxy_error(answer: &Value) -> Option<&str> {
    answer.get("error").and_then(Value::as_str)
}

/// `tls` or `unreachable`: what an admin can act on. The error's own text may hold the URL.
fn failure_label(error: &client::Error) -> &'static str {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    let text = text.to_ascii_lowercase();
    if text.contains("certificate") || text.contains("ssl") || text.contains("tls") {
        "tls"
    } else {
        "unreachable"
    }
}

/// Look at every way in and keep the report for the admin page. The admins hear on Telegram when the
/// state changes, and every few hours while it stays broken; the first look ever stays quiet unless
/// something is wrong.
pub async fn check() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let mut report = match PaymentProxy::from_settings(None).await? {
        Some(proxy) => proxy.examine().await,
        None => json!({ "ok": false, "state": "off", "routes": [] }),
    };
    report["checked_at"] = json!(now);
    let _ = laravel::cache::put(HEALTH_CACHE, &report.to_string(), 365.days()).await;

    let state = report["state"].as_str().unwrap_or("down").to_owned();
    let before = laravel::cache::get::<String>(ALERT_STATE_CACHE).await.ok().flatten();
    let alerted = laravel::cache::get::<i64>(ALERT_AT_CACHE)
        .await
        .ok()
        .flatten()
        .unwrap_or(0);
    let broken = matches!(state.as_str(), "degraded" | "down");
    let changed = before.as_deref() != Some(state.as_str());
    if (changed && (before.is_some() || broken)) || (broken && now - alerted >= REMIND_AFTER) {
        let _ = crate::services::platform::notify_admins_telegram(&describe(&report)).await;
        let _ = laravel::cache::put(ALERT_AT_CACHE, &now, 365.days()).await;
    }
    let _ = laravel::cache::put(ALERT_STATE_CACHE, &state, 365.days()).await;
    if broken {
        tracing::warn!(target: "irboard::payment", report = %report, "payment proxy check");
    }
    Ok(report)
}

/// The admins' message for a [`check`] report.
pub fn describe(report: &Value) -> String {
    let state = report.get("state").and_then(Value::as_str).unwrap_or("down");
    let title = match state {
        "off" => {
            return "⚠️ پروکسی درگاه پرداخت خاموش است.\nدرخواست‌های زیبال مستقیم از سرور اصلی فرستاده می‌شوند و زیبال آدرس آن را می‌بیند.".into();
        }
        "ok" => "✅ پروکسی درگاه پرداخت سالم است.",
        "degraded" => "⚠️ پروکسی درگاه پرداخت از یک راه قطع است؛ پرداخت از راه دیگر انجام می‌شود.",
        _ => {
            "❌ پروکسی درگاه پرداخت قطع است.\nتا وصل نشود پرداخت زیبال انجام نمی‌شود (راه مستقیم برای پنهان ماندن سرور بسته است)."
        }
    };
    let mut lines = vec![title.to_owned()];
    let routes = report
        .get("routes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for route in &routes {
        let label = match route["label"].as_str().unwrap_or("") {
            "tunnel" => "تونل",
            "public" => "آدرس عمومی",
            "proxy" => "پروکسی",
            other => other,
        };
        let status = route["status"].as_str().unwrap_or("unreachable");
        let text = match status {
            "ok" => "✅ سالم",
            "ok_old_proxy" => "✅ سالم (فایل پروکسی قدیمی است؛ رسیدن به زیبال را نمی‌سنجد)",
            "secret_rejected" => "❌ کلید را نپذیرفت (MIRROR_SYNC_SECRET دو سرور یکی نیست)",
            "unreachable" => "❌ در دسترس نیست",
            "transport_error" => "❌ خطای اتصال یا گواهی",
            "gateway_unreachable" => "❌ از ایران به زیبال نمی‌رسد",
            "bad_answer" => "❌ جواب نامعتبر",
            other => other,
        };
        let mut line = format!("• {label}: {text}");
        if matches!(status, "unreachable" | "transport_error" | "bad_answer")
            && let Some(detail) = route["detail"].as_str()
        {
            line.push_str(" - ");
            line.push_str(detail);
        }
        lines.push(line);
    }
    if routes.is_empty() {
        lines.push("• آدرس پروکسی قابل استفاده نیست.".to_owned());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(url: &str, callback: &str) -> Vec<(&'static str, String, bool)> {
        ways(url, site_of(callback).as_deref())
            .into_iter()
            .map(|way| (way.label, way.url, way.resolve.is_some()))
            .collect()
    }

    #[test]
    fn a_tunnel_is_reached_on_this_machine_under_the_sites_name() {
        assert_eq!(
            seen(
                "https://127.0.0.1:19443/payment_proxy.php",
                "https://shop.example.com/api/v1/guest/payment/notify/ZibalPayment"
            ),
            [
                (
                    "tunnel",
                    "https://shop.example.com:19443/payment_proxy.php".to_owned(),
                    true
                ),
                ("public", "https://shop.example.com/payment_proxy.php".to_owned(), false),
            ]
        );
    }

    #[test]
    fn a_public_proxy_and_a_site_without_a_name_have_one_way() {
        assert_eq!(
            seen("https://relay.example.com/p.php?x=1", "https://shop.example.com/n"),
            [("proxy", "https://relay.example.com/p.php?x=1".to_owned(), false)]
        );
        for callback in [
            "https://10.0.0.1/n",
            "https://localhost/n",
            "",
            "https://-bad.example/n",
        ] {
            assert_eq!(
                seen("https://127.0.0.1:19443/p.php", callback),
                [("tunnel", "https://127.0.0.1:19443/p.php".to_owned(), false)],
                "{callback}"
            );
        }
        assert!(seen("ftp://relay.example.com/p.php", "https://shop.example.com/n").is_empty());
        assert!(seen("not a url", "https://shop.example.com/n").is_empty());
    }
}
