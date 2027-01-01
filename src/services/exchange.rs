//! The dollar rate, in toman, that every price written in dollars is multiplied by.
//!
//! - [`current`] is what prices are worked out with. It never asks the network, so an order does
//!   not wait for a slow site: the last reading, else the last good one, else [`FALLBACK`].
//! - [`refresh`] reads the market. The scheduler does it every few minutes, the admin's button at
//!   once.
//! - A rate typed into the settings page is used as it is, and the market is left alone.
//!
//! The market is an optional relay inside Iran (it publishes the median of several sources) and two
//! public pages. Two, because a page that changes its markup stops answering without a word. A wrong
//! number is worse than an old one, since every plan would be sold at it: each page is read at the
//! mark it puts on the dollar, never by its position, and a reading far from the last one is refused.

use super::{
    payments::{latin_digits, money},
    platform, settings,
};
use crate::models::{Plan, PlanExtra};
use laravel::{http::client, model::update, time::ToSpan};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

const RATE: &str = "exchange_rate_usd";
/// When [`RATE`] was read.
const READ_AT: &str = "exchange_rate_updated_at";
/// When any source last gave a reading of the market as it is now.
const FRESH_AT: &str = "exchange_fresh_at";
/// When the relay's last reading was taken, by its own clock.
const RELAY_READ_AT: &str = "exchange_relay_read_at";
pub const LAST_GOOD: &str = "exchange_last_good";
const WATCH_STATE: &str = "exchange_watch_state";
/// The admin's own rate; empty while the market decides.
pub const MANUAL: &str = "exchange_rate_manual";
pub const RELAY_URL: &str = "exchange_relay_url";

/// Seconds a reading is used before the market is asked again.
const READ_WINDOW: i64 = 900;
/// Seconds a reading is young enough to judge the next one by.
const COMPARABLE: i64 = 3600;
/// Seconds after which the relay's reading is only a last resort.
const RELAY_MAX_AGE: i64 = 7200;
/// Seconds without a fresh reading before the admins are told.
const ALERT_AFTER: i64 = 7200;
/// Seconds between two messages about the same trouble.
const REPEAT: i64 = 6 * 3600;
/// Used only by a panel that never got a reading.
const FALLBACK: i64 = 210_000;

const ALANCHAND: &str = "https://alanchand.com/";
const TGJU: &str = "https://www.tgju.org/profile/price_dollar_rl";
const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36";

pub const PERIODS: [&str; 8] = [
    "month_price",
    "quarter_price",
    "half_year_price",
    "year_price",
    "two_year_price",
    "three_year_price",
    "onetime_price",
    "reset_price",
];

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Reading {
    rate: i64,
    source: String,
    at: i64,
}

