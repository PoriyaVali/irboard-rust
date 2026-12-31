//! The Zibal gateway: asking for a payment link, and proving that a payment was made.

use super::{Paid, money, number, proxy::PaymentProxy, text};
use crate::models::{Order, OrderExtra, Payment, PaymentTrack, Posting};
use crate::services::settings;
use laravel::{
    db,
    http::client,
    model::{create, update},
    time::ToSpan,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// What one gateway call may take, retries included: two full tries of the proxy. Checkout and the
/// bank's return reach the panel through the Iran relay, which waits 25 seconds for them.
pub const GATEWAY_BUDGET: Duration = Duration::from_secs(18);
const DIRECT_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy)]
enum Action {
    Request,
    Verify,
    Inquiry,
}

impl Action {
    /// The name drmobjay's payment_proxy.php knows the call by.
    fn name(self) -> &'static str {
        match self {
            Self::Request => "zibal_request",
            Self::Verify => "zibal_verify",
            Self::Inquiry => "zibal_inquiry",
        }
    }

    fn url(self, config: &Value) -> String {
        let (setting, url) = match self {
            Self::Request => ("zibal_endpoint", "https://gateway.zibal.ir/v1/request"),
            Self::Verify => ("zibal_verify_endpoint", "https://gateway.zibal.ir/v1/verify"),
            Self::Inquiry => ("zibal_inquiry_endpoint", "https://gateway.zibal.ir/v1/inquiry"),
        };
        text(config, setting).unwrap_or_else(|| url.to_owned())
    }
}

/// Zibal's answer, or `{}` when there was none.
///
/// With the payment proxy switched on Zibal is reached only through it: Zibal must see the Iran
/// server, never this one. A proxy that cannot be reached fails the call; it never falls back to a
/// direct request.
async fn call(action: Action, config: &Value, params: Value) -> laravel::Result<Value> {
    let deadline = Instant::now() + GATEWAY_BUDGET;
    if let Some(proxy) = PaymentProxy::from_settings(text(config, "zibal_callback").as_deref()).await? {
        return Ok(proxy.send(action.name(), &params, deadline).await);
    }
    let url = action.url(config);
    for attempt in 1..=2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_secs(1) || (attempt > 1 && left < super::proxy::CONNECT_TIMEOUT) {
            break;
        }
        let response = client::post(&url)
            .json(params.clone())
            .accept_json()
            .timeout(left.min(DIRECT_TIMEOUT))
            .configure_transport(|transport| transport.connect_timeout(super::proxy::CONNECT_TIMEOUT))
            .await;
        match response {
            Ok(response) => return Ok(response.json().unwrap_or_else(|_| json!({}))),
            Err(_) => {
                tracing::warn!(target: "irboard::payment", action = action.name(), attempt, "Zibal could not be reached");
            }
        }
    }
    Ok(json!({}))
}

fn merchant(config: &Value) -> laravel::Result<String> {
    text(config, "zibal_merchant")
        .or_else(|| text(config, "merchant"))
        .ok_or_else(|| laravel::abort_with(422, "تنظیمات زیبال ناقص است."))
}

/// A track number as Zibal wrote it: it answers with a number and takes one.
fn track_value(track_id: &str) -> Value {
    track_id
        .parse::<i64>()
        .map_or_else(|_| json!(track_id), |number| json!(number))
}

/// Where the bank sends the customer: the address the admin typed, or this panel's own.
async fn callback(payment: &Payment, config: &Value) -> laravel::Result<String> {
    if let Some(typed) = text(config, "zibal_callback") {
        return Ok(typed.trim_end_matches('/').to_owned());
    }
    let base = match payment
        .notify_domain
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(domain) => domain.to_owned(),
        None => settings::get_or("app_url", &laravel::config().app.url).await?,
    };
    Ok(format!(
        "{}/api/v1/guest/payment/notify/{}",
        base.trim_end_matches('/'),
        payment.payment
    ))
}

