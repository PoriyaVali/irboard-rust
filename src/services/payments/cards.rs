//! Paying by a transfer from card to card. The customer is shown the admin's card ([`begin`]) and
//! reports the transfer with its tracking number, a picture of the receipt, or both ([`claim`]);
//! an admin then says what arrived: the whole amount ([`verify_full`]), another one
//! ([`verify_amount`]), or nothing ([`reject`]).
//!
//! From the claim to that decision the money may be on its way, so neither the customer nor a timer
//! can cancel the order. A transfer nobody reported in time expires together with its order
//! ([`expire_overdue`]); an admin can still decide it, for a customer who was late.

use super::{
    Paid, latin_digits, money, notices, number,
    receipts::{self, Receipt},
    text,
};
use crate::models::{CardPayment, Order, OrderExtra, Payment, Posting, User};
use crate::services::{access, commerce};
use laravel::{
    db,
    model::{create, update},
};
use serde_json::{Value, json};

/// What a method allows whose admin left these empty, in toman and minutes.
const MIN_AMOUNT: i64 = 50_000;
const MAX_AMOUNT: i64 = 50_000_000;
const MINUTES: i64 = 30;
/// Two claims of one amount within this many seconds may be one transfer shown twice.
const SIMILAR_WITHIN: i64 = 600;

const VERIFIED: [&str; 3] = ["verified_full", "verified_partial", "verified_excess"];

/// What an admin's decision on a transfer led to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The order is open.
    Opened,
    /// The order is open and what was over is in the wallet.
    Excess,
    /// Too little arrived: the order is cancelled and the money is in the wallet.
    Partial,
    /// The order had been cancelled before; the money is in the wallet.
    Late,
    /// The order had been paid another way before; the money is in the wallet.
    PaidBefore,
    Rejected,
}

pub fn label(status: &str) -> &'static str {
    match status {
        "pending" => "در انتظار واریز",
        "claimed" => "در انتظار تأیید",
        "verified_full" => "تأیید شده",
        "verified_partial" => "واریز ناقص",
        "verified_excess" => "تأیید شده (مبلغ اضافی)",
        "rejected" => "رد شده",
        "expired" => "منقضی شده",
        "cancelled" => "لغو شده",
        _ => "نامشخص",
    }
}

