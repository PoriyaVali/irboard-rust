//! The order and payment screens of the Telegram bot: a customer's orders ([`orders`], [`order`]),
//! the ways to pay one ([`checkout`], [`pay`]), its discount code ([`coupon`]) and the receipt of a
//! card transfer ([`receipt`]); and the buttons an admin decides such a transfer with ([`decide`],
//! [`arrived`]).

use super::{
    Checkout,
    cards::{self, Claim},
    is_card, is_zibal, money,
    notices::decision_buttons,
    receipts, why,
};
use crate::models::{Administrator, CardPayment, Order, OrderExtra, Payment, Ticket, TicketMessage, UserProfile};
use crate::services::{commerce, platform};
use laravel::model::{create, update};
use serde_json::{Value, json};

/// A message and its buttons.
pub(crate) type Screen = (String, Option<Value>);
/// The answer to a button: a message, its buttons, and the short text over the chat.
pub(crate) type Pressed = (Option<String>, Option<Value>, String);

const NOT_WAITING: &str = "سفارش یافت نشد یا دیگر در انتظار پرداخت نیست.";
const DENIED: &str = "❌ دسترسی ندارید.";

fn said(text: impl Into<String>, over_chat: &str) -> Pressed {
    (Some(text.into()), None, over_chat.to_owned())
}

fn over_chat(text: impl Into<String>) -> Pressed {
    (None, None, text.into())
}

async fn toman(amount: i64) -> String {
    platform::tg_money(amount).await
}

// ── Orders ─────────────────────────────────────────────────────────────────

/// What to answer a customer who wants to buy or pay while an admin still has a transfer of theirs
/// to look at. Until that is decided, only looking is possible.
pub(crate) async fn held_back(user_id: u64) -> laravel::Result<Option<Screen>> {
    let claimed = CardPayment::query()
        .filter(CardPayment::user_id.eq(user_id) & CardPayment::status.eq("claimed"))
        .first()
        .await?;
    Ok(claimed.map(|card| {
        (
            "⏳ رسید بانکی شما در حال بررسی است. تا اعلام نتیجه، خرید و شارژ جدید ممکن نیست.".to_owned(),
            Some(json!({ "inline_keyboard": [
                [{ "text": "🧾 پیگیری پرداخت", "callback_data": format!("tg_order_view_{}", card.trade_no) }],
                [{ "text": "📞 پشتیبانی", "callback_data": "tg_tickets" }],
            ] })),
        )
    }))
}

/// Cancel what a customer left unpaid before a new order; each gives back what it had taken.
pub(crate) async fn cancel_unpaid(user_id: u64) -> laravel::Result<()> {
    let unpaid = Order::query()
        .filter(Order::user_id.eq(user_id) & Order::status.eq("pending"))
        .get()
        .await?;
    for order in unpaid {
        commerce::cancel_order_by_id(user_id, order.id, false).await?;
    }
    Ok(())
}

fn status_of(order: &Order) -> &'static str {
    match commerce::order_status_code(&order.status) {
        0 => "🟡 در انتظار پرداخت",
        1 => "⏳ در حال پردازش",
        2 => "⚪ لغو شده",
        3 => "✅ تکمیل شده",
        _ => "↩️ مبلغ به کیف پول برگشت داده شد",
    }
}

async fn of_customer(user_id: u64, trade_no: &str) -> laravel::Result<Option<(Order, OrderExtra)>> {
    let Some(extra) = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no)).await? else {
        return Ok(None);
    };
    let order = Order::find(extra.order_id).await?;
    Ok(order
        .filter(|order| order.user_id == user_id)
        .map(|order| (order, extra)))
}

pub(crate) async fn orders(user_id: u64) -> laravel::Result<Screen> {
    let orders = Order::query()
        .filter(Order::user_id.eq(user_id))
        .order_by(Order::id.desc())
        .limit(10)
        .get()
        .await?;
    if orders.is_empty() {
        return Ok(("هنوز سفارشی ثبت نکرده‌اید.".into(), None));
    }
    let mut text =
        "🧾 آخرین سفارش‌های شما\n\nبرای جزئیات، ادامهٔ پرداخت یا پیگیری رسید، یک سفارش را انتخاب کنید.".to_owned();
    let mut buttons = Vec::new();
    for order in orders {
        let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? else {
            continue;
        };
        text.push_str(&format!(
            "\n\n• {}\n{} — {}\n{}",
            extra.trade_no,
            order.name,
            toman(order.amount).await,
            status_of(&order)
        ));
        buttons.push(json!([{
            "text": format!("{} · {}", order.name, extra.trade_no),
            "callback_data": format!("tg_order_view_{}", extra.trade_no),
        }]));
    }
    Ok((text, Some(json!({ "inline_keyboard": buttons }))))
}