/// What a panel says about its rate.
#[derive(Clone, Debug)]
pub struct Rate {
    pub toman: i64,
    /// When it was read; `None` for a panel that never got a reading, and for a typed one.
    pub read_at: Option<i64>,
    /// Typed by the admin.
    pub manual: bool,
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// Could this be a dollar price at all? The band is about catching half a number or a gold price; it
/// has no opinion on what a dollar may cost.
fn valid(rate: i64) -> bool {
    (50_000..=2_000_000).contains(&rate)
}

/// Is this the currency that was read last time? Within the hour a dollar moves by percents: a third
/// is another number, not another price.
fn plausible(rate: i64, last: Option<i64>) -> bool {
    let Some(last) = last.filter(|last| *last > 0) else {
        return true;
    };
    let far = (rate - last).abs() as f64 / last as f64 > 0.35;
    if far {
        tracing::warn!(target: "irboard::exchange", last, rate, "a reading was refused: too far from the last one");
    }
    !far
}

async fn stored(key: &str) -> laravel::Result<Option<i64>> {
    Ok(Some(settings::get_i64(key, 0).await?).filter(|value| *value > 0))
}

async fn last_good() -> laravel::Result<Option<Reading>> {
    Ok(settings::get(LAST_GOOD)
        .await?
        .and_then(|text| serde_json::from_str(&text).ok()))
}

/// The rate in what an admin typed: `۲۹۸٬۵۰۰` as well as `298500`; `None` when the field is empty.
pub fn typed(text: &str) -> laravel::Result<Option<i64>> {
    let text = latin_digits(text.trim());
    if text.is_empty() {
        return Ok(None);
    }
    let digits: String = text.chars().filter(|c| !matches!(c, ',' | '٬' | '،' | ' ')).collect();
    match digits.parse() {
        Ok(rate) if valid(rate) => Ok(Some(rate)),
        _ => Err(laravel::abort_with(
            422,
            "نرخ دستی دلار باید بین ۵۰٬۰۰۰ و ۲٬۰۰۰٬۰۰۰ تومان باشد، یا خالی بماند.",
        )),
    }
}

async fn manual() -> laravel::Result<Option<i64>> {
    Ok(typed(&settings::get_or(MANUAL, "").await?).unwrap_or_default())
}

/// Uses `rate` from now on instead of the market; `None` goes back to the market.
pub async fn set_manual(rate: Option<i64>) -> laravel::Result<()> {
    let rate = rate.map(|rate| rate.to_string()).unwrap_or_default();
    typed(&rate)?;
    settings::set(MANUAL, rate).await
}

pub async fn state() -> laravel::Result<Rate> {
    if let Some(toman) = manual().await? {
        return Ok(Rate {
            toman,
            read_at: None,
            manual: true,
        });
    }
    if let Some(toman) = stored(RATE).await? {
        return Ok(Rate {
            toman,
            read_at: stored(READ_AT).await?,
            manual: false,
        });
    }
    let last = last_good().await?;
    Ok(Rate {
        toman: last.as_ref().map_or(FALLBACK, |last| last.rate),
        read_at: last.map(|last| last.at),
        manual: false,
    })
}

/// The rate prices are worked out with right now.
pub async fn current() -> laravel::Result<i64> {
    Ok(state().await?.toman)
}

/// Reads the market when the last reading has served its quarter of an hour, or at once when
/// `forced`, and answers the rate in use afterwards. A forced reading is not compared with the last
/// one: the person who asks for it sees the number.
pub async fn refresh(forced: bool) -> laravel::Result<i64> {
    if let Some(rate) = manual().await? {
        return Ok(rate);
    }
    let last = stored(RATE).await?;
    let age = now() - stored(READ_AT).await?.unwrap_or(0);
    if !forced && last.is_some() && age < READ_WINDOW {
        return current().await;
    }
    let comparable = last.filter(|_| !forced && age <= COMPARABLE);
    if let Some(rate) = read_market(comparable).await? {
        settings::set(RATE, rate.to_string()).await?;
        settings::set(READ_AT, now().to_string()).await?;
    } else {
        tracing::warn!(target: "irboard::exchange", "no source gave a dollar rate; the last one stays");
    }
    current().await
}

pub async fn relay_url() -> laravel::Result<Option<String>> {
    let set = settings::get_or(RELAY_URL, "").await?;
    let url = if set.trim().is_empty() {
        std::env::var("EXCHANGE_RELAY_URL").unwrap_or_default()
    } else {
        set
    };
    let url = url.trim();
    Ok((url.starts_with("https://") || url.starts_with("http://")).then(|| url.to_owned()))
}

/// The relay first, while its reading is young; then the pages; then the relay's old reading, which
/// is still a real price.
async fn read_market(last: Option<i64>) -> laravel::Result<Option<i64>> {
    let usable = |rate: &i64| valid(*rate) && plausible(*rate, last);
    let mut old = None;
    if let Some(url) = relay_url().await?
        && let Some((rate, age)) = ask_relay(&url).await.filter(|(rate, _)| usable(rate))
    {
        settings::set(RELAY_READ_AT, (now() - age).to_string()).await?;
        if age <= RELAY_MAX_AGE {
            return fresh(rate, "relay").await.map(Some);
        }
        old = Some(rate);
    }
    for (source, url, read) in [
        ("alanchand", ALANCHAND, alanchand as fn(&str) -> Option<i64>),
        ("tgju", TGJU, tgju),
    ] {
        let Some(page) = fetch_page(url).await else {
            continue;
        };
        match read(&latin_digits(&page)).filter(|rate| valid(*rate)) {
            Some(rate) if usable(&rate) => return fresh(rate, source).await.map(Some),
            Some(_) => {}
            None => {
                tracing::warn!(target: "irboard::exchange", source, "the page has no dollar price where it used to be")
            }
        }
    }
    Ok(old)
}

async fn fresh(rate: i64, source: &str) -> laravel::Result<i64> {
    let at = now();
    settings::set(FRESH_AT, at.to_string()).await?;
    let reading = Reading {
        rate,
        source: source.to_owned(),
        at,
    };
    settings::set(LAST_GOOD, serde_json::to_string(&reading).unwrap_or_default()).await?;
    Ok(rate)
}

/// The relay's price and its age in seconds. One that says it is serving its built-in default has no
/// reading.
async fn ask_relay(url: &str) -> Option<(i64, i64)> {
    let answer = client::get(url)
        .accept_json()
        .timeout(12.seconds())
        .configure_transport(|transport| transport.connect_timeout(Duration::from_secs(6)))
        .await
        .ok()
        .filter(|answer| answer.successful())?
        .json::<Value>()
        .ok()?;
    let field = |name: &str| match answer.get(name) {
        Some(Value::Number(number)) => number.as_f64().map(|number| number as i64),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok().map(|number| number as i64),
        _ => None,
    };
    let placeholder = !matches!(
        answer.get("fallback"),
        None | Some(Value::Null | Value::Bool(false)) | Some(Value::Number(_))
    ) || field("fallback").is_some_and(|fallback| fallback != 0);
    if placeholder {
        tracing::warn!(target: "irboard::exchange", "the relay is serving its own default, not a reading");
        return None;
    }
    let at = field("timestamp").unwrap_or_else(now);
    Some((field("price")?, (now() - at).max(0)))
}

async fn fetch_page(url: &str) -> Option<String> {
    let page = client::get(url)
        .header("User-Agent", BROWSER)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "fa-IR,fa;q=0.9")
        .timeout(15.seconds())
        .await
        .ok()?;
    if !page.successful() {
        return None;
    }
    let page = page.text();
    (page.len() >= 1000).then(|| page.into_owned())
}