/// `6037991122334455` as `6037-9911-2233-4455`.
fn grouped(card_number: &str) -> String {
    let digits: Vec<char> = latin_digits(card_number).chars().filter(char::is_ascii_digit).collect();
    digits
        .chunks(4)
        .map(|four| four.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

async fn of_customer(user_id: u64, trade_no: &str) -> laravel::Result<CardPayment> {
    CardPayment::query()
        .filter(CardPayment::trade_no.eq(trade_no) & CardPayment::user_id.eq(user_id))
        .first()
        .await?
        .ok_or_else(|| laravel::abort_with(404, "پرداخت یافت نشد"))
}

fn refuse(why: &'static str) -> laravel::Error {
    laravel::abort_with(400, why)
}

/// Show the customer the card to transfer to. An attempt that was not reported is replaced, so the
/// wait starts over with the amount and the card as they are now.
pub async fn begin(order: &Order, extra: &OrderExtra, payment: &Payment) -> laravel::Result<Value> {
    let config = super::config(payment);
    let (Some(card_number), Some(card_holder)) = (text(&config, "card_number"), text(&config, "card_holder")) else {
        tracing::error!(target: "irboard::payment", payment_id = payment.id, "the card method has no card number or holder");
        return Err(laravel::abort_with(500, "تنظیمات کارت به کارت ناقص است"));
    };
    let amount = super::payable(order, extra);
    if amount < number(&config, "min_amount").unwrap_or(MIN_AMOUNT) {
        return Err(refuse("مبلغ سفارش کمتر از حداقل مجاز برای کارت به کارت است"));
    }
    if amount > number(&config, "max_amount").unwrap_or(MAX_AMOUNT) {
        return Err(refuse("مبلغ سفارش بیشتر از حداکثر مجاز برای کارت به کارت است"));
    }
    let minutes = number(&config, "expire_minutes")
        .filter(|minutes| *minutes > 0)
        .unwrap_or(MINUTES);
    let expires_at = laravel::now().timestamp().as_second() + minutes * 60;

    let (card, old_receipt) = db::transaction(async |_| {
        let mut old_receipt = None;
        if let Some(old) = CardPayment::first_where(CardPayment::order_id.eq(order.id as i64)).await? {
            match old.status.as_str() {
                "pending" | "expired" => {
                    CardPayment::query().filter(CardPayment::id.eq(old.id)).delete().await?;
                    old_receipt = old.receipt_path;
                }
                "claimed" => return Err(refuse("واریز این سفارش ثبت شده و در انتظار تأیید ادمین است")),
                _ => {
                    return Err(refuse(
                        "برای این سفارش قبلاً پرداخت کارت به کارت ثبت شده است؛ یک سفارش تازه ثبت کنید",
                    ));
                }
            }
        }
        let card = create!(CardPayment {
            order_id: order.id as i64,
            user_id: order.user_id,
            trade_no: &extra.trade_no,
            expected_amount: amount,
            card_number: &card_number,
            card_holder: &card_holder,
            status: "pending",
            duplicate_warning: false,
            expires_at,
        })
        .await?;
        Ok((card, old_receipt))
    })
    .await?;
    receipts::delete(old_receipt.as_deref()).await;
    tracing::info!(target: "irboard::payment", card_payment_id = card.id, trade_no = extra.trade_no, amount, "card payment begun");

    Ok(json!({
        "payment_id": card.id,
        "card_number": grouped(&card_number),
        "card_holder": card_holder,
        "bank_name": text(&config, "bank_name").unwrap_or_default(),
        "amount": amount,
        "amount_toman": amount,
        "expires_at": expires_at,
        "remaining_seconds": minutes * 60,
        "trade_no": extra.trade_no,
    }))
}

/// A card payment as its customer sees it.
pub async fn info(user_id: u64, trade_no: &str) -> laravel::Result<Value> {
    let card = of_customer(user_id, trade_no).await?;
    let left = card.expires_at - laravel::now().timestamp().as_second();
    let waiting = card.status == "pending" && left >= 0;
    // The minute's sweep writes it down; until then it is only shown.
    let status = if card.status == "pending" && !waiting {
        "expired"
    } else {
        card.status.as_str()
    };
    Ok(json!({
        "id": card.id,
        "trade_no": card.trade_no,
        "card_number": grouped(&card.card_number),
        "card_holder": card.card_holder,
        "amount": card.expected_amount,
        "amount_toman": card.expected_amount,
        "status": status,
        "status_label": label(status),
        "expires_at": card.expires_at,
        "remaining_seconds": if waiting { left } else { 0 },
        "claimed_at": card.claimed_at,
        "tracking_number": card.tracking_number,
        "reject_reason": card.reject_reason,
        "can_claim": waiting,
        "has_receipt": receipts::attached(&card),
    }))
}

/// How a customer reports a transfer: with its tracking number, a picture, or both.
#[derive(Default)]
pub struct Claim<'a> {
    pub tracking_number: Option<&'a str>,
    pub receipt: Option<Receipt>,
    /// The picture's id at Telegram, for one sent to the bot.
    pub telegram_file: Option<&'a str>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

/// A tracking number as a customer typed it, in Latin digits.
pub(super) fn tracking_number(typed: &str) -> laravel::Result<String> {
    let number = latin_digits(typed.trim());
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse("شماره پیگیری باید فقط شامل اعداد باشد"));
    }
    if !(4..=30).contains(&number.len()) {
        return Err(refuse("شماره پیگیری نامعتبر است"));
    }
    Ok(number)
}

/// Whether a transfer can still be reported, or why not.
async fn claimable(card: &CardPayment, now: i64) -> laravel::Result<()> {
    match card.status.as_str() {
        "pending" if card.expires_at >= now => {}
        "pending" | "expired" => return Err(refuse("مهلت پرداخت به پایان رسیده است")),
        _ => return Err(refuse("این پرداخت قابل ثبت نیست")),
    }
    // A card payment can outlive its order; claimed then, it would pay for one whose wallet part
    // went back already.
    let waits = Order::find(card.order_id as u64)
        .await?
        .is_some_and(|order| order.status == "pending");
    if !waits {
        return Err(refuse("سفارش این پرداخت دیگر در انتظار پرداخت نیست"));
    }
    Ok(())
}