pub(crate) async fn order(user_id: u64, trade_no: &str) -> laravel::Result<Screen> {
    let Some((order, extra)) = of_customer(user_id, trade_no).await? else {
        return Ok(("سفارش یافت نشد.".into(), None));
    };
    let mut text = format!(
        "🧾 سفارش {trade_no}\n\n{}\nعنوان: {}\nمبلغ سفارش پس از تخفیف و کیف پول: {}",
        status_of(&order),
        order.name,
        toman(order.amount).await
    );
    for (amount, what) in [
        (extra.balance_amount, "سهم کیف پول"),
        (extra.discount_amount, "تخفیف"),
        (extra.handling_amount.unwrap_or(0), "کارمزد درگاه"),
    ] {
        if amount > 0 {
            text.push_str(&format!("\n{what}: {}", toman(amount).await));
        }
    }
    if extra.loyalty_points > 0 {
        text.push_str(&format!("\nسهم امتیاز: {} امتیاز", money(extra.loyalty_points)));
    }
    let mut buttons = Vec::new();
    if order.status == "pending" {
        let claimed = CardPayment::query()
            .filter(CardPayment::order_id.eq(order.id as i64) & CardPayment::status.eq("claimed"))
            .first()
            .await?;
        if let Some(card) = claimed {
            text.push_str("\n\n⏳ رسید دریافت شده و در انتظار بررسی پشتیبانی است. نتیجه از طریق ربات اطلاع‌رسانی می‌شود.");
            buttons
                .push(json!([{ "text": "🔔 یادآوری بررسی رسید", "callback_data": format!("tg_remind_{}", card.id) }]));
        } else {
            buttons.push(json!([{ "text": "💳 ادامهٔ پرداخت", "callback_data": format!("tg_checkout_{trade_no}") }]));
            buttons.push(cancel_button(trade_no));
        }
    }
    buttons.push(json!([{ "text": "🔃 بررسی مجدد وضعیت", "callback_data": format!("tg_order_view_{trade_no}") }]));
    buttons.push(json!([
        { "text": "📞 پشتیبانی", "callback_data": "tg_tickets" },
        { "text": "🧾 همهٔ سفارش‌ها", "callback_data": "tg_orders" },
    ]));
    Ok((text, Some(json!({ "inline_keyboard": buttons }))))
}

/// Remind the admins, once, of a receipt they have not looked at.
pub(crate) async fn remind(user_id: u64, card_payment_id: u64) -> laravel::Result<Pressed> {
    let Some(card) = CardPayment::find(card_payment_id)
        .await?
        .filter(|card| card.user_id == user_id && card.status == "claimed")
    else {
        return Ok(over_chat("این سفارش دیگر در حال بررسی نیست."));
    };
    let reminded = TicketMessage::query()
        .filter(TicketMessage::user_id.eq(user_id) & TicketMessage::message.contains(&card.trade_no))
        .first()
        .await?
        .is_some();
    if reminded {
        return Ok(over_chat("برای این سفارش قبلاً یادآوری ثبت شده است."));
    }
    let ticket = create!(Ticket {
        user_id,
        subject: "یادآوری",
        level: 2_i32,
        closed: false,
    })
    .await?;
    let message = format!(
        "لطفاً وضعیت پرداخت کارت‌به‌کارت با شماره سفارش {} را بررسی کنید.",
        card.trade_no
    );
    create!(TicketMessage {
        ticket_id: ticket.id,
        user_id,
        message: &message,
    })
    .await?;
    let _ = platform::notify_admins_ticket(&ticket, user_id, &message, false).await;
    Ok(said(
        format!("✅ یادآوری در تیکت #{} ثبت شد.", ticket.id),
        "یادآوری برای ادمین ارسال شد.",
    ))
}

// ── Paying ─────────────────────────────────────────────────────────────────

fn cancel_button(trade_no: &str) -> Value {
    json!([{ "text": "❌ لغو سفارش", "callback_data": format!("tg_order_cancel_{trade_no}") }])
}