/// The number at the start of an element's text: `210,600<span …`.
fn leading_number(text: &str) -> Option<i64> {
    let digits: String = text
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, ',' | '٬' | '،'))
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// The dollar on alanchand.com, in toman. The page marks the numbers it updates by itself; before
/// that it was the price cell of a row named after the dollar.
fn alanchand(page: &str) -> Option<i64> {
    let live = page.split("data-live=\"c.usd\"").skip(1).find_map(|rest| {
        let (rest_of_tag, text) = rest.split_once('>')?;
        // `s` is the price people buy at; a mark for another figure of the dollar names another field.
        if rest_of_tag.contains("data-f=") && !rest_of_tag.contains("data-f=\"s\"") {
            return None;
        }
        leading_number(text).filter(|rate| valid(*rate))
    });
    live.or_else(|| {
        let row = page.split_once("title=\"قیمت دلار آمریکا\"")?.1;
        let row = row.split_once("</tr>").map_or(row, |(row, _)| row);
        leading_number(row.split_once("sellPrice")?.1.split_once('>')?.1)
    })
}

/// The dollar on tgju.org. The page is in rial.
fn tgju(page: &str) -> Option<i64> {
    let cell = page.split_once("data-col=\"info.last_trade.PDrCotVal\"")?.1;
    Some(leading_number(cell.split_once('>')?.1)? / 10)
}

/// A price in toman for a price in dollars, down to a full thousand.
pub fn toman(usd: f64, rate: i64) -> i64 {
    ((usd * rate as f64) as i64).div_euclid(1000) * 1000
}

/// The prices a plan has in dollars, by period.
pub(super) fn usd_prices(extra: &PlanExtra) -> BTreeMap<String, f64> {
    serde_json::from_str::<BTreeMap<String, Value>>(&extra.usd_prices_json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(period, usd)| {
            let usd = usd.as_f64().or_else(|| usd.as_str()?.trim().parse().ok())?;
            Some((period, usd))
        })
        .collect()
}