/// The same for a customer who has not sent anything yet.
pub(super) async fn awaited(user_id: u64, trade_no: &str) -> laravel::Result<()> {
    let card = of_customer(user_id, trade_no).await?;
    claimable(&card, laravel::now().timestamp().as_second()).await
}

/// The customer says the money was sent. The admins are told, and decide.
pub async fn claim(user_id: u64, trade_no: &str, claim: Claim<'_>) -> laravel::Result<CardPayment> {
    // Many bank apps show the tracking number on the picture only, and the admin reads it there.
    let tracking = match claim.tracking_number.map(str::trim).filter(|typed| !typed.is_empty()) {
        Some(typed) => Some(tracking_number(typed)?),
        None if claim.receipt.is_none() && claim.telegram_file.is_none() => {
            return Err(refuse("شماره پیگیری یا تصویر رسید را وارد کنید"));
        }
        None => None,
    };
    let now = laravel::now().timestamp().as_second();
    let card = of_customer(user_id, trade_no).await?;
    claimable(&card, now).await?;
    // The picture first, so that the claim can name it.
    let stored = match claim.receipt {
        Some(receipt) => Some(receipts::save(card.id, receipt).await?),
        None => None,
    };

    let claimed = db::transaction(async |_| {
        let mut card = CardPayment::find(card.id)
            .await?
            .ok_or_else(|| refuse("این پرداخت قابل ثبت نیست"))?;
        claimable(&card, now).await?;
        let fingerprint = tracking.as_deref().map(access::hash);
        if fingerprint.is_some() {
            let used = CardPayment::query()
                .filter(CardPayment::tracking_fingerprint.eq(fingerprint.clone()) & CardPayment::id.ne(card.id))
                .get()
                .await?
                .iter()
                .any(|other| other.status == "claimed" || VERIFIED.contains(&other.status.as_str()));
            if used {
                tracing::warn!(target: "irboard::payment", card_payment_id = card.id, user_id, "a tracking number was used again");
                return Err(refuse("این شماره پیگیری قبلاً استفاده شده است"));
            }
        }
        let duplicate_warning = CardPayment::query()
            .filter(
                CardPayment::expected_amount.eq(card.expected_amount)
                    & CardPayment::claimed_at.ge(Some(now - SIMILAR_WITHIN))
                    & CardPayment::id.ne(card.id),
            )
            .get()
            .await?
            .iter()
            .any(|other| matches!(other.status.as_str(), "claimed" | "verified_full"));
        let replaced = card.receipt_path.clone().filter(|_| stored.is_some());
        let receipt_path = stored.clone().or_else(|| card.receipt_path.clone());
        let receipt_file_id = claim
            .telegram_file
            .map(ToOwned::to_owned)
            .or_else(|| card.receipt_file_id.clone());
        update!(card {
            status: "claimed",
            tracking_number: tracking.clone(),
            tracking_fingerprint: fingerprint,
            receipt_path,
            receipt_file_id,
            duplicate_warning,
            claimed_at: Some(now),
            claim_ip: claim.ip.clone(),
            claim_user_agent: claim.user_agent.clone(),
        })
        .await?;
        Ok((card, replaced))
    })
    .await;
    let (card, replaced) = match claimed {
        Ok(claimed) => claimed,
        Err(error) => {
            receipts::delete(stored.as_deref()).await;
            return Err(error);
        }
    };
    receipts::delete(replaced.as_deref()).await;
    tracing::info!(target: "irboard::payment", card_payment_id = card.id, trade_no, user_id,
        duplicate_warning = card.duplicate_warning, "card payment claimed");
    notices::card_claimed(&card).await;
    Ok(card)
}