async fn enabled_methods() -> laravel::Result<Vec<Payment>> {
    let methods = Payment::query()
        .filter(Payment::enable.eq(true))
        .order_by(Payment::sort.asc())
        .get()
        .await?;
    Ok(methods
        .into_iter()
        .filter(|method| is_zibal(method) || is_card(method))
        .collect())
}

/// An unpaid order and the ways to pay it. `lead` says how the customer got here.
pub(crate) async fn checkout(user_id: u64, trade_no: &str, lead: &str) -> laravel::Result<Screen> {
    let Some((order, extra)) = of_customer(user_id, trade_no)
        .await?
        .filter(|(order, _)| order.status == "pending")
    else {
        return Ok((NOT_WAITING.into(), None));
    };
    let mut text = format!("{lead}\n\nشناسه: {trade_no}\nعنوان: {}\n", order.name);
    if extra.balance_amount > 0 {
        text.push_str(&format!("سهم کیف پول: {}\n", toman(extra.balance_amount).await));
    }
    text.push_str(&format!("مبلغ قابل پرداخت: {}\n\n", toman(order.amount).await));

    let methods = enabled_methods().await?;
    text.push_str(if methods.is_empty() {
        "در حال حاضر روش پرداخت فعالی وجود ندارد. سفارش شما ذخیره شده؛ بعداً از بخش سفارش‌ها ادامه دهید یا با پشتیبانی تماس بگیرید."
    } else {
        "روش پرداخت را انتخاب کنید. کارمزد احتمالی درگاه پیش از پرداخت نمایش داده می‌شود."
    });
    let mut buttons: Vec<Value> = methods
        .iter()
        .map(|method| {
            json!([{
                "text": format!("💳 {}", method.name),
                "callback_data": format!("tg_pay_{}_{trade_no}", method.id),
            }])
        })
        .collect();
    // A code changes the price, so it goes on before the points.
    if commerce::takes_coupon(&extra) {
        buttons.push(json!([{ "text": "🏷 کد تخفیف", "callback_data": format!("tg_coupon_{trade_no}") }]));
    }
    buttons.push(cancel_button(trade_no));
    Ok((text, Some(json!({ "inline_keyboard": buttons }))))
}

/// Pay an order with the method of the button: its id, or `zibal` and `card` in older messages.
pub(crate) async fn pay(telegram_id: i64, user_id: u64, trade_no: &str, method: &str) -> laravel::Result<Pressed> {
    let methods = enabled_methods().await?;
    let chosen = methods.iter().find(|candidate| match method {
        "zibal" => is_zibal(candidate),
        "card" => is_card(candidate),
        id => id.parse() == Ok(candidate.id),
    });
    let Some(chosen) = chosen else {
        let (text, buttons) = checkout(user_id, trade_no, "❌ این روش پرداخت در دسترس نیست.").await?;
        return Ok((Some(text), buttons, "روش پرداخت در دسترس نیست.".into()));
    };
    let started = match super::start(user_id, trade_no, Some(chosen.id), Some("telegram")).await {
        Ok(started) => started,
        Err(error) => return Ok(said(format!("❌ {}", why(&error)), "پرداخت آغاز نشد.")),
    };
    match started {
        Checkout::Opened => Ok(said(format!("✅ سفارش {trade_no} فعال شد."), "سفارش فعال شد.")),
        Checkout::Redirect(url) => {
            let Some((order, extra)) = of_customer(user_id, trade_no).await? else {
                return Ok(over_chat(NOT_WAITING));
            };
            let mut text = format!(
                "💳 پرداخت سفارش {trade_no}\n\nمبلغ نهایی درگاه: {}\n",
                toman(super::payable(&order, &extra)).await
            );
            if let Some(fee) = extra.handling_amount.filter(|fee| *fee > 0) {
                text.push_str(&format!("شامل کارمزد: {}\n", toman(fee).await));
            }
            text.push_str(&format!(
                "\nلینک پرداخت:\n{url}\n\nپس از پرداخت، نتیجه را از دکمهٔ پیگیری بررسی کنید."
            ));
            let buttons = json!({ "inline_keyboard": [
                [{ "text": "💳 پرداخت آنلاین", "url": url }],
                [{ "text": "🔃 پیگیری نتیجهٔ پرداخت", "callback_data": format!("tg_order_view_{trade_no}") }],
                cancel_button(trade_no),
            ] });
            Ok((Some(text), Some(buttons), "لینک پرداخت ساخته شد.".into()))
        }
        Checkout::Card(card) => {
            let mut state = platform::ensure_bot_state(telegram_id, Some(user_id)).await?;
            update!(state {
                step: &format!("card_tracking:{trade_no}"),
                data_json: "{}",
            })
            .await?;
            let shown = |key: &str| card[key].as_str().unwrap_or_default().to_owned();
            let bank = Some(shown("bank_name")).filter(|bank| !bank.is_empty());
            let text = format!(
                "💳 پرداخت کارت‌به‌کارت سفارش {trade_no}\n\nشماره کارت:\n{}\nبه نام: {}\n{}مبلغ: {}\nمهلت پرداخت: {} دقیقه\n\nمبلغ دقیق را واریز و عکس رسید یا شماره پیگیری را همین‌جا ارسال کنید.",
                shown("card_number"),
                shown("card_holder"),
                bank.map(|bank| format!("بانک: {bank}\n")).unwrap_or_default(),
                toman(card["amount"].as_i64().unwrap_or(0)).await,
                card["remaining_seconds"].as_i64().unwrap_or(0) / 60,
            );
            Ok((
                Some(text),
                Some(json!({ "inline_keyboard": [cancel_button(trade_no)] })),
                "اطلاعات کارت ارسال شد.".into(),
            ))
        }
    }
}