/// Works the toman prices of every plan with prices in dollars out anew, unless they already are
/// from this rate. Answers how many plans changed.
pub async fn sync_prices(forced: bool) -> laravel::Result<usize> {
    let rate = current().await?;
    let mut synced = 0;
    for mut extra in PlanExtra::query().get().await? {
        let usd = usd_prices(&extra);
        if usd.is_empty() || (!forced && extra.last_exchange_rate == rate) {
            continue;
        }
        let price = |period: &str, before: Option<i64>| usd.get(period).map(|usd| toman(*usd, rate)).or(before);
        let month_price = price("month_price", extra.month_price);
        update!(extra {
            month_price,
            quarter_price: price("quarter_price", extra.quarter_price),
            half_year_price: price("half_year_price", extra.half_year_price),
            year_price: price("year_price", extra.year_price),
            two_year_price: price("two_year_price", extra.two_year_price),
            three_year_price: price("three_year_price", extra.three_year_price),
            onetime_price: price("onetime_price", extra.onetime_price),
            reset_price: price("reset_price", extra.reset_price),
            last_exchange_rate: rate,
        })
        .await?;
        if let Some(price) = month_price
            && let Some(mut plan) = Plan::find(extra.plan_id).await?
        {
            update!(plan { price }).await?;
        }
        synced += 1;
    }
    Ok(synced)
}

/// The other way round: the dollar prices of plans that have some, from their prices in toman.
pub async fn sync_usd_prices() -> laravel::Result<usize> {
    let rate = current().await?;
    let mut synced = 0;
    for mut extra in PlanExtra::query().get().await? {
        let mut usd = usd_prices(&extra);
        if usd.is_empty() {
            continue;
        }
        for (period, price) in prices(&extra) {
            if let Some(price) = price.filter(|price| *price > 0) {
                usd.insert(period.to_owned(), (price as f64 / rate as f64 * 100.0).round() / 100.0);
            }
        }
        update!(extra {
            usd_prices_json: json!(usd).to_string(),
            last_exchange_rate: rate,
        })
        .await?;
        synced += 1;
    }
    Ok(synced)
}

