//! Everything a customer's money passes on its way to an order: the methods an admin has set up
//! ([`methods`]), which one is used and what its fee is ([`start`]), the Zibal gateway ([`zibal`])
//! and the proxy in front of it ([`proxy`]), card transfers ([`cards`]) and their receipts
//! ([`receipts`]), the page the bank sends the customer
//! back to ([`pages`]), the Telegram bot's screens for it ([`bot`]) and what Telegram says about it
//! all ([`notices`]), what happens to a payment nobody came back for ([`recovery`]), and a look at
//! what may have gone wrong ([`audit`]).
//!
//! Whatever way it came, a payment ends in [`record_payment`].
//!
//! An order is opened inside a few transactions and a lock, and each of those would double the size
//! of the future it runs; so the steps in between are boxed, or a page would need more stack than a
//! thread has.

pub mod audit;
pub(crate) mod bot;
pub mod cards;
pub mod methods;
pub(crate) mod notices;
pub mod pages;
pub mod proxy;
pub mod receipts;
pub mod recovery;
pub mod zibal;

use crate::models::{Coupon, CouponUsage, Order, OrderExtra, Payment, Posting};
use crate::services::{commerce, settings};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{
    cache::LockTimeout,
    db,
    model::{create, update},
    time::ToSpan,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

/// What PHP's `rawurlencode` leaves as it is.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

pub fn is_zibal(payment: &Payment) -> bool {
    is_zibal_name(&payment.payment)
}

pub fn is_zibal_name(method: &str) -> bool {
    method.eq_ignore_ascii_case("zibal") || method.eq_ignore_ascii_case("zibalpayment")
}

pub fn is_card(payment: &Payment) -> bool {
    payment.payment.eq_ignore_ascii_case("card2card")
}

pub(crate) fn config(payment: &Payment) -> Value {
    serde_json::from_str(&payment.config_json).unwrap_or_else(|_| json!({}))
}

/// A setting of a payment method as the admin typed it, or `None` when it is empty.
pub(crate) fn text(config: &Value, key: &str) -> Option<String> {
    let text = match config.get(key)? {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// A number an admin typed: Persian or Latin digits, with or without thousands separators.
pub(crate) fn number(config: &Value, key: &str) -> Option<i64> {
    let digits: String = latin_digits(&text(config, key)?)
        .chars()
        .filter(|c| !matches!(c, ',' | '٬' | '،' | ' ' | '_'))
        .collect();
    digits.parse().ok()
}

pub(crate) fn latin_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            other => other,
        })
        .collect()
}

/// Why something was refused, for the person it was refused to. Only the text of an abort was written
/// for people; any other error is logged, and they are asked to try again.
pub(crate) fn why(error: &laravel::Error) -> String {
    if error.type_name().ends_with("::HttpError") {
        return error.to_string();
    }
    tracing::error!(target: "irboard::payment", error = %error, "a step of an order failed");
    "این کار فعلاً ممکن نیست؛ کمی بعد دوباره تلاش کنید.".into()
}

/// `1234567` as `1,234,567`.
pub(crate) fn money(amount: i64) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if amount < 0 {
        out.push('-');
    }
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What a method adds to an order's amount: a percentage of it, a fixed sum, or both.
pub fn handling_fee(payment: &Payment, amount: i64) -> Option<i64> {
    let fixed = payment.handling_fee_fixed.unwrap_or(0);
    let percent = payment
        .handling_fee_percent
        .as_deref()
        .and_then(|p| latin_digits(p).trim().parse::<f64>().ok())
        .filter(|p| p.is_finite())
        .unwrap_or(0.0);
    if fixed == 0 && percent == 0.0 {
        return None;
    }
    let fee = (amount as f64 * (percent / 100.0) + fixed as f64).round() as i64;
    Some(fee.max(0))
}

/// What the customer has to transfer for an order: its amount and the method's fee.
pub fn payable(order: &Order, extra: &OrderExtra) -> i64 {
    order.amount + extra.handling_amount.unwrap_or(0)
}

/// What a checkout leads to.
pub enum Checkout {
    /// Nothing was left to pay; the order is open.
    Opened,
    /// The bank, or the transit page in front of it.
    Redirect(String),
    /// What the customer needs to transfer the money by card.
    Card(Value),
}