/// A customer who was shown the card sends the picture of the receipt or the tracking number.
/// Says what to answer, and whether the bot goes on waiting for one of them.
pub(crate) async fn receipt(
    user_id: u64,
    trade_no: &str,
    text: &str,
    caption: Option<&str>,
    picture: Option<&str>,
) -> laravel::Result<(Screen, bool)> {
    let track = Some(json!({ "inline_keyboard": [
        [{ "text": "🧾 وضعیت سفارش", "callback_data": format!("tg_order_view_{trade_no}") }],
    ] }));
    if let Err(error) = cards::awaited(user_id, trade_no).await {
        return Ok(((format!("❌ {}", why(&error)), track), false));
    }
    let claim = match picture {
        Some(file) => {
            // The admins get the picture by its id at Telegram; the copy is for the panel's page.
            let copy = platform::fetch_telegram_file_bytes(file).await.ok().flatten();
            Claim {
                // Under a picture people write anything; only a tracking number is taken as one.
                tracking_number: caption.filter(|caption| cards::tracking_number(caption).is_ok()),
                receipt: copy.and_then(|bytes| receipts::accept(bytes).ok()),
                telegram_file: Some(file),
                ..Claim::default()
            }
        }
        None => Claim {
            tracking_number: Some(text),
            ..Claim::default()
        },
    };
    match cards::claim(user_id, trade_no, claim).await {
        Ok(_) => {
            let what = if picture.is_some() {
                "تصویر رسید"
            } else {
                "شماره پیگیری"
            };
            let text = format!(
                "✅ {what} سفارش {trade_no} ثبت شد و در صف تأیید مدیر قرار گرفت. وضعیت بررسی را از بخش سفارش دنبال کنید."
            );
            Ok(((text, track), false))
        }
        Err(error) => {
            let text = format!("❌ {}\nدوباره بفرستید یا برای انصراف /cancel را بزنید.", why(&error));
            Ok(((text, None), true))
        }
    }
}

/// Put a discount code on an unpaid order. Says what to answer, and whether the bot goes on
/// waiting for a code.
pub(crate) async fn coupon(user_id: u64, trade_no: &str, code: &str) -> laravel::Result<(Screen, bool)> {
    let applied = match commerce::apply_coupon(user_id, trade_no, code).await {
        Ok(applied) => applied,
        Err(error) => {
            // Another code may still do, as long as the order takes one.
            let waits = of_customer(user_id, trade_no)
                .await?
                .is_some_and(|(order, extra)| order.status == "pending" && commerce::takes_coupon(&extra));
            let text = format!("❌ {}", why(&error));
            return Ok(if waits {
                let back = json!({ "inline_keyboard": [
                    [{ "text": "↩️ ادامه بدون کد", "callback_data": format!("tg_checkout_{trade_no}") }],
                ] });
                (
                    (format!("{text}\nکد دیگری بفرستید یا بدون کد ادامه دهید."), Some(back)),
                    true,
                )
            } else {
                ((text, None), false)
            });
        }
    };
    let mut text = format!("✅ کد تخفیف اعمال شد.\nتخفیف: {}", toman(applied.discount).await);
    if applied.refund > 0 {
        text.push_str(&format!("\nبازگشت به کیف پول: {}", toman(applied.refund).await));
    }
    if applied.order.amount > 0 {
        return Ok((checkout(user_id, trade_no, &text).await?, false));
    }
    commerce::open_order(applied.order.id, Some(trade_no), false).await?;
    text.push_str(&format!("\n\n🎉 سفارش {trade_no} رایگان شد و فعال گردید."));
    Ok(((text, None), false))
}