fn track_cache(trade_no: &str) -> String {
    format!("zibal_track_{trade_no}")
}

/// The track number of an order's last link, for one the database does not know.
pub(super) async fn cached_track(trade_no: &str) -> Option<String> {
    laravel::cache::get(&track_cache(trade_no)).await.ok().flatten()
}

/// The order is done with: its last track number is not accepted from the cache any more.
pub(super) async fn forget_track(trade_no: &str) {
    let _ = laravel::cache::forget(&track_cache(trade_no)).await;
}

/// Ask Zibal for a payment link for an order; the customer pays its amount and the method's fee.
pub async fn request(order: &Order, extra: &OrderExtra, payment: &Payment) -> laravel::Result<String> {
    let config = super::config(payment);
    let merchant = merchant(&config)?;
    let amount = super::payable(order, extra);
    let trade_no = extra.trade_no.as_str();
    let answer = call(
        Action::Request,
        &config,
        json!({
            "merchant": merchant,
            "amount": amount * 10,
            "callbackUrl": format!("{}/{trade_no}", callback(payment, &config).await?),
            "orderId": trade_no,
            "description": format!("پرداخت سفارش {trade_no}"),
        }),
    )
    .await?;
    let track_id = text(&answer, "trackId").filter(|_| number(&answer, "result") == Some(100));
    let Some(track_id) = track_id else {
        tracing::error!(target: "irboard::payment", trade_no, amount, result = ?answer.get("result"),
            message = ?answer.get("message"), "Zibal did not give a payment link");
        return Err(laravel::abort_with(
            500,
            "درخواست پرداخت ناموفق بود؛ لطفاً چند لحظه دیگر دوباره تلاش کنید.",
        ));
    };

    // The track number is what proves a payment later, so it is kept twice.
    let _ = laravel::cache::put(&track_cache(trade_no), &track_id, 72.hours()).await;
    match PaymentTrack::first_where(PaymentTrack::track_id.eq(&track_id)).await? {
        None => {
            create!(PaymentTrack {
                track_id: &track_id,
                order_id: order.id as i64,
                user_id: order.user_id as i64,
                trade_no,
                payment_id: Some(payment.id as i64),
                amount,
                method: "zibal",
                is_used: false,
                used_at: None::<i64>,
                status: "pending",
                inquiry_fails: 0_i32,
                last_checked_at: None::<i64>,
            })
            .await?;
        }
        Some(track) if track.trade_no == trade_no && !track.is_used => {}
        Some(_) => {
            tracing::error!(target: "irboard::payment", trade_no, track_id, "Zibal gave a track number that is taken");
            return Err(laravel::abort_with(
                500,
                "درخواست پرداخت ناموفق بود؛ لطفاً دوباره تلاش کنید.",
            ));
        }
    }
    tracing::info!(target: "irboard::payment", trade_no, track_id, amount, "Zibal payment link issued");
    Ok(format!("https://gateway.zibal.ir/start/{track_id}"))
}

/// The method a payment was made with: the one its link was asked from (it may have been switched
/// off since, but the customer has paid), else the one the order was sent to, the one the return
/// address names, or the first enabled Zibal method.
pub(super) async fn method_of(
    track: Option<&PaymentTrack>,
    extra: &OrderExtra,
    uuid: Option<&str>,
) -> laravel::Result<Option<Payment>> {
    if let Some(id) = track.and_then(|track| track.payment_id)
        && let Some(payment) = Payment::find(id as u64).await?.filter(super::is_zibal)
    {
        return Ok(Some(payment));
    }
    let enabled: Vec<Payment> = Payment::query()
        .filter(Payment::enable.eq(true))
        .order_by(Payment::sort.asc())
        .get()
        .await?
        .into_iter()
        .filter(super::is_zibal)
        .collect();
    let chosen = extra
        .payment_id
        .and_then(|id| enabled.iter().position(|p| p.id as i64 == id))
        .or_else(|| uuid.and_then(|uuid| enabled.iter().position(|p| p.uuid == uuid)))
        .unwrap_or(0);
    Ok(enabled.into_iter().nth(chosen))
}

