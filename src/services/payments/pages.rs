//! The page the bank sends a customer back to. It checks the payment and records it, then says how
//! it went and leads back to where the customer began: the site, the app, or the bot.
//!
//! The bank reads nothing here, so the answer is always this page, whatever went wrong.

use super::{Paid, money, notices, number, text, zibal};
use crate::models::{Order, OrderExtra, PaymentTrack};
use crate::services::{delivery, settings};
use laravel::view::{View, data, view};
use percent_encoding::utf8_percent_encode;
use serde_json::Value;

const NOT_PAID: &str = "پرداخت انجام نشد. لطفاً دوباره تلاش کنید.";
const UNCONFIRMED: &str =
    "پرداخت تأیید نشد. اگر مبلغی از حساب شما کم شده است، چند دقیقه دیگر وضعیت سفارش را بررسی کنید.";
const BUSY: &str = "پرداخت در حال پردازش است؛ چند لحظه دیگر وضعیت سفارش را بررسی کنید.";
const FAILED: &str = "خطا در پردازش پرداخت؛ چند دقیقه دیگر وضعیت سفارش را بررسی کنید.";

/// What the page says.
struct Outcome {
    paid: bool,
    text: &'static str,
}

impl Outcome {
    fn failed(text: &'static str) -> Self {
        Self { paid: false, text }
    }
}

/// The bank sent a customer back. `place` is what the address says after the method's name: the
/// order's trade number, or in links older versions made the method's uuid, alone or before the
/// trade number. `input` is what Zibal added: `success`, `trackId` and `orderId`.
pub async fn bank_return(method: &str, place: &[&str], input: &Value) -> laravel::Result<View> {
    let track_id = text(input, "trackId");
    let Some(extra) = order_of(place, input, track_id.as_deref()).await? else {
        tracing::warn!(target: "irboard::payment", method, track_id, "a customer came back for an order nobody knows");
        return page(None, Outcome::failed(NOT_PAID)).await;
    };
    let trade_no = extra.trade_no;
    let uuid = place.first().copied().filter(|uuid| *uuid != trade_no);
    let track_id = track_id.filter(|_| number(input, "success") == Some(1) && super::is_zibal_name(method));
    let outcome = match settle(&trade_no, track_id.as_deref(), uuid).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::error!(target: "irboard::payment", trade_no, error = %error, "a payment could not be settled");
            Outcome::failed(FAILED)
        }
    };
    page(Some(&trade_no), outcome).await
}

/// The order a return is for: the one the address names, or Zibal does, or the track number's.
async fn order_of(place: &[&str], input: &Value, track_id: Option<&str>) -> laravel::Result<Option<OrderExtra>> {
    let mut names: Vec<String> = place.last().map(|name| (*name).to_owned()).into_iter().collect();
    names.extend(text(input, "orderId"));
    for trade_no in names {
        if let Some(extra) = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade_no)).await? {
            return Ok(Some(extra));
        }
    }
    match track_id {
        Some(track_id) => match PaymentTrack::first_where(PaymentTrack::track_id.eq(track_id)).await? {
            Some(track) => OrderExtra::first_where(OrderExtra::trade_no.eq(&track.trade_no)).await,
            None => Ok(None),
        },
        None => Ok(None),
    }
}

async fn read(trade_no: &str) -> laravel::Result<(Order, OrderExtra)> {
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    Ok((Order::find_or_fail(extra.order_id).await?, extra))
}

/// `track_id` is `None` when the bank says that nothing was paid.
async fn settle(trade_no: &str, track_id: Option<&str>, uuid: Option<&str>) -> laravel::Result<Outcome> {
    if let Some(outcome) = settled(trade_no).await? {
        return Ok(outcome);
    }
    let done = super::exclusively(trade_no, || async {
        // The return this one waited for may have settled the order.
        if let Some(outcome) = settled(trade_no).await? {
            return Ok((outcome, None));
        }
        let Some(track_id) = track_id else {
            return Ok((Outcome::failed(NOT_PAID), None));
        };
        let Some(payment) = zibal::settle(trade_no, track_id, uuid).await? else {
            return Ok((Outcome::failed(UNCONFIRMED), None));
        };
        let (order, extra) = read(trade_no).await?;
        let text = bought(&order, &extra).await?;
        Ok((Outcome { paid: true, text }, Some(payment)))
    })
    .await?;
    let Some((outcome, payment)) = done else {
        return Ok(Outcome::failed(BUSY));
    };
    if payment.as_ref().is_none_or(|payment| payment.paid != Paid::Already) {
        tell(trade_no, &outcome, payment.and_then(|payment| payment.card)).await?;
    }
    Ok(outcome)
}