// ── Decisions ──────────────────────────────────────────────────────────────

/// Why a transfer can be rejected: the button's key and text, and what the customer reads.
const REASONS: [(&str, &str, &str); 4] = [
    ("no_deposit", "واریز مشاهده نشد", "واریزی مشاهده نشد"),
    ("wrong_amount", "مبلغ اشتباه", "مبلغ اشتباه است"),
    ("invalid_tracking", "شماره پیگیری نامعتبر", "شماره پیگیری نامعتبر است"),
    ("fraud", "تقلب", "تشخیص تقلب"),
];

#[derive(Debug, PartialEq, Eq)]
enum Decision<'a> {
    Whole,
    OtherAmount,
    AskReason,
    Back,
    Reject(&'a str),
}

/// Which decision about which card payment a button stands for.
fn decision(data: &str) -> Option<(Decision<'_>, u64)> {
    let of = |decision, id: &str| Some((decision, id.parse().ok()?));
    if let Some(id) = data.strip_prefix("card_verify_full_") {
        of(Decision::Whole, id)
    } else if let Some(id) = data.strip_prefix("card_verify_diff_") {
        of(Decision::OtherAmount, id)
    } else if let Some(rest) = data.strip_prefix("card_confirm_reject_") {
        let (id, key) = rest.split_once('_')?;
        let reason = REASONS
            .iter()
            .find(|reason| reason.0 == key)
            .map_or("واریز تأیید نشد", |reason| reason.2);
        of(Decision::Reject(reason), id)
    } else if let Some(id) = data.strip_prefix("card_reject_back_") {
        of(Decision::Back, id)
    } else if let Some(id) = data.strip_prefix("card_reject_") {
        of(Decision::AskReason, id)
    } else {
        None
    }
}

fn reason_buttons(id: u64) -> Value {
    let button = |(key, text, _): &(&str, &str, &str)| json!({ "text": text, "callback_data": format!("card_confirm_reject_{id}_{key}") });
    let mut rows: Vec<Value> = REASONS
        .chunks(2)
        .map(|pair| pair.iter().map(button).collect())
        .collect();
    rows.push(json!([{ "text": "↩️ انصراف", "callback_data": format!("card_reject_back_{id}") }]));
    json!({ "inline_keyboard": rows })
}

async fn show_buttons(chat: i64, message: Option<i64>, buttons: Value) -> bool {
    match message.filter(|message| *message > 0) {
        Some(message) => platform::edit_telegram_message_reply_markup(chat, message, buttons)
            .await
            .unwrap_or(false),
        None => false,
    }
}

async fn show_done(chat: i64, message: Option<i64>, what: &str) {
    let done = json!({ "inline_keyboard": [[{ "text": what, "callback_data": "card_done" }]] });
    show_buttons(chat, message, done).await;
}