/// Begin paying a pending order of this customer with the chosen method (the first enabled one when
/// none is chosen). `source` is set when the checkout names where the customer should return to.
pub async fn start(
    user_id: u64,
    trade_no: &str,
    method: Option<u64>,
    source: Option<&str>,
) -> laravel::Result<Checkout> {
    let (order, extra, payment) = db::transaction(async |_| {
        let mut extra = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no))
            .await?
            .ok_or_else(|| laravel::abort_with(404, "سفارش یافت نشد."))?;
        let order = Order::find_or_fail(extra.order_id).await?;
        if order.user_id != user_id {
            return Err(laravel::abort_with(404, "سفارش یافت نشد."));
        }
        if order.status != "pending" {
            return Err(laravel::abort_with(422, "سفارش وجود ندارد یا پرداخت شده است."));
        }
        if order.amount <= 0 {
            return Ok((order, extra, None));
        }
        let payment = match method {
            Some(id) => {
                Payment::query()
                    .filter(Payment::id.eq(id) & Payment::enable.eq(true))
                    .first()
                    .await?
            }
            None => {
                Payment::query()
                    .filter(Payment::enable.eq(true))
                    .order_by(Payment::sort.asc())
                    .first()
                    .await?
            }
        }
        .ok_or_else(|| laravel::abort_with(422, "روش پرداخت در دسترس نیست."))?;
        let source = match source {
            Some(source @ ("app" | "telegram")) => source.to_owned(),
            _ => extra.source.clone(),
        };
        update!(extra {
            handling_amount: handling_fee(&payment, order.amount),
            payment_id: Some(payment.id as i64),
            source,
        })
        .await?;
        Ok((order, extra, Some(payment)))
    })
    .await?;

    let Some(payment) = payment else {
        commerce::open_order(order.id, Some(&extra.trade_no), false).await?;
        return Ok(Checkout::Opened);
    };
    if is_card(&payment) {
        return Ok(Checkout::Card(cards::begin(&order, &extra, &payment).await?));
    }
    if is_zibal(&payment) {
        let url = zibal::request(&order, &extra, &payment).await?;
        return Ok(Checkout::Redirect(through_transit(&url).await?));
    }
    Err(laravel::abort_with(422, "روش پرداخت در دسترس نیست."))
}

/// The link a customer opens to reach the bank: the gateway's own, or wrapped in the transit page,
/// which the gateway then sees as the referring site.
pub async fn through_transit(gateway_url: &str) -> laravel::Result<String> {
    if !settings::get_bool("payment_transit_enable", false).await? {
        return Ok(gateway_url.to_owned());
    }
    let transit = settings::get_or("payment_transit_url", "").await?;
    let transit = transit.trim();
    let lower = transit.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Ok(gateway_url.to_owned());
    }
    // Base64 can hold "+", which a query string turns into a space. A transit address that already
    // has a query gets "&", not a second "?".
    let encoded = BASE64_STANDARD.encode(gateway_url);
    let encoded = utf8_percent_encode(&encoded, UNRESERVED);
    Ok(if transit.contains('?') {
        format!("{transit}&url={encoded}")
    } else {
        format!("{}?url={encoded}", transit.trim_end_matches('/'))
    })
}

/// Settle a payment of this order while nobody else does: the bank's return can be submitted twice,
/// and [`recovery`] may be asking about the same order. `None` when somebody else is still at it
/// after ten seconds.
pub(crate) async fn exclusively<T, Fut>(trade_no: &str, settle: impl FnOnce() -> Fut) -> laravel::Result<Option<T>>
where
    Fut: Future<Output = laravel::Result<T>>,
{
    let lock = laravel::cache::lock(&format!("payment_lock_{trade_no}"), 30.seconds())?;
    match lock.block(10.seconds()).get(|| Box::pin(settle())).await {
        Ok(settled) => Ok(Some(settled)),
        Err(error) if error.is::<LockTimeout>() => Ok(None),
        Err(error) => Err(error),
    }
}