/// What to say about an order no payment is waited for any more. A cancelled one is not among them:
/// its payment may still have come in.
async fn settled(trade_no: &str) -> laravel::Result<Option<Outcome>> {
    let (order, extra) = read(trade_no).await?;
    Ok(match order.status.as_str() {
        "pending" | "cancelled" => None,
        "paid" | "completed" | "processing" | "refunded" => Some(Outcome {
            paid: true,
            text: bought(&order, &extra).await?,
        }),
        _ => Some(Outcome::failed("سفارش قبلاً پردازش شده است.")),
    })
}

/// What the customer got for their money.
async fn bought(order: &Order, extra: &OrderExtra) -> laravel::Result<&'static str> {
    if order.status == "refunded" {
        return Ok("پرداخت سفارش لغوشده به کیف پول شما برگشت.");
    }
    if extra.is_gift {
        return Ok("کد هدیه در سفارش‌های شما قابل مشاهده و کپی است.");
    }
    Ok(match extra.period.as_str() {
        "product" => "خرید شما ثبت شد؛ اطلاعات آن در «سفارش‌ها» قابل مشاهده است.",
        "deposit" => "کیف پول شما شارژ شد!",
        _ if delivery::is_reserved(order.id).await? => {
            "بسته شما رزرو شد و بعد از تمام شدن اشتراک فعلی، خودکار فعال می‌شود."
        }
        _ => "اشتراک شما فعال شد!",
    })
}

/// The admins hear of a payment, and a customer of the bot of its end, while the page is on its
/// way: the customer does not wait for Telegram.
async fn tell(trade_no: &str, outcome: &Outcome, card: Option<String>) -> laravel::Result<()> {
    let (order, extra) = read(trade_no).await?;
    let (paid, text) = (outcome.paid, outcome.text);
    laravel::task::background(async move {
        if paid {
            notices::gateway_paid(&order, &extra, card.as_deref()).await?;
        }
        if extra.source == "telegram" {
            let outcome = if paid { Ok(text) } else { Err(text) };
            notices::gateway_result(&order, &extra, shown_amount(&order, &extra), outcome).await?;
        }
        Ok(())
    })
}

/// What an order cost: the part paid at the bank, or all of it when the wallet paid.
fn shown_amount(order: &Order, extra: &OrderExtra) -> i64 {
    if order.amount > 0 {
        order.amount
    } else {
        extra.balance_amount
    }
}

async fn page(trade_no: Option<&str>, outcome: Outcome) -> laravel::Result<View> {
    let order = match trade_no {
        Some(trade_no) => Some(read(trade_no).await?),
        None => None,
    };
    let source = order.as_ref().map_or("", |(_, extra)| extra.source.as_str());
    // `wait` is the time in milliseconds after which the page goes on by itself.
    let (link, button, wait) = match (source, bot_link().await?) {
        ("app", _) => {
            let extra = order.as_ref().map(|(_, extra)| extra);
            let mut link = format!(
                "hiddify://payment-result?status={}&trade_no={}",
                if outcome.paid { "success" } else { "failed" },
                utf8_percent_encode(trade_no.unwrap_or_default(), super::UNRESERVED),
            );
            if extra.is_some_and(|extra| extra.is_gift) {
                link.push_str("&is_gift=1");
            }
            (link, "بازگشت به برنامه", 800)
        }
        ("telegram", Some(bot)) => (bot, "بازگشت به ربات", 0),
        _ => (site_link(outcome.paid, trade_no).await?, "بازگشت به سایت", 5000),
    };
    Ok(view(
        "payment_result",
        data! {
            paid => outcome.paid,
            text => outcome.text,
            trade_no,
            amount => order.as_ref().map(|(order, extra)| money(shown_amount(order, extra))),
            link,
            button,
            wait,
        },
    )
    .with_header("Cache-Control", "no-store"))
}

/// The bot's address, when its name is known.
async fn bot_link() -> laravel::Result<Option<String>> {
    let name = settings::get_or("telegram_bot_username", "").await?;
    let name = name.trim().trim_start_matches('@');
    let known = (5..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    Ok(known.then(|| format!("https://t.me/{name}")))
}

/// The customer's dashboard, or after a failure the page to pay again from.
async fn site_link(paid: bool, trade_no: Option<&str>) -> laravel::Result<String> {
    let front = settings::get_or("frontend_url", "").await?;
    let front = front.trim().trim_end_matches('/');
    if !front.is_empty() {
        let login = settings::get_or("frontend_login_path", "").await?;
        let login = Some(login.trim().trim_start_matches('/'))
            .filter(|path| !path.is_empty())
            .unwrap_or("index.html");
        let page = if paid { "dashboard" } else { "dashboard/store" };
        return Ok(format!("{front}/{login}#/{page}"));
    }
    let base = settings::get_or("app_url", &laravel::config().app.url).await?;
    let page = match trade_no {
        Some(trade_no) if !paid => format!("order/{}", utf8_percent_encode(trade_no, super::UNRESERVED)),
        _ => "dashboard".to_owned(),
    };
    Ok(format!("{}/#/{page}", base.trim_end_matches('/')))
}