/// The buttons under a card payment's request. `None` for a button that is not one of them.
pub(crate) async fn decide(
    chat: i64,
    telegram_id: i64,
    message: Option<i64>,
    data: &str,
) -> laravel::Result<Option<Pressed>> {
    if data == "card_done" {
        return Ok(Some(over_chat("این پرداخت قبلاً پردازش شده است.")));
    }
    let Some((decision, id)) = decision(data) else {
        return Ok(None);
    };
    let admin = match UserProfile::first_where(UserProfile::telegram_id.eq(Some(telegram_id))).await? {
        Some(profile) if Administrator::check(profile.user_id).await? => profile.user_id,
        _ => return Ok(Some(over_chat(DENIED))),
    };
    let refused = |error: laravel::Error| Ok(Some(over_chat(format!("❌ {}", why(&error)))));
    match decision {
        Decision::Whole => match cards::verify_full(admin, id).await {
            Ok(outcome) => {
                show_done(chat, message, "✅ تأیید شد").await;
                Ok(Some(said(
                    format!("✅ پرداخت کارت‌به‌کارت #{id}: {outcome}"),
                    "✅ پرداخت تأیید شد.",
                )))
            }
            Err(error) => refused(error),
        },
        Decision::Reject(reason) => match cards::reject(admin, id, reason).await {
            Ok(_) => {
                show_done(chat, message, &format!("❌ رد شد: {reason}")).await;
                Ok(Some(said(
                    format!("❌ پرداخت کارت‌به‌کارت #{id} رد شد: {reason}"),
                    "❌ پرداخت رد شد.",
                )))
            }
            Err(error) => refused(error),
        },
        Decision::OtherAmount => {
            let card = match cards::undecided(id).await {
                Ok(card) => card,
                Err(error) => return refused(error),
            };
            let mut state = platform::ensure_bot_state(telegram_id, Some(admin)).await?;
            update!(state {
                step: &format!("card_diff_amount:{id}"),
                data_json: &json!({ "message_id": message }).to_string(),
            })
            .await?;
            Ok(Some(said(
                format!(
                    "💰 تأیید پرداخت #{id} با مبلغ متفاوت\n\nمبلغ سفارش: {}\n\nمبلغ واقعی واریز شده را به تومان وارد کنید (برای انصراف /cancel):",
                    toman(card.expected_amount).await
                ),
                "مبلغ واقعی را وارد کنید.",
            )))
        }
        Decision::AskReason => {
            if let Err(error) = cards::undecided(id).await {
                return refused(error);
            }
            if show_buttons(chat, message, reason_buttons(id)).await {
                return Ok(Some(over_chat("دلیل رد را انتخاب کنید.")));
            }
            Ok(Some((
                Some(format!("دلیل رد پرداخت کارت‌به‌کارت #{id} را انتخاب کنید:")),
                Some(reason_buttons(id)),
                "دلیل رد را انتخاب کنید.".into(),
            )))
        }
        Decision::Back => {
            if let Err(error) = cards::undecided(id).await {
                return refused(error);
            }
            show_buttons(chat, message, decision_buttons(id)).await;
            Ok(Some(over_chat("رد پرداخت انجام نشد.")))
        }
    }
}

/// The amount an admin says has arrived, after the button for another amount. Says what to answer,
/// and whether the bot goes on waiting for an amount.
pub(crate) async fn arrived(
    chat: i64,
    admin: u64,
    id: u64,
    message: Option<i64>,
    text: &str,
) -> laravel::Result<(String, bool)> {
    let Some(amount) = platform::parse_tg_amount(text) else {
        let text = "❌ مبلغ را به‌صورت عدد صحیح و مثبت به تومان وارد کنید؛ مثل ۵۰٬۰۰۰.";
        return Ok((text.into(), true));
    };
    match cards::verify_amount(admin, id, amount).await {
        Ok(outcome) => {
            show_done(chat, message, "✅ پردازش شد").await;
            Ok((
                format!(
                    "✅ پرداخت کارت‌به‌کارت #{id} با مبلغ {} ثبت شد.\n{outcome}",
                    toman(amount).await
                ),
                false,
            ))
        }
        Err(error) => Ok((format!("❌ {}", why(&error)), false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_names_one_decision_about_one_payment() {
        for (data, expected) in [
            ("card_verify_full_12", Some((Decision::Whole, 12))),
            ("card_verify_diff_12", Some((Decision::OtherAmount, 12))),
            ("card_reject_12", Some((Decision::AskReason, 12))),
            ("card_reject_back_12", Some((Decision::Back, 12))),
            (
                "card_confirm_reject_12_no_deposit",
                Some((Decision::Reject("واریزی مشاهده نشد"), 12)),
            ),
            (
                "card_confirm_reject_12_other",
                Some((Decision::Reject("واریز تأیید نشد"), 12)),
            ),
            ("card_confirm_reject_12", None),
            ("card_verify_full_", None),
            ("card_verify_full_x", None),
            ("tg_buy", None),
        ] {
            assert_eq!(decision(data), expected, "{data}");
        }
    }

    #[test]
    fn every_button_fits_telegrams_64_bytes() {
        let rows = reason_buttons(u64::MAX);
        let trade_no = "IRB1893456000abcdef012345";
        let longest = [
            format!("tg_pay_{}_{trade_no}", u32::MAX),
            format!("tg_order_cancel_{trade_no}"),
        ];
        let data = rows["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
            .map(|button| button["callback_data"].as_str().unwrap().to_owned())
            .chain(longest);
        for data in data {
            assert!(data.len() <= 64, "{data}");
        }
    }
}
