//! What Telegram tells the admins and the customer about a payment.
//!
//! Every text is sent as it is, without a parse mode: an e-mail address or a reason an admin typed
//! may hold characters Telegram would refuse the whole message for. A notice that cannot be sent
//! is logged; it never undoes or refuses the payment it is about.

use super::{cards::Decision, money, receipts};
use crate::models::{CardPayment, Order, OrderExtra, User, UserProfile};
use crate::services::{auth_api, platform, subscription_links};
use laravel::{model::update, time::Timestamp};
use serde_json::{Value, json};

const RULE: &str = "━━━━━━━━━━━━━━━━━━━━━";

fn time(seconds: i64) -> String {
    Timestamp::from_second(seconds)
        .and_then(|at| at.in_tz("Asia/Tehran"))
        .map(|at| at.strftime("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn failed(what: &'static str, card: &CardPayment, error: &laravel::Error) {
    tracing::warn!(target: "irboard::payment", card_payment_id = card.id, error = %error, what, "Telegram notice not sent");
}

pub(crate) fn decision_buttons(card_payment_id: u64) -> Value {
    json!({
        "inline_keyboard": [
            [{ "text": "✅ تأیید کامل", "callback_data": format!("card_verify_full_{card_payment_id}") }],
            [{ "text": "💰 تأیید با مبلغ متفاوت", "callback_data": format!("card_verify_diff_{card_payment_id}") }],
            [{ "text": "❌ رد کردن", "callback_data": format!("card_reject_{card_payment_id}") }],
        ]
    })
}

/// Ask the admins to decide a transfer that was just claimed.
pub(super) async fn card_claimed(card: &CardPayment) {
    if let Err(error) = ask_admins(card).await {
        failed("claim", card, &error);
    }
}

async fn ask_admins(card: &CardPayment) -> laravel::Result<()> {
    let targets = platform::admin_telegram_targets(true, true).await?;
    if targets.is_empty() {
        tracing::warn!(target: "irboard::payment", card_payment_id = card.id, "no admin to tell about a card payment");
        return Ok(());
    }
    let email = User::find(card.user_id)
        .await?
        .map_or_else(|| "نامشخص".to_owned(), |user| user.email);
    let created = card.created_at.as_second();
    let claimed = card.claimed_at.unwrap_or(created);
    let waited = (claimed - created).max(0);
    let mut text = format!(
        "💳 درخواست تأیید پرداخت کارت به کارت\n{RULE}\n\n🔢 شماره سفارش: {}\n👤 کاربر: {email}\n📱 شناسه کاربر: {}\n\n💰 مبلغ سفارش: {} تومان\n🏦 شماره پیگیری: {}\n",
        card.trade_no,
        card.user_id,
        money(card.expected_amount),
        card.tracking_number.as_deref().unwrap_or("— (در تصویر رسید)"),
    );
    if receipts::attached(card) {
        text.push_str("🧾 تصویر رسید: پیوست شد\n");
    }
    text.push_str(&format!(
        "\n⏰ زمان سفارش: {}\n⏰ زمان ادعا: {}\n⏳ فاصله: {} دقیقه و {} ثانیه\n\n📋 وضعیت:\n{}\n{RULE}",
        time(created),
        time(claimed),
        waited / 60,
        waited % 60,
        if card.duplicate_warning {
            "⚠️ واریز مشابه در 10 دقیقه اخیر وجود دارد!"
        } else {
            "✅ بدون هشدار"
        },
    ));
    let buttons = decision_buttons(card.id);
    let picture = if card.receipt_path.is_some() {
        receipts::read(card).await?
    } else {
        None
    };

    let mut first = None;
    for chat in targets {
        // A picture sent to the bot is at Telegram already and can carry the request itself.
        let mut message = match card.receipt_file_id.as_deref() {
            Some(file) => platform::send_telegram_photo_by_id(chat, file, &text, Some(buttons.clone())).await?,
            None => None,
        };
        if message.is_none() {
            message = platform::send_telegram_message_ex(chat, &text, Some(buttons.clone())).await?;
            if let (Some(request), Some((bytes, mime))) = (message, &picture) {
                send_receipt(card, chat, bytes.clone(), mime, Some(request)).await?;
            }
        }
        match message {
            Some(message) if first.is_none() => first = Some((chat, message)),
            Some(_) => {}
            None => {
                tracing::error!(target: "irboard::payment", card_payment_id = card.id, chat, "an admin was not told about a card payment");
            }
        }
    }
    // Remembered to be marked as done after the decision, which may have been made by now.
    if let Some((chat, message)) = first {
        update!(CardPayment::query().filter(CardPayment::id.eq(card.id)) {
            telegram_message_id: Some(message),
            telegram_chat_id: Some(chat.to_string()),
        })
        .await?;
    }
    Ok(())
}

async fn send_receipt(
    card: &CardPayment,
    chat: i64,
    bytes: Vec<u8>,
    mime: &str,
    reply_to: Option<i64>,
) -> laravel::Result<()> {
    let name = match mime {
        "image/png" => "receipt.png",
        "image/webp" => "receipt.webp",
        _ => "receipt.jpg",
    };
    let caption = format!("🧾 رسید سفارش {}", card.trade_no);
    if platform::send_telegram_photo_bytes(chat, name, bytes, &caption, reply_to)
        .await?
        .is_none()
    {
        tracing::warn!(target: "irboard::payment", card_payment_id = card.id, chat, "receipt picture not sent");
    }
    Ok(())
}

/// A picture that came after the claim, to every admin; under the request where it was sent.
pub(super) async fn receipt_attached(card: &CardPayment) {
    let send = async || {
        let Some((bytes, mime)) = receipts::read(card).await? else {
            return Ok(());
        };
        for chat in platform::admin_telegram_targets(true, true).await? {
            let asked_here = card.telegram_chat_id.as_deref() == Some(chat.to_string().as_str());
            let reply_to = card.telegram_message_id.filter(|_| asked_here);
            send_receipt(card, chat, bytes.clone(), mime, reply_to).await?;
        }
        Ok(())
    };
    if let Err(error) = send().await {
        failed("receipt", card, &error);
    }
}

/// Tell the customer what was decided, and write it into the request the admins were sent.
pub(super) async fn card_decided(card: &CardPayment, decision: Decision) {
    if let Err(error) = close_request(card, decision).await {
        failed("decision, admins", card, &error);
    }
    if let Err(error) = tell_customer(card, decision).await {
        failed("decision, customer", card, &error);
    }
}

async fn close_request(card: &CardPayment, decision: Decision) -> laravel::Result<()> {
    // Read again: the request may have reached the admins after the caller read the card.
    let Some(card) = CardPayment::find(card.id).await? else {
        return Ok(());
    };
    let (Some(message), Some(chat)) = (
        card.telegram_message_id,
        card.telegram_chat_id.as_deref().and_then(|chat| chat.parse().ok()),
    ) else {
        return Ok(());
    };
    let outcome = match decision {
        Decision::Opened => "✅ تأیید شد".to_owned(),
        Decision::Excess => "✅ تأیید + مابقی به کیف پول".to_owned(),
        Decision::Partial => format!("💰 واریز ناقص ({} تومان)", money(card.paid_amount.unwrap_or(0))),
        Decision::Late => "✅ تأیید شد؛ سفارش لغو شده بود و مبلغ به کیف پول رفت".to_owned(),
        Decision::PaidBefore => "✅ تأیید شد؛ سفارش قبلاً پرداخت شده بود و مبلغ به کیف پول رفت".to_owned(),
        Decision::Rejected => format!("❌ رد شد: {}", card.reject_reason.as_deref().unwrap_or("بدون دلیل")),
    };
    let text = format!(
        "💳 پرداخت کارت به کارت\n{RULE}\n\n🔢 سفارش: {}\n💰 مبلغ: {} تومان\n🏦 پیگیری: {}\n\n📋 نتیجه: {outcome}\n👤 توسط: ادمین #{}\n⏰ زمان: {}",
        card.trade_no,
        money(card.expected_amount),
        card.tracking_number.as_deref().unwrap_or("—"),
        card.verified_by.unwrap_or(0),
        time(card.verified_at.unwrap_or(0)),
    );
    // A request that went out as a picture has a caption instead of a text.
    let edited =
        card.receipt_file_id.is_some() && platform::edit_telegram_message_caption(chat, message, &text).await?;
    if !edited {
        platform::edit_telegram_message_text(chat, message, &text, None).await?;
    }
    Ok(())
}

async fn tell_customer(card: &CardPayment, decision: Decision) -> laravel::Result<()> {
    let amount = money(card.expected_amount);
    let arrived = money(card.paid_amount.unwrap_or(card.expected_amount));
    let wallet = money(card.wallet_amount.unwrap_or(0));
    let trade_no = &card.trade_no;
    let text = match decision {
        Decision::Opened => {
            format!("✅ پرداخت شما تأیید شد!\n\n💰 مبلغ: {amount} تومان\n🔢 سفارش: {trade_no}\n\nسفارش شما فعال شد. 🎉")
        }
        Decision::Excess => format!(
            "✅ پرداخت شما تأیید شد!\n\nسفارش فعال شد.\nمبلغ اضافی ({wallet} تومان) به کیف پول شما اضافه شد. 🎉"
        ),
        Decision::Partial => format!(
            "💰 واریز شما ثبت شد\n\nمبلغ واریزی ({arrived} تومان) کمتر از مبلغ سفارش ({amount} تومان) بود.\nمبلغ واریزی به کیف پول شما اضافه شد.\nمی‌توانید سفارش جدید ثبت کنید."
        ),
        Decision::Late => format!(
            "✅ پرداخت شما تأیید شد\n\n💰 مبلغ: {arrived} تومان\n🔢 سفارش: {trade_no}\n\nاین سفارش پیش از تأیید لغو شده بود؛ مبلغ به کیف پول شما اضافه شد و می‌توانید سفارش جدید ثبت کنید."
        ),
        Decision::PaidBefore => format!(
            "✅ پرداخت شما تأیید شد\n\n💰 مبلغ: {arrived} تومان\n🔢 سفارش: {trade_no}\n\nاین سفارش پیش از تأیید از راه دیگری پرداخت شده بود؛ مبلغ به کیف پول شما اضافه شد."
        ),
        Decision::Rejected => format!(
            "❌ پرداخت تأیید نشد\n\n🔢 سفارش: {trade_no}\n📋 دلیل: {}\n\nدر صورت نیاز با پشتیبانی تماس بگیرید.",
            card.reject_reason.as_deref().unwrap_or_default(),
        ),
    };
    tell(card.user_id, &text).await
}

/// Send a text to a customer who has connected the bot.
async fn tell(user_id: u64, text: &str) -> laravel::Result<()> {
    if let Some(chat) = UserProfile::first_where(UserProfile::user_id.eq(user_id))
        .await?
        .and_then(|profile| profile.telegram_id)
    {
        platform::send_telegram_text(chat, text).await?;
    }
    Ok(())
}

/// Tell every admin about a payment through the gateway. `card` is the card it was paid from.
pub(super) async fn gateway_paid(order: &Order, extra: &OrderExtra, card: Option<&str>) -> laravel::Result<()> {
    let email = User::find(order.user_id)
        .await?
        .map(|user| user.email)
        .unwrap_or_default();
    // The last four digits first: the text runs from right to left, the number does not.
    let card = card.map_or_else(
        || "N/A".to_owned(),
        |card| format!("{}......{}", &card[card.len() - 4..], &card[..6]),
    );
    let link = subscription_links::url(&auth_api::ensure_access_key(order.user_id).await?).await?;
    platform::notify_admins_telegram(&format!(
        "💰 پرداخت موفق به مبلغ {} تومان\n———————————————\nشماره سفارش: {}\nایمیل کاربر: {email}\nشماره کارت: {card}\n———————————————\nلینک اشتراک: {link}",
        money(order.amount),
        extra.trade_no,
    ))
    .await?;
    Ok(())
}

/// Tell a customer who began paying in the bot how it ended; `Err` holds why it failed.
pub(super) async fn gateway_result(
    order: &Order,
    extra: &OrderExtra,
    amount: i64,
    outcome: Result<&str, &str>,
) -> laravel::Result<()> {
    let trade_no = &extra.trade_no;
    let text = match outcome {
        Ok(what) => format!(
            "✅ پرداخت موفق!\n\n💰 مبلغ: {} تومان\n🔢 شماره سفارش: {trade_no}\n\n{what}",
            money(amount)
        ),
        Err(why) => format!("❌ پرداخت ناموفق\n\n🔢 شماره سفارش: {trade_no}\n📝 علت: {why}"),
    };
    tell(order.user_id, &text).await
}