fn takes_receipt(card: &CardPayment, now: i64) -> laravel::Result<()> {
    if card.status == "claimed" || (card.status == "pending" && card.expires_at >= now) {
        return Ok(());
    }
    Err(refuse("برای این پرداخت دیگر نمی‌توان رسید فرستاد"))
}

/// Keep a picture of the receipt for a payment that is not decided: before the claim, which then
/// takes it along, or after it, when the admins get it as well. A new one replaces the earlier.
pub async fn attach_receipt(user_id: u64, trade_no: &str, receipt: Receipt) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let card = of_customer(user_id, trade_no).await?;
    takes_receipt(&card, now)?;
    let path = receipts::save(card.id, receipt).await?;
    let attached = db::transaction(async |_| {
        let mut card = CardPayment::find(card.id)
            .await?
            .ok_or_else(|| refuse("برای این پرداخت دیگر نمی‌توان رسید فرستاد"))?;
        takes_receipt(&card, now)?;
        let replaced = card.receipt_path.clone();
        update!(card {
            receipt_path: Some(path.clone())
        })
        .await?;
        Ok((card, replaced))
    })
    .await;
    match attached {
        Ok((card, replaced)) => {
            receipts::delete(replaced.as_deref()).await;
            if card.status == "claimed" {
                notices::receipt_attached(&card).await;
            }
            Ok(())
        }
        Err(error) => {
            receipts::delete(Some(&path)).await;
            Err(error)
        }
    }
}

/// The customer gives up a transfer they did not report, and with it the order.
pub async fn cancel(user_id: u64, trade_no: &str) -> laravel::Result<()> {
    let receipt = Box::pin(db::transaction(async |_| {
        let mut card = of_customer(user_id, trade_no).await?;
        if card.status != "pending" {
            return Err(refuse("این پرداخت قابل لغو نیست"));
        }
        let receipt = card.receipt_path.clone();
        update!(card {
            status: "cancelled",
            receipt_path: None::<String>,
        })
        .await?;
        cancel_order(card.order_id as u64).await?;
        Ok(receipt)
    }))
    .await?;
    receipts::delete(receipt.as_deref()).await;
    tracing::info!(target: "irboard::payment", trade_no, user_id, "card payment cancelled by its customer");
    Ok(())
}

/// Cancel the order of a card payment that was just closed, if it still waits for its money.
async fn cancel_order(order_id: u64) -> laravel::Result<()> {
    match Order::find(order_id).await? {
        Some(order) if order.status == "pending" => commerce::cancel_order_by_id(order.user_id, order.id, true).await,
        _ => Ok(()),
    }
}

/// A transfer an admin can still decide. Deciding reads it inside its own transaction: two admins, or
/// one double tap, must not both decide it.
pub(super) async fn undecided(id: u64) -> laravel::Result<CardPayment> {
    let card = CardPayment::find(id)
        .await?
        .ok_or_else(|| laravel::abort_with(404, "پرداخت یافت نشد"))?;
    match card.status.as_str() {
        "claimed" | "expired" => Ok(card),
        "pending" => Err(laravel::abort_with(
            422,
            "کاربر هنوز واریز این پرداخت را اعلام نکرده است",
        )),
        _ => Err(laravel::abort_with(422, "این پرداخت قبلاً پردازش شده است")),
    }
}

/// The whole amount arrived.
pub async fn verify_full(admin_id: u64, id: u64) -> laravel::Result<String> {
    verify(admin_id, id, None).await
}

/// `arrived` toman arrived. Less than the order's amount cancels it and goes to the wallet; more
/// opens it, and the rest goes to the wallet.
pub async fn verify_amount(admin_id: u64, id: u64, arrived: i64) -> laravel::Result<String> {
    if arrived <= 0 {
        return Err(refuse("مبلغ نامعتبر است"));
    }
    verify(admin_id, id, Some(arrived)).await
}