/// A payment Zibal confirmed.
pub(super) struct Confirmed {
    /// Toman, as the customer paid it.
    amount: i64,
    /// The card it was paid from, masked.
    pub card: Option<String>,
}

/// Ask Zibal whether the money behind a track number was paid for this order, which also settles
/// it there. `None` when it was not, or Zibal gave no answer.
///
/// The amount and the order Zibal reports must be the ones the link was made for: the number of the
/// order in a return address comes from a browser, so a receipt could be shown for another order.
/// 201 says the payment had been settled at Zibal before - an earlier try whose answer was lost -
/// and is believed when our own record ties the track number to this order, or Zibal names both.
pub(super) async fn verify(
    order: &Order,
    extra: &OrderExtra,
    payment: &Payment,
    track_id: &str,
    track: Option<&PaymentTrack>,
) -> laravel::Result<Option<Confirmed>> {
    let config = super::config(payment);
    let answer = call(
        Action::Verify,
        &config,
        json!({ "merchant": merchant(&config)?, "trackId": track_value(track_id) }),
    )
    .await?;
    let trade_no = extra.trade_no.as_str();
    let refuse = |why: &'static str| {
        tracing::error!(target: "irboard::payment", trade_no, track_id, result = ?answer.get("result"),
            amount = ?answer.get("amount"), order = ?answer.get("orderId"), why, "payment refused");
        Ok(None)
    };

    let reported = number(&answer, "amount");
    let names = text(&answer, "orderId");
    match number(&answer, "result") {
        Some(100) => {}
        Some(201) if track.is_some() || (reported.is_some() && names.is_some()) => {}
        _ => return refuse("not paid"),
    }
    if names.is_some_and(|name| name != trade_no) {
        return refuse("paid for another order");
    }
    let due = super::payable(order, extra);
    let asked = track.map(|track| track.amount);
    let paid = match reported {
        // The link may be older than the last change of the order's amount or method; it is good
        // while it covers the order.
        Some(rial) if rial == due * 10 || asked.is_some_and(|asked| rial == asked * 10 && asked >= due) => rial / 10,
        Some(_) => return refuse("another amount"),
        None => match asked {
            Some(asked) if asked >= due => asked,
            _ => return refuse("no amount"),
        },
    };
    Ok(Some(Confirmed {
        amount: paid,
        card: text(&answer, "cardNumber").and_then(|card| masked(&card)),
    }))
}

/// Zibal's word on a track number, for a payment whose customer did not come back.
pub(super) struct Inquiry {
    pub status: Option<i64>,
}

/// `None` when Zibal gave no usable answer, which says nothing about the payment.
pub(super) async fn inquiry(payment: &Payment, track_id: &str) -> laravel::Result<Option<Inquiry>> {
    let config = super::config(payment);
    let answer = call(
        Action::Inquiry,
        &config,
        json!({ "merchant": merchant(&config)?, "trackId": track_value(track_id) }),
    )
    .await?;
    if number(&answer, "result") != Some(100) {
        tracing::warn!(target: "irboard::payment", track_id, result = ?answer.get("result"), "Zibal inquiry failed");
        return Ok(None);
    }
    Ok(Some(Inquiry {
        status: number(&answer, "status"),
    }))
}