/// What became of a payment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paid {
    /// The order is open.
    Opened,
    /// The order had been cancelled and what it had reserved given back, so the money went to the
    /// customer's wallet.
    Credited,
    /// The order had been settled before; nothing changed.
    Already,
}

/// Record a payment for an order that is still waiting for it, or was cancelled first.
///
/// Cancelling gives back what the order had taken: its wallet part, the value of the plan it would
/// have replaced, its points, and its coupon. Opening such an order after all would hand it over
/// for only part of its price, so the payment goes to the wallet instead, where it buys the plan
/// again at its full price. A cancelled order that had taken nothing is opened.
pub async fn record_payment(order_id: u64, callback_no: &str) -> laravel::Result<Paid> {
    Box::pin(db::transaction(async |_| {
        let mut order = Order::find_or_fail(order_id).await?;
        match order.status.as_str() {
            "pending" => {
                commerce::open_order(order.id, Some(callback_no), false).await?;
                return Ok(Paid::Opened);
            }
            "cancelled" => {}
            _ => return Ok(Paid::Already),
        }
        let Some(mut extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? else {
            return credit(&mut order, None, callback_no).await;
        };
        let mut returned = extra.balance_amount > 0 || extra.surplus_amount > 0 || extra.loyalty_points > 0;
        if !returned && let Some(coupon_id) = extra.coupon_id {
            let coupon = Coupon::find(coupon_id as u64).await?;
            match coupon {
                // Cancelling gave the code back to its owner; it is not spent twice.
                Some(coupon) if coupon.is_gift || coupon.owner_user_id.is_some() => returned = true,
                Some(coupon) => {
                    if commerce::coupon_uses_left(&coupon, order.user_id).await? {
                        create!(CouponUsage {
                            coupon_id: coupon.id,
                            user_id: order.user_id,
                            order_id: Some(order.id as i64),
                        })
                        .await?;
                    } else {
                        // Another order took the customer's use of it meanwhile.
                        update!(extra { coupon_id: None::<i64> }).await?;
                        returned = true;
                    }
                }
                None => {}
            }
        }
        if returned {
            return credit(&mut order, Some(extra), callback_no).await;
        }
        // Not "pending" again: the customer may have another order that waits for its payment.
        update!(order { status: "processing" }).await?;
        commerce::open_order(order.id, Some(callback_no), false).await?;
        Ok(Paid::Opened)
    }))
    .await
}

async fn credit(order: &mut Order, extra: Option<OrderExtra>, callback_no: &str) -> laravel::Result<Paid> {
    if order.amount > 0 {
        create!(Posting {
            user_id: order.user_id,
            amount: order.amount,
            reference: &format!("late_payment:{}", order.id),
        })
        .await?;
    }
    update!(order { status: "refunded" }).await?;
    if let Some(mut extra) = extra {
        update!(extra {
            paid_at: Some(laravel::now().timestamp().as_second()),
            callback_no: Some(callback_no.to_owned()),
        })
        .await?;
    }
    Ok(Paid::Credited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_the_way_admins_type_them() {
        let config = json!({ "a": "۵۰٬۰۰۰", "b": "1,200", "c": 30, "d": " ", "e": "abc", "f": null });
        assert_eq!(number(&config, "a"), Some(50_000));
        assert_eq!(number(&config, "b"), Some(1_200));
        assert_eq!(number(&config, "c"), Some(30));
        for key in ["d", "e", "f", "missing"] {
            assert_eq!(number(&config, key), None, "{key}");
        }
    }

    #[test]
    fn only_what_was_written_for_people_is_shown_to_them() {
        assert_eq!(why(&laravel::abort_with(422, "نشد")), "نشد");
        assert_eq!(why(&laravel::abort_with(500, "درگاه پاسخ نداد")), "درگاه پاسخ نداد");
        for error in [
            laravel::Error::msg("no such column: x"),
            laravel::Error::from(std::io::Error::other("disk full")),
        ] {
            assert!(why(&error).contains("کمی بعد"), "{error}");
        }
    }

    #[test]
    fn money_has_thousands_separators() {
        for (amount, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (1_234_567, "1,234,567"),
            (-50_000, "-50,000"),
        ] {
            assert_eq!(money(amount), text);
        }
    }
}