async fn verify(admin_id: u64, id: u64, arrived: Option<i64>) -> laravel::Result<String> {
    let (card, decision) = Box::pin(db::transaction(async |_| {
        let mut card = undecided(id).await?;
        if User::find(card.user_id).await?.is_none() {
            return Err(laravel::abort_with(
                404,
                "حساب این کاربر حذف شده است؛ پرداخت را فقط می‌توان رد کرد.",
            ));
        }
        let order_id = card.order_id as u64;
        let arrived = arrived.unwrap_or(card.expected_amount);
        let over = arrived - card.expected_amount;
        let (decision, wallet) = if over < 0 {
            // Closed first: a claimed transfer keeps its order from being cancelled.
            update!(card {
                status: "verified_partial"
            })
            .await?;
            cancel_order(order_id).await?;
            (Decision::Partial, arrived)
        } else {
            match super::record_payment(order_id, &format!("card:{}", card.id)).await? {
                Paid::Opened if over > 0 => (Decision::Excess, over),
                Paid::Opened => (Decision::Opened, 0),
                Paid::Credited => (Decision::Late, over),
                Paid::Already if paid_another_way(order_id).await? => (Decision::PaidBefore, arrived),
                // An admin who opens an order by hand does so for the transfer they saw.
                Paid::Already if over > 0 => (Decision::Excess, over),
                Paid::Already => (Decision::Opened, 0),
            }
        };
        if wallet > 0 {
            create!(Posting {
                user_id: card.user_id,
                amount: wallet,
                reference: &format!("card_payment:{}", card.id),
            })
            .await?;
        }
        update!(card {
            status: if over < 0 {
                "verified_partial"
            } else if over > 0 {
                "verified_excess"
            } else {
                "verified_full"
            },
            paid_amount: Some(arrived),
            wallet_amount: Some(wallet),
            verified_at: Some(laravel::now().timestamp().as_second()),
            verified_by: Some(admin_id as i64),
        })
        .await?;
        Ok((card, decision))
    }))
    .await?;
    tracing::info!(target: "irboard::payment", card_payment_id = card.id, trade_no = card.trade_no, admin_id,
        expected = card.expected_amount, arrived = card.paid_amount, ?decision, "card payment verified");
    notices::card_decided(&card, decision).await;

    let wallet = money(card.wallet_amount.unwrap_or(0));
    Ok(match decision {
        Decision::Partial => format!("مبلغ {wallet} تومان به کیف پول اضافه شد. سفارش لغو شد."),
        Decision::Excess => format!("سفارش فعال شد. مبلغ اضافی {wallet} تومان به کیف پول اضافه شد."),
        Decision::Late => "پرداخت تأیید شد. سفارش پیش از آن لغو شده بود؛ مبلغ به کیف پول کاربر اضافه شد.".into(),
        Decision::PaidBefore => {
            "پرداخت تأیید شد. سفارش پیش از آن از راه دیگری پرداخت شده بود؛ مبلغ به کیف پول کاربر اضافه شد.".into()
        }
        _ => "پرداخت تأیید شد".into(),
    })
}

/// Whether an order that is settled was paid for with other money than a card transfer.
async fn paid_another_way(order_id: u64) -> laravel::Result<bool> {
    let extra = OrderExtra::first_where(OrderExtra::order_id.eq(order_id)).await?;
    Ok(extra
        .and_then(|extra| extra.callback_no)
        .is_some_and(|callback| !callback.starts_with("admin_")))
}

/// Nothing arrived. The order is cancelled and gives back what it had taken from the wallet.
pub async fn reject(admin_id: u64, id: u64, reason: &str) -> laravel::Result<String> {
    let reason = Some(reason.trim())
        .filter(|reason| !reason.is_empty())
        .unwrap_or("واریز تأیید نشد");
    let card = Box::pin(db::transaction(async |_| {
        let mut card = undecided(id).await?;
        update!(card {
            status: "rejected",
            reject_reason: Some(reason.to_owned()),
            verified_at: Some(laravel::now().timestamp().as_second()),
            verified_by: Some(admin_id as i64),
        })
        .await?;
        cancel_order(card.order_id as u64).await?;
        Ok(card)
    }))
    .await?;
    tracing::info!(target: "irboard::payment", card_payment_id = card.id, trade_no = card.trade_no, admin_id, reason, "card payment rejected");
    notices::card_decided(&card, Decision::Rejected).await;
    Ok("پرداخت رد شد".into())
}