/// Record a confirmed payment: its track number is spent and its order settled together, so the
/// same receipt cannot open anything twice. `None` when it had been spent already.
pub(super) async fn record(
    order: &Order,
    extra: &OrderExtra,
    track_id: &str,
    confirmed: &Confirmed,
) -> laravel::Result<Option<Paid>> {
    Box::pin(db::transaction(async |_| {
        let now = laravel::now().timestamp().as_second();
        // Read again: a code or points may have gone on the order while Zibal was asked.
        let order = Order::find_or_fail(order.id).await?;
        let extra = OrderExtra::find_or_fail(extra.id).await?;
        match PaymentTrack::first_where(PaymentTrack::track_id.eq(track_id)).await? {
            Some(track) if track.is_used => return Ok(None),
            Some(mut track) => {
                update!(track {
                    is_used: true,
                    used_at: Some(now),
                    status: "verified",
                    last_checked_at: Some(now),
                })
                .await?;
            }
            // Known from the cache alone; written down so that it is spent all the same.
            None => {
                create!(PaymentTrack {
                    track_id,
                    order_id: order.id as i64,
                    user_id: order.user_id as i64,
                    trade_no: &extra.trade_no,
                    payment_id: extra.payment_id,
                    amount: confirmed.amount,
                    method: "zibal",
                    is_used: true,
                    used_at: Some(now),
                    status: "verified",
                    inquiry_fails: 0_i32,
                    last_checked_at: Some(now),
                })
                .await?;
            }
        }
        let due = super::payable(&order, &extra);
        let paid = super::record_payment(order.id, track_id).await?;
        if paid != Paid::Already && confirmed.amount > due {
            // Points used, or a cheaper method chosen, after the link was made.
            create!(Posting {
                user_id: order.user_id,
                amount: confirmed.amount - due,
                reference: &format!("payment_excess:{track_id}"),
            })
            .await?;
        }
        Ok(Some(paid))
    }))
    .await
}

/// A payment the bank's return settled.
pub struct Settled {
    pub paid: Paid,
    pub card: Option<String>,
}

/// The bank sent the customer back for this order with this track number: check it with Zibal and
/// record it. `None` when the payment is refused; the reason is in the log.
pub async fn settle(trade_no: &str, track_id: &str, uuid: Option<&str>) -> laravel::Result<Option<Settled>> {
    let Some(extra) = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no)).await? else {
        return Ok(None);
    };
    let order = Order::find_or_fail(extra.order_id).await?;
    let track = PaymentTrack::first_where(PaymentTrack::track_id.eq(track_id)).await?;
    let known = match &track {
        Some(track) => !track.is_used && track.trade_no == trade_no,
        None => cached_track(trade_no).await.as_deref() == Some(track_id),
    };
    if !known {
        tracing::error!(target: "irboard::payment", trade_no, track_id, used = track.as_ref().map(|t| t.is_used),
            belongs_to = track.as_ref().map(|t| t.trade_no.as_str()), "payment refused: not this order's track number");
        return Ok(None);
    }
    let Some(payment) = method_of(track.as_ref(), &extra, uuid).await? else {
        tracing::error!(target: "irboard::payment", trade_no, "no Zibal method to check the payment with");
        return Ok(None);
    };
    let Some(confirmed) = verify(&order, &extra, &payment, track_id, track.as_ref()).await? else {
        return Ok(None);
    };
    let paid = record(&order, &extra, track_id, &confirmed).await?;
    if let Some(paid) = paid {
        tracing::info!(target: "irboard::payment", trade_no, track_id, ?paid, amount = money(confirmed.amount),
            "payment recorded");
    }
    Ok(paid.map(|paid| Settled {
        paid,
        card: confirmed.card,
    }))
}

/// The first six and last four digits of a card, or `None` for anything too short to be one.
fn masked(card: &str) -> Option<String> {
    let digits: String = card.chars().filter(char::is_ascii_digit).collect();
    if digits.len() < 10 {
        return None;
    }
    let stars = "*".repeat((digits.len() - 10).max(6));
    Some(format!("{}{stars}{}", &digits[..6], &digits[digits.len() - 4..]))
}

#[cfg(test)]
mod tests {
    use super::masked;

    #[test]
    fn a_card_keeps_its_ends() {
        assert_eq!(masked("6037991122334455").as_deref(), Some("603799******4455"));
        assert_eq!(masked("603799****4455").as_deref(), Some("603799******4455"));
        assert_eq!(masked("6037"), None);
    }
}