/// A plan's prices in toman by period, in the order the plan form lists them.
pub fn prices(extra: &PlanExtra) -> [(&'static str, Option<i64>); 8] {
    [
        (PERIODS[0], extra.month_price),
        (PERIODS[1], extra.quarter_price),
        (PERIODS[2], extra.half_year_price),
        (PERIODS[3], extra.year_price),
        (PERIODS[4], extra.two_year_price),
        (PERIODS[5], extra.three_year_price),
        (PERIODS[6], extra.onetime_price),
        (PERIODS[7], extra.reset_price),
    ]
}

/// How long ago, in full minutes and in words.
pub fn minutes_ago(at: i64) -> (i64, String) {
    let minutes = (now() - at).max(0) / 60;
    let text = match minutes {
        0 => "همین الان".to_owned(),
        1..60 => format!("{minutes} دقیقه پیش"),
        _ => format!("{} ساعت پیش", minutes / 60),
    };
    (minutes, text)
}

/// What has been reported, and since when a panel without a reading has been waiting for one.
#[derive(Default, Deserialize, Serialize)]
struct Watch {
    since: Option<i64>,
    /// When each trouble was last reported.
    #[serde(default)]
    sent: BTreeMap<String, i64>,
}

/// Tells the admins on Telegram when the rate stops following the market: once when it starts, again
/// every six hours, and once when it is over. Two different troubles:
///
/// - `frozen`: no source gave a fresh reading, plans are sold at an old rate;
/// - `relay`: only the relay is silent, and the panel reads the market itself.
pub async fn watch() -> laravel::Result<usize> {
    if manual().await?.is_some() {
        settings::set(WATCH_STATE, "").await?;
        return Ok(0);
    }
    refresh(false).await?;
    let now = now();
    let mut state: Watch = settings::get(WATCH_STATE)
        .await?
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    // A panel that never reached any source counts from the first time it was watched.
    let since = *state.since.get_or_insert(now);
    let last = last_good().await?;
    let frozen = now - stored(FRESH_AT).await?.unwrap_or(since);
    let relay = match relay_url().await? {
        Some(_) => now - stored(RELAY_READ_AT).await?.unwrap_or(since),
        None => 0,
    };
    let mut sent = 0;
    for (trouble, age) in [("frozen", frozen), ("relay", relay)] {
        let reported = state.sent.get(trouble).copied();
        let text = if age > ALERT_AFTER {
            if reported.is_some_and(|at| now - at < REPEAT) {
                continue;
            }
            state.sent.insert(trouble.to_owned(), now);
            let hours = age / 3600;
            if trouble == "frozen" {
                format!(
                    "🔴 نرخ دلار {hours} ساعت است از هیچ منبعی تازه نشده.\nقیمت پلن‌ها روی نرخ {} تومان مانده است.",
                    money(current().await?)
                )
            } else {
                let mut text = format!("⚠️ سرور ایران (رله) {hours} ساعت است نرخ دلار تازه نداده.");
                if let Some(last) = last.as_ref().filter(|_| frozen <= ALERT_AFTER) {
                    text.push_str(&format!(
                        "\nپنل فعلاً نرخ را مستقیم از {} می‌خواند: {} تومان.",
                        last.source,
                        money(last.rate)
                    ));
                }
                text
            }
        } else if reported.is_some() {
            state.sent.remove(trouble);
            if trouble == "frozen" {
                let rate = last.as_ref().map_or_else(|| "?".to_owned(), |last| money(last.rate));
                format!("نرخ دلار دوباره به‌روز می‌شود: {rate} تومان. ✅")
            } else {
                "سرور ایران (رله) دوباره نرخ دلار تازه می‌دهد. ✅".to_owned()
            }
        } else {
            continue;
        };
        tracing::warn!(target: "irboard::exchange", text, "exchange:watch");
        platform::notify_admins_telegram_by_switch(&text).await?;
        sent += 1;
    }
    settings::set(WATCH_STATE, serde_json::to_string(&state).unwrap_or_default()).await?;
    Ok(sent)
}

/// One message that says the alarm works.
pub async fn test_alarm() -> laravel::Result<usize> {
    platform::notify_admins_telegram_by_switch(
        "🔔 آزمایش هشدار نرخ دلار\nاگر این پیام رسیده، هشدار تلگرامی نرخ دلار کار می‌کند.",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dollar_is_read_where_each_page_marks_it() {
        // alanchand.com on 2026-12-31: the euro first, and other figures of the dollar around it.
        let page = latin_digits(
            r#"<b data-live="c.eur" data-f="s">۳۴۵,۶۰۰</b><i data-live="c.usd" data-f="b">۲۹۷,۰۰۰</i>
               <b elementtiming="ac-price" data-live="c.usd" data-f="s">۲۹۸,۵۰۰</b>"#,
        );
        assert_eq!(alanchand(&page), Some(298_500));
        // The row it had before, whose cell goes on after the number.
        let row = latin_digits(
            r#"<tr title="قیمت یورو"><td class="sellPrice">۳۴۵,۶۰۰</td></tr>
               <tr id="x" title="قیمت دلار آمریکا"><td class="buyPrice">۲۰۹,۰۰۰</td>
               <td class="sellPrice text-center">۲۱۰,۶۰۰<span>▲</span></td></tr>"#,
        );
        assert_eq!(alanchand(&row), Some(210_600));
        // A row without a price must not take the next currency's.
        let empty = r#"<tr title="قیمت دلار آمریکا"><td>-</td></tr><tr><td class="sellPrice">345,600</td></tr>"#;
        assert_eq!(alanchand(empty), None);
        assert_eq!(alanchand("<b>298,500</b>"), None);

        let page = r#"<td>1</td><td data-col="info.last_trade.PDrCotVal"> 2,949,400</td>"#;
        assert_eq!(tgju(page), Some(294_940));
        assert_eq!(tgju("<td>2,949,400</td>"), None);
    }

    #[test]
    fn a_reading_is_judged_by_the_last_one() {
        assert!(plausible(298_500, None));
        assert!(plausible(298_500, Some(269_000)));
        assert!(!plausible(146_700, Some(269_000)));
        assert!(!valid(2_949_400) && !valid(298) && valid(298_500));
        assert_eq!(toman(1.5, 298_500), 447_000);
        assert_eq!(toman(1.0, 109_990), 109_000);
        assert_eq!(typed(" ۲۹۸٬۵۰۰ ").unwrap(), Some(298_500));
        assert_eq!(typed("298,500").unwrap(), Some(298_500));
        assert_eq!(typed(" ").unwrap(), None);
        assert!(typed("1000").is_err() && typed("dollar").is_err());
    }
}