/// Close the transfers nobody reported in time, and cancel the orders that waited for them.
pub async fn expire_overdue() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let overdue = CardPayment::query()
        .filter(CardPayment::status.eq("pending") & CardPayment::expires_at.lt(now))
        .get()
        .await?;
    let mut expired = 0;
    for card in overdue {
        let closed = db::transaction(async |_| {
            let Some(mut card) = CardPayment::find(card.id)
                .await?
                .filter(|card| card.status == "pending")
            else {
                return Ok(false);
            };
            let paid = Order::find(card.order_id as u64)
                .await?
                .is_some_and(|order| matches!(order.status.as_str(), "paid" | "refunded"));
            // Paid another way: there is no transfer an admin should still look for.
            update!(card {
                status: if paid { "cancelled" } else { "expired" }
            })
            .await?;
            cancel_order(card.order_id as u64).await?;
            Ok(!paid)
        })
        .await;
        match closed {
            Ok(true) => expired += 1,
            Ok(false) => {}
            Err(error) => {
                tracing::error!(target: "irboard::payment", card_payment_id = card.id, error = %error, "card payment could not expire");
            }
        }
    }
    Ok(expired)
}

/// A card payment as the admin pages read it, under the names PHP Irboard gave its columns; those
/// this panel's own pages use besides them are kept.
pub fn admin_json(card: &CardPayment) -> Value {
    // The page shows its button when this is set, and asks for the picture by the payment's id.
    let receipt = [&card.receipt_file_id, &card.receipt_path]
        .into_iter()
        .find_map(|receipt| receipt.as_deref().filter(|receipt| !receipt.is_empty()));
    json!({
        "id": card.id,
        "order_id": card.order_id,
        "user_id": card.user_id,
        "trade_no": card.trade_no,
        "expected_amount": card.expected_amount,
        "amount_toman": card.expected_amount,
        "actual_amount": card.paid_amount,
        "actual_amount_toman": card.paid_amount,
        "paid_amount": card.paid_amount,
        "wallet_amount": card.wallet_amount,
        "card_number": card.card_number,
        "card_holder": card.card_holder,
        "tracking_number": card.tracking_number,
        "status": card.status,
        "status_label": label(&card.status),
        "duplicate_warning": card.duplicate_warning,
        "reject_reason": card.reject_reason,
        "receipt_file_id": receipt,
        "receipt_path": card.receipt_path,
        "has_receipt": receipt.is_some(),
        "claimed_at": card.claimed_at,
        "claim_ip": card.claim_ip,
        "claim_user_agent": card.claim_user_agent,
        "verified_at": card.verified_at,
        "verified_by": card.verified_by,
        "expires_at": card.expires_at,
        "created_at": card.created_at.as_second(),
        "updated_at": card.updated_at.as_second(),
    })
}

/// How many transfers are in each state, and what the verified ones brought in.
pub async fn stats() -> laravel::Result<Value> {
    let cards = CardPayment::query().get().await?;
    let count = |statuses: &[&str]| {
        cards
            .iter()
            .filter(|card| statuses.contains(&card.status.as_str()))
            .count()
    };
    let total: i64 = cards
        .iter()
        .filter(|card| VERIFIED.contains(&card.status.as_str()))
        .map(|card| card.paid_amount.unwrap_or(card.expected_amount))
        .sum();
    Ok(json!({
        "pending": count(&["pending"]),
        "claimed": count(&["claimed"]),
        "verified": count(&VERIFIED),
        "rejected": count(&["rejected"]),
        "expired": count(&["expired"]),
        "total_verified_amount": total,
        "total_verified_amount_toman": total,
    }))
}

#[cfg(test)]
mod tests {
    use super::grouped;

    #[test]
    fn a_card_number_is_shown_in_fours() {
        for typed in ["6037991122334455", "6037-9911-2233-4455", "۶۰۳۷ ۹۹۱۱ ۲۲۳۳ ۴۴۵۵"] {
            assert_eq!(grouped(typed), "6037-9911-2233-4455");
        }
        assert_eq!(grouped(""), "");
    }
}
