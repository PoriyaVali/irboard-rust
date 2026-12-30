use crate::models::{
    AccessKey, Administrator, AppBanner, AppCatalogItem, BotChannel, CardPayment, Coupon, DailyStat, Giftcard,
    KnowledgeArticle, MirrorExport, MusicSection, MusicTrack, MusicUpload, Node, Notice, Order, OrderExtra, Payment,
    Plan, PlanExtra, Posting, Product, ResellerLog, ServerGroup, ServerRoute, StatServer, Subscription,
    TelegramBotState, TelegramLinkCode, Ticket, TicketMessage, TrafficLog, User, UserProfile,
};
use crate::services::{access, auth_api, billing, commerce, protocols, settings};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use laravel::{
    db, hash,
    http::client,
    model::{create, update},
    storage,
    time::ToSpan,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

// ── Telegram Bot, Force-Join, Trial, Interactive Store & SSO ───────────────

pub async fn issue_telegram_link_code(user_id: u64) -> laravel::Result<String> {
    let raw = Uuid::new_v4().simple().to_string()[..12].to_uppercase();
    let code_hash = access::hash(&raw);
    let expires_at = laravel::now().timestamp().as_second() + 600;
    create!(TelegramLinkCode {
        user_id,
        code_hash: &code_hash,
        expires_at,
        used_at: None::<i64>,
    })
    .await?;
    Ok(raw)
}

pub async fn send_telegram_text(chat_id: i64, text: &str) -> laravel::Result<bool> {
    send_telegram_message(chat_id, text, None).await
}

pub async fn notify_admins_telegram(text: &str) -> laravel::Result<usize> {
    let admins = Administrator::query().get().await?;
    let mut sent = 0usize;
    for a in admins {
        if let Some(prof) = UserProfile::first_where(UserProfile::user_id.eq(a.user_id)).await?
            && let Some(tg_id) = prof.telegram_id
            && send_telegram_message(tg_id, text, None).await.unwrap_or(false)
        {
            sent += 1;
        }
    }
    Ok(sent)
}

pub async fn send_telegram_message(chat_id: i64, text: &str, reply_markup: Option<Value>) -> laravel::Result<bool> {
    let Some(token) = settings::get("telegram_bot_token")
        .await?
        .filter(|t| !t.trim().is_empty())
    else {
        return Ok(false);
    };
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let mut payload = json!({
        "chat_id": chat_id,
        "text": text,
    });
    if let Some(rm) = reply_markup {
        payload["reply_markup"] = rm;
    }
    let resp = client::post(&url).json(payload).accept_json().await;
    Ok(resp.is_ok_and(|r| r.successful()))
}

pub async fn verify_telegram_webhook_token(provided: Option<&str>) -> laravel::Result<bool> {
    let Some(secret) = settings::get("telegram_webhook_secret")
        .await?
        .or(settings::get("telegram_bot_token").await?)
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(false);
    };
    let Some(token) = provided.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    let sha = access::hash(&secret);
    Ok(auth_api::constant_time_eq(token.as_bytes(), secret.as_bytes())
        || auth_api::constant_time_eq(token.as_bytes(), sha.as_bytes()))
}

async fn ensure_bot_state(telegram_id: i64, user_id: Option<u64>) -> laravel::Result<TelegramBotState> {
    if let Some(mut st) = TelegramBotState::first_where(TelegramBotState::telegram_id.eq(telegram_id)).await? {
        if let Some(uid) = user_id
            && st.user_id != Some(uid as i64)
        {
            update!(st {
                user_id: Some(uid as i64),
            })
            .await?;
        }
        return Ok(st);
    }
    create!(TelegramBotState {
        telegram_id,
        user_id: user_id.map(|u| u as i64),
        step: "",
        data_json: "{}",
        test_count: 0_i32,
    })
    .await
}

async fn check_bot_channels(from_id: i64) -> laravel::Result<Option<(String, Value)>> {
    if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(prof.user_id).await?
    {
        return Ok(None);
    }
    let channels = BotChannel::query()
        .filter(BotChannel::enabled.eq(true))
        .order_by(BotChannel::id.asc())
        .get()
        .await?;
    if channels.is_empty() {
        return Ok(None);
    }
    let Some(token) = settings::get("telegram_bot_token")
        .await?
        .filter(|t| !t.trim().is_empty())
    else {
        return Ok(None);
    };
    let mut missing = Vec::new();
    for ch in channels {
        let url = format!("https://api.telegram.org/bot{token}/getChatMember");
        let joined = match client::post(&url)
            .json(json!({ "chat_id": ch.chat_id, "user_id": from_id }))
            .accept_json()
            .await
        {
            Ok(resp) if resp.successful() => {
                let body: Value = resp.json().unwrap_or_else(|_| json!({}));
                let st = body.pointer("/result/status").and_then(Value::as_str).unwrap_or("");
                matches!(st, "member" | "administrator" | "creator" | "restricted")
            }
            _ => false,
        };
        if !joined {
            missing.push(ch);
        }
    }
    if missing.is_empty() {
        return Ok(None);
    }
    let mut rows: Vec<Value> = missing
        .iter()
        .map(|ch| {
            let link = if ch.invite_link.trim().starts_with("http") {
                ch.invite_link.trim().to_owned()
            } else {
                format!("https://t.me/{}", ch.chat_id.trim_start_matches('@'))
            };
            json!([{ "text": format!("عضویت در {}", ch.title), "url": link }])
        })
        .collect();
    rows.push(json!([{ "text": "✅ بررسی عضویت", "callback_data": "tg_check_channels" }]));
    Ok(Some((
        "برای استفاده از ربات ابتدا در کانال‌های زیر عضو شوید و سپس دکمهٔ بررسی عضویت را بزنید:".into(),
        json!({ "inline_keyboard": rows }),
    )))
}

/// Activate a one-time Telegram trial subscription honoring `try_out_plan_id`, `try_out_hour`, and `test_limit`.
pub async fn activate_telegram_trial(from_id: i64, user_id: u64) -> laravel::Result<(bool, String)> {
    let plan_id = settings::get_i64("try_out_plan_id", 0).await?;
    let hours = settings::get_i64("try_out_hour", 1).await?;
    let limit = settings::get_i64("test_limit", 1).await? as i32;
    if plan_id <= 0 || hours <= 0 || limit <= 0 {
        return Ok((false, "اکانت تست در حال حاضر فعال نیست.".into()));
    }
    let Some(plan) = Plan::find(plan_id as u64).await? else {
        return Ok((false, "پلن تست یافت نشد.".into()));
    };
    if !plan.enabled || plan.quota_gib <= 0 {
        return Ok((false, "اکانت تست در حال حاضر فعال نیست.".into()));
    }
    let prof = auth_api::ensure_profile(user_id).await?;
    let is_admin = Administrator::check(user_id).await?;
    let mut state = ensure_bot_state(from_id, Some(user_id)).await?;
    let has_sub = Subscription::first_where(Subscription::user_id.eq(user_id))
        .await?
        .is_some();
    let has_paid_order = Order::query()
        .filter(Order::user_id.eq(user_id) & Order::status.eq("paid"))
        .first()
        .await?
        .is_some();
    if prof.banned || is_admin || prof.is_staff || state.test_count >= limit || has_sub || has_paid_order {
        return Ok((
            false,
            "اکانت تست مخصوص حساب‌های جدید و بدون اشتراک است؛ سرویس فعلی شما حفظ می‌شود.".into(),
        ));
    }
    if let Some(pe) = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?
        && let Some(cap) = pe.capacity_limit
        && cap > 0
    {
        let current = Subscription::query()
            .filter(Subscription::plan_id.eq(plan.id))
            .get()
            .await?
            .len() as i32;
        if current >= cap {
            return Ok((false, "ظرفیت اکانت تست تکمیل شده است.".into()));
        }
    }
    let expires = laravel::now().timestamp().as_second() + hours * 3600;
    create!(Subscription {
        user_id,
        plan_id: plan.id,
        quota_bytes: plan.quota_gib * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
        expires,
    })
    .await?;
    let key = auth_api::ensure_access_key(user_id).await?;
    let next_count = state.test_count + 1;
    update!(state {
        test_count: next_count,
        step: "",
        data_json: "{}",
    })
    .await?;
    let base = settings::get_or("app_url", &laravel::config().app.url).await?;
    let sub_url = format!(
        "{}/api/v1/client/subscribe?token={}",
        base.trim_end_matches('/'),
        key.token
    );
    Ok((
        true,
        format!(
            "اکانت تست ({} گیگابایت، {} ساعت) با موفقیت فعال شد.\nلینک اشتراک:\n{sub_url}",
            plan.quota_gib, hours
        ),
    ))
}

async fn telegram_plans_menu() -> laravel::Result<(String, Option<Value>)> {
    let plans = Plan::query()
        .filter(Plan::enabled.eq(true))
        .order_by(Plan::price.asc())
        .get()
        .await?;
    if plans.is_empty() {
        return Ok(("فعلاً پلن فعالی ثبت نشده است.".into(), None));
    }
    let currency = tg_currency().await;
    let mut lines = vec!["پلن‌های فعال اشتراک (برای خرید روی پلن بزنید):".to_owned()];
    let mut rows = Vec::new();
    for p in plans {
        lines.push(format!("• {} — {} GiB — {} {currency}", p.name, p.quota_gib, p.price));
        rows.push(json!([{
            "text": format!("خرید {} ({} GiB)", p.name, p.quota_gib),
            "callback_data": format!("tg_plan_{}", p.id)
        }]));
    }
    Ok((lines.join("\n"), Some(json!({ "inline_keyboard": rows }))))
}

async fn tg_currency() -> String {
    settings::get_or("currency_symbol", "تومان")
        .await
        .unwrap_or_else(|_| "تومان".to_owned())
}

async fn telegram_plan_periods(plan_id: u64) -> laravel::Result<(String, Option<Value>)> {
    let Some(plan) = Plan::find(plan_id).await? else {
        return Ok(("پلن یافت نشد.".into(), None));
    };
    let currency = tg_currency().await;
    let pe = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
    let mut rows = Vec::new();
    let periods: Vec<(&str, &str, Option<i64>)> = vec![
        (
            "month_price",
            "ماهانه",
            pe.as_ref().and_then(|e| e.month_price).or(Some(plan.price)),
        ),
        ("quarter_price", "سه‌ماهه", pe.as_ref().and_then(|e| e.quarter_price)),
        ("half_year_price", "شش‌ماهه", pe.as_ref().and_then(|e| e.half_year_price)),
        ("year_price", "سالانه", pe.as_ref().and_then(|e| e.year_price)),
        ("onetime_price", "یک‌بارمصرف", pe.as_ref().and_then(|e| e.onetime_price)),
    ];
    for (key, label, price) in periods {
        if let Some(val) = price
            && val >= 0
        {
            rows.push(json!([{
                "text": format!("{label} — {val} {currency}"),
                "callback_data": format!("tg_order_{}_{}", plan.id, key)
            }]));
        }
    }
    Ok((
        format!(
            "دورهٔ اشتراک برای پلن «{}» ({} GiB) را انتخاب کنید:",
            plan.name, plan.quota_gib
        ),
        Some(json!({ "inline_keyboard": rows })),
    ))
}

async fn telegram_create_order(from_id: i64, plan_id: u64, period: &str) -> laravel::Result<(String, Option<Value>)> {
    let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? else {
        return Ok(("ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into(), None));
    };
    // Cancel stale pending orders before creating a new Telegram order
    let pending = Order::query()
        .filter(Order::user_id.eq(prof.user_id) & Order::status.eq("pending"))
        .get()
        .await?;
    for mut old in pending {
        let _ = update!(old { status: "cancelled" }).await;
    }
    let (order, extra) =
        match commerce::create_api_order(prof.user_id, plan_id, period, None, None, false, "telegram").await {
            Ok(res) => res,
            Err(e) => return Ok((format!("امکان ثبت سفارش نیست: {e}"), None)),
        };
    let bal = billing::balance(prof.user_id).await?;
    if order.amount == 0 || bal >= order.amount {
        commerce::open_order(order.id, Some("telegram_wallet"), order.amount > 0).await?;
        let key = auth_api::ensure_access_key(prof.user_id).await?;
        let base = settings::get_or("app_url", &laravel::config().app.url).await?;
        let sub_url = format!(
            "{}/api/v1/client/subscribe?token={}",
            base.trim_end_matches('/'),
            key.token
        );
        return Ok((
            format!(
                "سفارش {} با موفقیت از کیف پول پرداخت و اشتراک فعال شد.\nلینک اشتراک:\n{sub_url}",
                extra.trade_no
            ),
            None,
        ));
    }
    let currency = tg_currency().await;
    let rows = vec![
        json!([{ "text": "💳 پرداخت آنلاین (زیبال)", "callback_data": format!("tg_pay_zibal_{}", extra.trade_no) }]),
        json!([{ "text": "🏦 پرداخت کارت‌به‌کارت", "callback_data": format!("tg_pay_card_{}", extra.trade_no) }]),
    ];
    Ok((
        format!(
            "سفارش {} ثبت شد.\nمبلغ قابل پرداخت: {} {currency}\nموجودی کیف پول شما: {} {currency}\nروش پرداخت را انتخاب کنید:",
            extra.trade_no, order.amount, bal
        ),
        Some(json!({ "inline_keyboard": rows })),
    ))
}

pub async fn handle_telegram_webhook(payload: &Value) -> laravel::Result<Value> {
    if let Some(cb) = payload.get("callback_query") {
        let chat_id = cb
            .pointer("/message/chat/id")
            .and_then(Value::as_i64)
            .or_else(|| cb.pointer("/from/id").and_then(Value::as_i64))
            .unwrap_or(0);
        let from_id = cb.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
        let data = cb.get("data").and_then(Value::as_str).unwrap_or("");
        if chat_id <= 0 || chat_id != from_id {
            return Ok(json!({ "ok": true, "ignored": true }));
        }
        let (reply, markup) = handle_telegram_callback(from_id, data).await?;
        let _ = send_telegram_message(chat_id, &reply, markup).await;
        return Ok(json!({ "ok": true, "reply": reply }));
    }

    let Some(msg) = payload.get("message") else {
        return Ok(json!({ "ok": true }));
    };
    let chat_type = msg.pointer("/chat/type").and_then(Value::as_str).unwrap_or("private");
    let chat_id = msg.pointer("/chat/id").and_then(Value::as_i64).unwrap_or(0);
    let from_id = msg.pointer("/from/id").and_then(Value::as_i64).unwrap_or(0);
    if chat_type != "private" || chat_id <= 0 || chat_id != from_id {
        return Ok(json!({ "ok": true, "ignored": true }));
    }
    let text = msg.get("text").and_then(Value::as_str).unwrap_or("").trim();

    // Admin ticket reply via reply_to_message containing #<ticket_id>
    if let Some(replied) = msg.pointer("/reply_to_message/text").and_then(Value::as_str)
        && !text.is_empty()
        && let Some(profile) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(profile.user_id).await?
        && let Some(tid) = extract_ticket_id(replied)
        && let Some(ticket) = Ticket::find(tid).await?
        && !ticket.closed
    {
        create!(TicketMessage {
            ticket_id: tid,
            user_id: profile.user_id,
            message: text,
        })
        .await?;
        let reply = format!("پاسخ شما روی تیکت #{tid} ثبت شد.");
        let _ = send_telegram_message(chat_id, &reply, None).await;
        return Ok(json!({ "ok": true, "reply": reply }));
    }

    let mut parts = text.split_whitespace();
    let raw_cmd = parts.next().unwrap_or("");
    let cmd = raw_cmd.split('@').next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().unwrap_or("");
    let rest: String = text.strip_prefix(raw_cmd).unwrap_or("").trim().to_owned();

    // Force-join channel verification before non-bind commands
    if !matches!(cmd.as_str(), "/bind" | "/rebind" | "/unbind")
        && !(cmd == "/start" && arg.starts_with("bind_"))
        && let Some((prompt, kb)) = check_bot_channels(from_id).await?
    {
        let _ = send_telegram_message(chat_id, &prompt, Some(kb)).await;
        return Ok(json!({ "ok": true, "force_join": true, "reply": prompt }));
    }

    // Handle active multi-step state (e.g., submitting card-to-card tracking code)
    if !text.starts_with('/')
        && !text.is_empty()
        && let Some(mut st) = TelegramBotState::first_where(TelegramBotState::telegram_id.eq(from_id)).await?
        && let Some(trade_no) = st.step.strip_prefix("card_tracking:")
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
    {
        let trade = trade_no.to_owned();
        if CardPayment::first_where(CardPayment::trade_no.eq(&trade))
            .await?
            .is_none()
        {
            let _ = commerce::card_payment_info(prof.user_id, &trade).await;
        }
        let currency = tg_currency().await;
        let reply = match commerce::card_payment_claim(prof.user_id, &trade, Some(text), None).await {
            Ok(cp) => {
                update!(st {
                    step: "",
                    data_json: "{}"
                })
                .await?;
                let admin_msg = format!(
                    "درخواست کارت‌به‌کارت جدید #{}\nسفارش: {}\nکد پیگیری: {}\nمبلغ: {} {currency}",
                    cp.id, trade, text, cp.expected_amount
                );
                let _ = notify_admins_telegram(&admin_msg).await;
                format!("کد پیگیری برای سفارش {trade} ثبت شد و در صف تأیید مدیر قرار گرفت.")
            }
            Err(e) => format!("خطا در ثبت کد پیگیری: {e}"),
        };
        let _ = send_telegram_message(chat_id, &reply, None).await;
        return Ok(json!({ "ok": true, "reply": reply }));
    }

    let (reply, markup): (String, Option<Value>) = match cmd.as_str() {
        "/start" if arg.starts_with("bind_") => (bind_telegram_code(from_id, arg.trim_start_matches("bind_")).await?, None),
        "/bind" => (bind_telegram_code(from_id, arg).await?, None),
        "/rebind" => (rebind_telegram_account(from_id, arg).await?, None),
        "/unbind" => {
            if let Some(mut prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                update!(prof {
                    telegram_id: None::<i64>
                })
                .await?;
                ("اتصال تلگرام از حساب شما حذف شد.".into(), None)
            } else {
                ("حسابی به این تلگرام متصل نیست.".into(), None)
            }
        }
        "/start" | "/menu" => (
            "به ربات ایربورد خوش آمدید.\nدستورات: /bind <کد> | /rebind <کد یا توکن> | /buy | /trial | /traffic | /plans | /getlatesturl | /ticket موضوع|پیام | /unbind".into(),
            Some(json!({
                "inline_keyboard": [
                    [{ "text": "🛒 خرید اشتراک", "callback_data": "tg_buy" }, { "text": "🎁 اکانت تست", "callback_data": "tg_trial" }],
                    [{ "text": "📊 وضعیت اشتراک", "callback_data": "tg_status" }]
                ]
            })),
        ),
        "/plans" | "/buy" => telegram_plans_menu().await?,
        "/trial" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let (_ok, msg) = activate_telegram_trial(from_id, prof.user_id).await?;
                (msg, None)
            } else {
                ("ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into(), None)
            }
        }
        "/traffic" | "/services" | "/account" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let bal = billing::balance(prof.user_id).await?;
                let currency = tg_currency().await;
                if let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? {
                    let used_gb = sub.used_bytes as f64 / protocols::BYTES_PER_GB as f64;
                    let total_gb = sub.quota_bytes as f64 / protocols::BYTES_PER_GB as f64;
                    (
                        format!(
                            "مصرف: {used_gb:.2} از {total_gb:.2} GiB\nاعتبار کیف پول: {bal} {currency}\nامتیاز وفاداری: {}",
                            prof.loyalty_points
                        ),
                        None,
                    )
                } else {
                    (format!("اشتراک فعالی ندارید.\nاعتبار کیف پول: {bal} {currency}"), None)
                }
            } else {
                ("ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into(), None)
            }
        }
        "/getlatesturl" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let key = auth_api::ensure_access_key(prof.user_id).await?;
                let base = settings::get_or("app_url", &laravel::config().app.url).await?;
                (format!("{}/api/v1/client/subscribe?token={}", base.trim_end_matches('/'), key.token), None)
            } else {
                ("ابتدا حساب خود را متصل کنید.".into(), None)
            }
        }
        "/ticket" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let (subject, body) = rest.split_once('|').unwrap_or(("پشتیبانی تلگرام", rest.as_str()));
                if body.trim().is_empty() {
                    ("قالب صحیح: /ticket موضوع | متن پیام".into(), None)
                } else if Ticket::query()
                    .filter(Ticket::user_id.eq(prof.user_id) & Ticket::closed.eq(false))
                    .first()
                    .await?
                    .is_some()
                {
                    ("شما یک تیکت باز دارید.".into(), None)
                } else {
                    let t = create!(Ticket {
                        user_id: prof.user_id,
                        subject: subject.trim(),
                        level: 1_i32,
                        closed: false,
                    })
                    .await?;
                    create!(TicketMessage {
                        ticket_id: t.id,
                        user_id: prof.user_id,
                        message: body.trim(),
                    })
                    .await?;
                    (format!("تیکت #{} ثبت شد.", t.id), None)
                }
            } else {
                ("ابتدا حساب خود را متصل کنید.".into(), None)
            }
        }
        "/admin" | "/search" | "/edit" | "/backup" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
                && Administrator::check(prof.user_id).await?
            {
                let reply = match cmd.as_str() {
                    "/backup" => tg_cmd_backup(from_id, &rest).await?,
                    "/search" => tg_cmd_search(&rest).await?,
                    "/admin" => tg_cmd_admin(prof.user_id, &rest).await?,
                    "/edit" => tg_cmd_edit(&rest).await?,
                    _ => unreachable!(),
                };
                (reply, None)
            } else {
                ("این دستور مخصوص مدیران است.".into(), None)
            }
        }
        _ => ("دستور شناخته نشد. /menu را بفرستید.".into(), None),
    };

    let _ = send_telegram_message(chat_id, &reply, markup).await;
    Ok(json!({ "ok": true, "reply": reply }))
}

async fn handle_telegram_callback(from_id: i64, data: &str) -> laravel::Result<(String, Option<Value>)> {
    if data == "tg_check_channels" {
        if let Some((prompt, kb)) = check_bot_channels(from_id).await? {
            return Ok((prompt, Some(kb)));
        }
        return Ok((
            "عضویت شما در کانال‌ها تأیید شد! اکنون می‌توانید از /menu یا /buy استفاده کنید.".into(),
            None,
        ));
    }
    if let Some((prompt, kb)) = check_bot_channels(from_id).await? {
        return Ok((prompt, Some(kb)));
    }
    if data == "tg_buy" {
        return telegram_plans_menu().await;
    }
    if data == "tg_trial" {
        if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
            let (_ok, msg) = activate_telegram_trial(from_id, prof.user_id).await?;
            return Ok((msg, None));
        }
        return Ok(("ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into(), None));
    }
    if data == "tg_status" {
        if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
            let bal = billing::balance(prof.user_id).await?;
            let currency = tg_currency().await;
            if let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? {
                let used = sub.used_bytes as f64 / protocols::BYTES_PER_GB as f64;
                let total = sub.quota_bytes as f64 / protocols::BYTES_PER_GB as f64;
                return Ok((
                    format!("مصرف: {used:.2} / {total:.2} GiB | کیف پول: {bal} {currency}"),
                    None,
                ));
            }
            return Ok((format!("اشتراک فعالی ندارید. کیف پول: {bal} {currency}"), None));
        }
        return Ok(("ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into(), None));
    }
    if let Some(pid_s) = data.strip_prefix("tg_plan_")
        && let Ok(pid) = pid_s.parse::<u64>()
    {
        return telegram_plan_periods(pid).await;
    }
    if let Some(rest) = data.strip_prefix("tg_order_")
        && let Some((pid_s, period)) = rest.split_once('_')
        && let Ok(pid) = pid_s.parse::<u64>()
    {
        return telegram_create_order(from_id, pid, period).await;
    }
    if let Some(trade_no) = data.strip_prefix("tg_pay_zibal_")
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && let Some(extra) = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no)).await?
        && let Some(order) = Order::find(extra.order_id).await?
        && order.user_id == prof.user_id
    {
        let payments = Payment::query().filter(Payment::enable.eq(true)).get().await?;
        if let Some(zibal) = payments
            .into_iter()
            .find(|p| p.payment.eq_ignore_ascii_case("zibal") || p.payment.eq_ignore_ascii_case("zibalpayment"))
        {
            match commerce::initiate_zibal(&order, &extra, &zibal).await {
                Ok(url) => {
                    return Ok((
                        format!("لینک پرداخت آنلاین سفارش {trade_no}:\n{url}"),
                        Some(json!({ "inline_keyboard": [[{ "text": "ورود به درگاه زیبال", "url": url }]] })),
                    ));
                }
                Err(e) => return Ok((format!("خطا در ایجاد لینک پرداخت: {e}"), None)),
            }
        }
        return Ok(("درگاه زیبال فعال نیست.".into(), None));
    }
    if let Some(trade_no) = data.strip_prefix("tg_pay_card_")
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
    {
        let currency = tg_currency().await;
        let info = commerce::card_payment_info(prof.user_id, trade_no).await?;
        let mut st = ensure_bot_state(from_id, Some(prof.user_id)).await?;
        let next_step = format!("card_tracking:{trade_no}");
        update!(st { step: &next_step }).await?;
        return Ok((
            format!(
                "پرداخت کارت‌به‌کارت سفارش {trade_no}\nشماره کارت: {}\nبه نام: {}\nمبلغ: {} {currency}\nپس از واریز، شماره پیگیری را همین‌جا ارسال کنید.",
                info["card_number"].as_str().unwrap_or("—"),
                info["card_holder"].as_str().unwrap_or("—"),
                info["expected_amount"].as_i64().unwrap_or(0)
            ),
            None,
        ));
    }
    if let Some(id_s) = data.strip_prefix("card_verify_full_")
        && let Ok(cid) = id_s.parse::<u64>()
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(prof.user_id).await?
    {
        commerce::card_verify_full(prof.user_id, cid).await?;
        return Ok((format!("پرداخت کارت‌به‌کارت #{cid} تأیید کامل شد."), None));
    }
    if let Some(id_s) = data.strip_prefix("card_reject_")
        && let Ok(cid) = id_s.parse::<u64>()
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(prof.user_id).await?
    {
        commerce::card_reject(prof.user_id, cid, "رد شده توسط مدیر از تلگرام").await?;
        return Ok((format!("پرداخت کارت‌به‌کارت #{cid} رد شد."), None));
    }
    Ok(("عملیات پردازش شد.".into(), None))
}

async fn bind_telegram_code(telegram_id: i64, raw_code: &str) -> laravel::Result<String> {
    let code = raw_code.trim().to_uppercase();
    if code.is_empty() {
        return Ok("کد اتصال را وارد کنید: /bind <کد>".into());
    }
    let code_hash = access::hash(&code);
    let now = laravel::now().timestamp().as_second();
    let Some(mut entry) = TelegramLinkCode::query()
        .filter(TelegramLinkCode::code_hash.eq(&code_hash) & TelegramLinkCode::used_at.is_null())
        .first()
        .await?
    else {
        return Ok("کد اتصال نامعتبر یا قبلاً استفاده شده است.".into());
    };
    if entry.expires_at < now {
        return Ok("کد اتصال منقضی شده است.".into());
    }
    if let Some(other) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(telegram_id))).await?
        && other.user_id != entry.user_id
    {
        return Ok("این حساب تلگرام قبلاً به کاربر دیگری متصل شده است.".into());
    }
    let mut prof = auth_api::ensure_profile(entry.user_id).await?;
    update!(prof {
        telegram_id: Some(telegram_id)
    })
    .await?;
    update!(entry { used_at: Some(now) }).await?;
    Ok("حساب شما با موفقیت به تلگرام متصل شد.".into())
}

async fn rebind_telegram_account(telegram_id: i64, raw: &str) -> laravel::Result<String> {
    let token_or_code = raw.trim();
    if token_or_code.is_empty() {
        return Ok("استفاده: /rebind <کد اتصال یا توکن اشتراک>".into());
    }
    let now = laravel::now().timestamp().as_second();
    // 1. Try one-time link code first
    let code_upper = token_or_code.to_uppercase();
    let code_hash = access::hash(&code_upper);
    let mut target_user_id: Option<u64> = None;
    if let Some(mut entry) = TelegramLinkCode::query()
        .filter(TelegramLinkCode::code_hash.eq(&code_hash) & TelegramLinkCode::used_at.is_null())
        .first()
        .await?
        && entry.expires_at >= now
    {
        target_user_id = Some(entry.user_id);
        update!(entry { used_at: Some(now) }).await?;
    }
    // 2. Fallback to permanent AccessKey token
    if target_user_id.is_none()
        && let Some(key) = AccessKey::first_where(AccessKey::token.eq(token_or_code)).await?
    {
        target_user_id = Some(key.user_id);
    }
    let Some(uid) = target_user_id else {
        return Ok("کد یا توکن اشتراک نامعتبر است.".into());
    };
    // Unbind any prior profile attached to this telegram_id
    if let Some(mut prev) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(telegram_id))).await?
        && prev.user_id != uid
    {
        update!(prev {
            telegram_id: None::<i64>
        })
        .await?;
    }
    let mut prof = auth_api::ensure_profile(uid).await?;
    update!(prof {
        telegram_id: Some(telegram_id)
    })
    .await?;
    let email = User::find(uid).await?.map(|u| u.email).unwrap_or_default();
    Ok(format!("حساب {email} (#{uid}) با موفقیت به این تلگرام بازمتصل شد."))
}

async fn tg_cmd_backup(admin_tg_id: i64, rest: &str) -> laravel::Result<String> {
    let sub = rest.trim().to_ascii_lowercase();
    if sub.is_empty() || sub == "status" {
        let interval = settings::get_or("backup_interval", "0").await?;
        let chat = settings::get_or("backup_admin_chat", "تنظیم‌نشده").await?;
        return Ok(format!(
            "وضعیت بکاپ خودکار:\nبازه (دقیقه): {interval}\nچت مقصد: {chat}\nدستورات: /backup now | /backup 0 | /backup <دقیقه>"
        ));
    }
    if sub == "now" {
        let res = send_scheduled_backup().await?;
        let bytes = res["bytes"].as_u64().unwrap_or(0);
        let sent = res["sent"].as_bool().unwrap_or(false);
        return Ok(format!("بکاپ اجرا شد.\nحجم: {bytes} بایت\nارسال به تلگرام: {sent}"));
    }
    let Ok(mins) = sub.parse::<i64>() else {
        return Ok("مقدار نامعتبر است. مثال: /backup 60 یا /backup now یا /backup 0".into());
    };
    if mins <= 0 {
        settings::set("backup_interval", "0").await?;
        return Ok("بکاپ زمان‌بندی‌شده غیرفعال شد.".into());
    }
    let clamped = mins.clamp(5, 10080);
    settings::set("backup_interval", clamped.to_string()).await?;
    settings::set("backup_admin_chat", admin_tg_id.to_string()).await?;
    Ok(format!(
        "بکاپ خودکار هر {clamped} دقیقه به این چت ({admin_tg_id}) ارسال خواهد شد."
    ))
}

async fn format_tg_user_detail(u: &User) -> laravel::Result<String> {
    let prof = auth_api::ensure_profile(u.id).await?;
    let bal = billing::balance(u.id).await?;
    let currency = tg_currency().await;
    let is_admin = Administrator::check(u.id).await?;
    let key = AccessKey::first_where(AccessKey::user_id.eq(u.id)).await?;
    let sub = Subscription::first_where(Subscription::user_id.eq(u.id)).await?;
    let sub_info = match sub {
        Some(s) => {
            let used = s.used_bytes as f64 / protocols::BYTES_PER_GB as f64;
            let total = s.quota_bytes as f64 / protocols::BYTES_PER_GB as f64;
            format!(
                "پلن #{} | مصرف: {used:.2}/{total:.2} GiB | انقضا: {}",
                s.plan_id, s.expires
            )
        }
        None => "بدون اشتراک فعال".to_owned(),
    };
    Ok(format!(
        "کاربر #{} ({})\nنقش: {} | وضعیت: {}\nکیف پول: {bal} {currency} | دستگاه: {}\nتلگرام: {}\nUUID: {}\nتوکن: {}\n{sub_info}",
        u.id,
        u.email,
        if is_admin { "مدیر" } else { "کاربر" },
        if prof.banned { "مسدود" } else { "فعال" },
        prof.device_limit,
        prof.telegram_id.map(|t| t.to_string()).unwrap_or_else(|| "—".into()),
        key.as_ref().map(|k| k.uuid.as_str()).unwrap_or("—"),
        key.as_ref().map(|k| k.token.as_str()).unwrap_or("—"),
    ))
}

async fn tg_cmd_search(rest: &str) -> laravel::Result<String> {
    let mut parts = rest.split_whitespace();
    let Some(first) = parts.next() else {
        return Ok("استفاده: /search [email|uuid|token|info] <عبارت>".into());
    };
    let (mode, query) = match first.to_ascii_lowercase().as_str() {
        "email" | "uuid" | "token" | "info" => {
            let q = parts.next().unwrap_or("");
            if q.is_empty() {
                return Ok("عبارت جستجو را وارد کنید.".into());
            }
            (first.to_ascii_lowercase(), q.to_owned())
        }
        _ => ("auto".to_owned(), first.to_owned()),
    };
    let user = match mode.as_str() {
        "uuid" => {
            if let Some(k) = AccessKey::first_where(AccessKey::uuid.eq(&query)).await? {
                User::find(k.user_id).await?
            } else {
                None
            }
        }
        "token" => {
            if let Some(k) = AccessKey::first_where(AccessKey::token.eq(&query)).await? {
                User::find(k.user_id).await?
            } else {
                None
            }
        }
        "email" => User::first_where(User::email.eq(query.to_ascii_lowercase())).await?,
        _ => {
            if let Ok(id) = query.parse::<u64>() {
                User::find(id).await?
            } else if let Some(u) = User::first_where(User::email.eq(query.to_ascii_lowercase())).await? {
                Some(u)
            } else if let Some(k) = AccessKey::first_where(AccessKey::uuid.eq(&query)).await? {
                User::find(k.user_id).await?
            } else if let Some(k) = AccessKey::first_where(AccessKey::token.eq(&query)).await? {
                User::find(k.user_id).await?
            } else {
                None
            }
        }
    };
    let Some(u) = user else {
        return Ok("کاربری با این مشخصات پیدا نشد.".into());
    };
    format_tg_user_detail(&u).await
}

async fn resolve_tg_user(target: &str) -> laravel::Result<Option<User>> {
    let t = target.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if let Ok(id) = t.parse::<u64>() {
        return User::find(id).await;
    }
    if let Some(u) = User::first_where(User::email.eq(t.to_ascii_lowercase())).await? {
        return Ok(Some(u));
    }
    if let Some(k) = AccessKey::first_where(AccessKey::uuid.eq(t)).await? {
        return User::find(k.user_id).await;
    }
    if let Some(k) = AccessKey::first_where(AccessKey::token.eq(t)).await? {
        return User::find(k.user_id).await;
    }
    Ok(None)
}

async fn tg_cmd_admin(admin_user_id: u64, rest: &str) -> laravel::Result<String> {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("stats").to_ascii_lowercase();
    let arg = parts.next().unwrap_or("");
    match sub.as_str() {
        "menu" | "help" => Ok(
            "دستورات /admin:\nstats | users | admins | search <q> | profile <user>\nban <user> | unban <user> | delete <user>\nmakeadmin <user> | removeadmin <user>\ntelegram <user> | uuid <user> | resetuuid <user> | token <user> | resettoken <user>\nهمچنین: /edit | /search | /backup".into(),
        ),
        "stats" => {
            let stats = stat_overview().await?;
            Ok(format!(
                "پنل مدیریت\nکل کاربران: {}\nسفارش‌های پرداخت‌شده: {}\nتیکت‌های باز: {}",
                stats["total_users"], stats["paid_orders"], stats["open_tickets"]
            ))
        }
        "users" => {
            let users = User::query().order_by(User::id.desc()).limit(20).get().await?;
            let lines: Vec<String> = users
                .into_iter()
                .map(|u| format!("#{} — {}", u.id, u.email))
                .collect();
            Ok(if lines.is_empty() {
                "کاربری ثبت نشده است.".into()
            } else {
                format!("آخرین کاربران:\n{}", lines.join("\n"))
            })
        }
        "admins" => {
            let admins = Administrator::query().get().await?;
            let mut lines = Vec::new();
            for a in admins {
                let email = User::find(a.user_id).await?.map(|u| u.email).unwrap_or_default();
                lines.push(format!("#{} — {email}", a.user_id));
            }
            Ok(format!("مدیران سیستم:\n{}", lines.join("\n")))
        }
        "search" => {
            let tail = parts.collect::<Vec<_>>().join(" ");
            let q = if tail.is_empty() {
                arg.to_owned()
            } else {
                format!("{arg} {tail}")
            };
            tg_cmd_search(&q).await
        }
        "profile" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            format_tg_user_detail(&u).await
        }
        "ban" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            if u.id == admin_user_id || Administrator::check(u.id).await? {
                return Ok("امکان مسدود کردن خودتان یا سایر مدیران وجود ندارد.".into());
            }
            let mut prof = auth_api::ensure_profile(u.id).await?;
            update!(prof { banned: true }).await?;
            auth_api::revoke_all_sessions(u.id).await?;
            Ok(format!("کاربر #{} ({}) مسدود شد.", u.id, u.email))
        }
        "unban" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            let mut prof = auth_api::ensure_profile(u.id).await?;
            update!(prof { banned: false }).await?;
            Ok(format!("رفع مسدودیت کاربر #{} ({}) انجام شد.", u.id, u.email))
        }
        "delete" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            if u.id == admin_user_id || Administrator::check(u.id).await? {
                return Ok("امکان حذف خودتان یا سایر مدیران وجود ندارد.".into());
            }
            drop_user(admin_user_id, u.id).await?;
            Ok(format!("کاربر #{} ({}) حذف شد.", u.id, u.email))
        }
        "makeadmin" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            if !Administrator::check(u.id).await? {
                create!(Administrator { user_id: u.id }).await?;
            }
            Ok(format!("کاربر #{} ({}) به مدیر ارتقا یافت.", u.id, u.email))
        }
        "removeadmin" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            if u.id == admin_user_id {
                return Ok("نمی‌توانید دسترسی مدیریت خودتان را حذف کنید.".into());
            }
            Administrator::query()
                .filter(Administrator::user_id.eq(u.id))
                .delete()
                .await?;
            Ok(format!("دسترسی مدیریت کاربر #{} ({}) حذف شد.", u.id, u.email))
        }
        "telegram" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            let prof = auth_api::ensure_profile(u.id).await?;
            Ok(format!(
                "تلگرام کاربر #{}: {}",
                u.id,
                prof.telegram_id.map(|t| t.to_string()).unwrap_or_else(|| "متصل نیست".into())
            ))
        }
        "uuid" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            let key = auth_api::ensure_access_key(u.id).await?;
            Ok(format!("UUID کاربر #{}: {}", u.id, key.uuid))
        }
        "resetuuid" | "resettoken" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            access::issue(u.id, true).await?;
            let key = auth_api::ensure_access_key(u.id).await?;
            Ok(format!(
                "اعتبارنامه کاربر #{} بازنشانی شد.\nUUID: {}\nToken: {}",
                u.id, key.uuid, key.token
            ))
        }
        "token" => {
            let Some(u) = resolve_tg_user(arg).await? else {
                return Ok("کاربر یافت نشد.".into());
            };
            let key = auth_api::ensure_access_key(u.id).await?;
            Ok(format!("Token کاربر #{}: {}", u.id, key.token))
        }
        _ => Ok("زیر‌دستور ناشناخته. /admin menu را ارسال کنید.".into()),
    }
}

/// Parse human time delta such as `30`, `30d`, `6m`, `2y`, `1y6m15d`, or `-30d` into seconds.
pub fn parse_time_delta_seconds(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    let (sign, s) = if let Some(r) = trimmed.strip_prefix('-') {
        (-1i64, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (1i64, r)
    } else {
        (1i64, trimmed.as_str())
    };
    if s.is_empty() {
        return None;
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<i64>().ok().map(|d| sign * d * 86_400);
    }
    let mut total_days = 0i64;
    let mut num = String::new();
    let mut matched = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else {
            let n = num.parse::<i64>().ok()?;
            num.clear();
            let mult = match ch {
                'd' => 1,
                'm' => 30,
                'y' => 365,
                _ => return None,
            };
            total_days += n * mult;
            matched = true;
        }
    }
    if !num.is_empty() || !matched {
        return None;
    }
    Some(sign * total_days * 86_400)
}

async fn filter_users_for_tg(filter: &str) -> laravel::Result<Vec<User>> {
    let f = filter.trim().to_ascii_lowercase();
    if f == "all" {
        return User::query().get().await;
    }
    let now = laravel::now().timestamp().as_second();
    if let Some(pid_s) = f.strip_prefix("plan:")
        && let Ok(pid) = pid_s.parse::<u64>()
    {
        let subs = Subscription::query()
            .filter(Subscription::plan_id.eq(pid))
            .get()
            .await?;
        let mut out = Vec::new();
        for s in subs {
            if let Some(u) = User::find(s.user_id).await? {
                out.push(u);
            }
        }
        return Ok(out);
    }
    if matches!(f.as_str(), "active" | "expired" | "banned") {
        let users = User::query().get().await?;
        let mut out = Vec::new();
        for u in users {
            match f.as_str() {
                "banned" => {
                    if let Some(p) = UserProfile::first_where(UserProfile::user_id.eq(u.id)).await?
                        && p.banned
                    {
                        out.push(u);
                    }
                }
                "active" => {
                    if let Some(s) = Subscription::first_where(Subscription::user_id.eq(u.id)).await?
                        && s.expires > now
                    {
                        out.push(u);
                    }
                }
                "expired" => {
                    if let Some(s) = Subscription::first_where(Subscription::user_id.eq(u.id)).await?
                        && s.expires > 0
                        && s.expires <= now
                    {
                        out.push(u);
                    }
                }
                _ => {}
            }
        }
        return Ok(out);
    }
    if let Some(u) = resolve_tg_user(&f).await? {
        return Ok(vec![u]);
    }
    // Unknown filter must return empty vector (never silently match all users)
    Ok(Vec::new())
}

async fn tg_cmd_edit(rest: &str) -> laravel::Result<String> {
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.is_empty() {
        return Ok(
            "استفاده:\n/edit count <all|active|expired|banned|plan:ID>\n/edit expire <target> <30d|-7d|1y2m>\n/edit traffic <target> <+GB|-GB|GB>\n/edit reset <target>\n/edit plan <target> <plan_id>\n/edit balance <target> <+amount|-amount>\n/edit device <target> <limit>\n/edit status <target> <ban|unban>".into(),
        );
    }
    let action = parts[0].to_ascii_lowercase();
    if action == "count" {
        let filter = parts.get(1).copied().unwrap_or("");
        let users = filter_users_for_tg(filter).await?;
        return Ok(format!("تعداد کاربران منطبق با «{filter}»: {}", users.len()));
    }
    let Some(target) = parts.get(1).copied() else {
        return Ok("هدف را مشخص کنید (شناسه، ایمیل، all، active، expired، banned، یا plan:ID).".into());
    };
    let users = filter_users_for_tg(target).await?;
    if users.is_empty() {
        return Ok(format!("هیچ کاربری برای فیلتر «{target}» یافت نشد."));
    }
    let val = parts.get(2).copied().unwrap_or("");
    let mut updated = 0usize;
    match action.as_str() {
        "expire" => {
            let Some(delta) = parse_time_delta_seconds(val) else {
                return Ok("فرمت زمان نامعتبر است. مثال: 30d یا -15d یا 1y6m".into());
            };
            let now = laravel::now().timestamp().as_second();
            for u in users {
                if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(u.id)).await? {
                    let base = sub.expires.max(now);
                    let next = (base + delta).max(now);
                    update!(sub { expires: next }).await?;
                    updated += 1;
                }
            }
            Ok(format!("تاریخ انقضای {updated} کاربر به‌روزرسانی شد."))
        }
        "traffic" => {
            let is_delta = val.starts_with('+') || val.starts_with('-');
            let Ok(gb) = val.parse::<i64>() else {
                return Ok("مقدار ترافیک (GB) نامعتبر است.".into());
            };
            let bytes = gb.saturating_mul(protocols::BYTES_PER_GB);
            for u in users {
                if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(u.id)).await? {
                    let next = if is_delta {
                        (sub.quota_bytes + bytes).max(0)
                    } else {
                        bytes.max(0)
                    };
                    update!(sub { quota_bytes: next }).await?;
                    updated += 1;
                }
            }
            Ok(format!("حجم ترافیک {updated} کاربر به‌روزرسانی شد."))
        }
        "reset" => {
            for u in users {
                if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(u.id)).await? {
                    update!(sub {
                        used_bytes: 0_i64,
                        uploaded: 0_i64,
                    })
                    .await?;
                    updated += 1;
                }
            }
            Ok(format!("مصرف {updated} کاربر صفر شد."))
        }
        "plan" => {
            let Ok(plan_id) = val.parse::<u64>() else {
                return Ok("شناسه پلن نامعتبر است.".into());
            };
            let Some(plan) = Plan::find(plan_id).await? else {
                return Ok("پلن یافت نشد.".into());
            };
            let now = laravel::now().timestamp().as_second();
            for u in users {
                if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(u.id)).await? {
                    update!(sub { plan_id: plan.id }).await?;
                } else {
                    create!(Subscription {
                        user_id: u.id,
                        plan_id: plan.id,
                        expires: now + (plan.months as i64 * 30 * 86_400),
                        quota_bytes: plan.quota_gib.saturating_mul(protocols::BYTES_PER_GB),
                        used_bytes: 0_i64,
                        uploaded: 0_i64,
                    })
                    .await?;
                }
                updated += 1;
            }
            Ok(format!("پلن {updated} کاربر به «{}» تغییر یافت.", plan.name))
        }
        "balance" => {
            let Ok(amount) = val.parse::<i64>() else {
                return Ok("مبلغ نامعتبر است.".into());
            };
            if amount == 0 {
                return Ok("مبلغ نباید صفر باشد.".into());
            }
            let reference = format!("tg-edit-{}", Uuid::new_v4().simple());
            for u in users {
                let _ = create!(Posting {
                    user_id: u.id,
                    amount,
                    reference: &reference,
                })
                .await?;
                updated += 1;
            }
            Ok(format!("موجودی کیف پول {updated} کاربر به مقدار {amount} تغییر یافت."))
        }
        "device" => {
            let Ok(limit) = val.parse::<i32>() else {
                return Ok("تعداد دستگاه نامعتبر است.".into());
            };
            for u in users {
                let mut prof = auth_api::ensure_profile(u.id).await?;
                update!(prof {
                    device_limit: limit.max(0),
                })
                .await?;
                updated += 1;
            }
            Ok(format!("محدودیت دستگاه {updated} کاربر روی {limit} تنظیم شد."))
        }
        "status" => {
            let ban = match val.to_ascii_lowercase().as_str() {
                "ban" | "1" | "true" => true,
                "unban" | "0" | "false" => false,
                _ => return Ok("وضعیت باید ban یا unban باشد.".into()),
            };
            for u in users {
                if ban && Administrator::check(u.id).await? {
                    continue;
                }
                let mut prof = auth_api::ensure_profile(u.id).await?;
                update!(prof { banned: ban }).await?;
                if ban {
                    auth_api::revoke_all_sessions(u.id).await?;
                }
                updated += 1;
            }
            Ok(format!(
                "وضعیت {updated} کاربر به «{}» تغییر یافت.",
                if ban { "مسدود" } else { "فعال" }
            ))
        }
        _ => Ok("عملیات /edit ناشناخته است.".into()),
    }
}

fn extract_ticket_id(text: &str) -> Option<u64> {
    let idx = text.find('#')?;
    let digits: String = text[idx + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub fn create_telegram_sso_signature(uid: u64, exp: i64) -> String {
    let secret = laravel::config()
        .app
        .key
        .as_ref()
        .map(|k| format!("{k:?}"))
        .unwrap_or_else(|| "irboard-tg-sso".into());
    let mac = auth_api::hmac_sha256(secret.as_bytes(), format!("{uid}:{exp}").as_bytes());
    BASE64_URL_SAFE_NO_PAD.encode(mac)
}

pub fn verify_telegram_sso_signature(uid: u64, exp: i64, sig: &str) -> bool {
    let now = laravel::now().timestamp().as_second();
    if exp < now {
        return false;
    }
    let expected = create_telegram_sso_signature(uid, exp);
    auth_api::constant_time_eq(expected.as_bytes(), sig.as_bytes())
}

// ── Reseller / Staff ───────────────────────────────────────────────────────

pub async fn reseller_dashboard(staff_id: u64) -> laravel::Result<Value> {
    let prof = auth_api::ensure_profile(staff_id).await?;
    let sub_profiles = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(staff_id as i64)))
        .get()
        .await?;
    let now = laravel::now().timestamp().as_second();
    let total_users = sub_profiles.len();
    let banned_users = sub_profiles.iter().filter(|p| p.banned).count();
    let mut active_users = 0usize;
    for sp in &sub_profiles {
        if let Some(sub) = Subscription::first_where(Subscription::user_id.eq(sp.user_id)).await?
            && sub.expires > now
            && sub.used_bytes < sub.quota_bytes
        {
            active_users += 1;
        }
    }
    let balance = billing::balance(staff_id).await?;
    Ok(json!({
        "total_users": total_users,
        "active_users": active_users,
        "banned_users": banned_users,
        "balance": balance,
        "commission_balance": prof.commission_balance,
        "discount": prof.discount,
    }))
}

pub async fn reseller_create_user(staff_id: u64, name: &str, email: &str, password: &str) -> laravel::Result<User> {
    let clean_email = email.trim().to_ascii_lowercase();
    if !clean_email.contains('@') || password.len() < 8 {
        return Err(laravel::abort_with(
            422,
            "ایمیل معتبر و رمز عبور حداقل ۸ نویسه لازم است.",
        ));
    }
    if User::first_where(User::email.eq(&clean_email)).await?.is_some() {
        return Err(laravel::abort_with(422, "این ایمیل قبلاً ثبت شده است."));
    }
    let display = if name.trim().is_empty() {
        clean_email.split('@').next().unwrap_or("کاربر")
    } else {
        name.trim()
    };
    let pw_hash = hash::make(password).await?;
    let user = create!(User {
        name: display,
        email: &clean_email,
        password: pw_hash,
    })
    .await?;
    let mut prof = auth_api::ensure_profile(user.id).await?;
    update!(prof {
        invite_user_id: Some(staff_id as i64)
    })
    .await?;
    auth_api::ensure_access_key(user.id).await?;
    Ok(user)
}

pub async fn reseller_assign_plan(
    staff_id: u64,
    target_user_id: u64,
    plan_id: u64,
    period: &str,
) -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    db::transaction(async |_| {
        let staff_prof = auth_api::ensure_profile(staff_id).await?;
        let target_prof = auth_api::ensure_profile(target_user_id).await?;
        if target_prof.invite_user_id != Some(staff_id as i64) && !Administrator::check(staff_id).await? {
            return Err(laravel::abort_with(403, "این کاربر زیرمجموعه شما نیست."));
        }
        let plan = Plan::find_or_fail(plan_id).await?;
        let plan_extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?;
        let orig_price = commerce::plan_period_price(&plan, plan_extra.as_ref(), period)
            .ok_or_else(|| laravel::abort_with(422, "دوره انتخابی برای این پلن موجود نیست."))?;
        let disc = staff_prof.discount.clamp(0, 100);
        let paid_price = ((orig_price as f64) * (100 - disc) as f64 / 100.0).round() as i64;
        let bal = billing::balance(staff_id).await?;
        if bal < paid_price {
            return Err(laravel::abort_with(422, "اعتبار کیف پول نماینده کافی نیست."));
        }
        if paid_price > 0 {
            let reference = format!("reseller:{staff_id}:{target_user_id}:{}", Uuid::new_v4().simple());
            create!(Posting {
                user_id: staff_id,
                amount: -paid_price,
                reference: &reference,
            })
            .await?;
        }
        let months = commerce::period_months(period).unwrap_or(plan.months);
        commerce::apply_plan_to_user(
            target_user_id,
            plan.id,
            period,
            plan.quota_gib * protocols::BYTES_PER_GB,
            months * 30,
            Some(months),
            now,
        )
        .await?;
        create!(ResellerLog {
            staff_id,
            user_id: target_user_id,
            plan_id: plan.id as i64,
            period,
            original_price: orig_price,
            paid_price,
            discount_percent: disc,
            action: "assign_plan",
            note: "",
        })
        .await?;
        Ok(json!({
            "user_id": target_user_id,
            "plan_id": plan.id,
            "original_price": orig_price,
            "paid_price": paid_price,
            "discount_percent": disc,
        }))
    })
    .await
}

// ── Iran Mirror Relay (drmobjay) ───────────────────────────────────────────

pub async fn build_mirror_snapshots() -> laravel::Result<usize> {
    let now = laravel::now().timestamp().as_second();
    let keys = AccessKey::query().get().await?;
    let mut built = 0;
    for key in keys {
        let Some(sub) = Subscription::first_where(Subscription::user_id.eq(key.user_id)).await? else {
            continue;
        };
        if !access::active(&sub) {
            continue;
        }
        let nodes = protocols::available_nodes_for_user(key.user_id, &sub).await?;
        let raw_lines: Vec<String> = nodes
            .iter()
            .filter_map(|n| protocols::build_uri_line(n, &key.uuid))
            .collect();
        let token_sha256 = crate::services::content::hex_sha256(key.token.as_bytes());
        let payload = json!({
            "user_id": key.user_id,
            "token_sha256": token_sha256,
            "plan_id": sub.plan_id,
            "expires": sub.expires,
            "quota_bytes": sub.quota_bytes,
            "used_bytes": sub.used_bytes,
            "uploaded": sub.uploaded,
            "general_base64": BASE64_STANDARD.encode(raw_lines.join("\n")),
            "node_count": nodes.len(),
        })
        .to_string();
        if let Some(mut existing) = MirrorExport::first_where(MirrorExport::user_id.eq(key.user_id)).await? {
            update!(existing {
                token_sha256: &token_sha256,
                payload_json: &payload,
                built_at: now,
            })
            .await?;
        } else {
            create!(MirrorExport {
                user_id: key.user_id,
                token_sha256: &token_sha256,
                payload_json: &payload,
                built_at: now,
            })
            .await?;
        }
        built += 1;
    }
    Ok(built)
}

pub async fn mirror_export_page(cursor: u64, size: usize) -> laravel::Result<Value> {
    let limit = size.clamp(1, 200);
    let rows = MirrorExport::query()
        .filter(MirrorExport::id.gt(cursor))
        .order_by(MirrorExport::id.asc())
        .limit((limit + 1) as u64)
        .get()
        .await?;
    let has_more = rows.len() > limit;
    let take_rows = &rows[..rows.len().min(limit)];
    let mut users = Vec::new();
    for r in take_rows {
        if let Ok(mut v) = serde_json::from_str::<Value>(&r.payload_json) {
            v["built_at"] = json!(r.built_at);
            users.push(v);
        }
    }
    let next = if has_more {
        take_rows.last().map(|r| r.id.to_string())
    } else {
        None
    };
    let all = MirrorExport::query().get().await?;
    let built_at_min = all.iter().map(|r| r.built_at).min().unwrap_or(0);
    Ok(json!({
        "users": users,
        "next": next,
        "built_at_min": built_at_min,
        "total": all.len(),
    }))
}

pub async fn mirror_music_files() -> laravel::Result<Value> {
    let rev = settings::get_or("music_rev", "1").await?;
    let tracks = MusicTrack::query().filter(MusicTrack::show.eq(true)).get().await?;
    let files: Vec<Value> = tracks
        .into_iter()
        .filter(|t| t.stream_url.as_deref().is_none_or(str::is_empty))
        .map(|t| {
            json!({
                "hash": t.hash,
                "format": t.format,
                "file": format!("{}.{}", t.hash, t.format),
                "size": t.size,
                "cover": t.cover,
            })
        })
        .collect();
    Ok(json!({ "rev": rev, "files": files }))
}

pub async fn mirror_app_files() -> laravel::Result<Value> {
    let apps = AppCatalogItem::query()
        .filter(AppCatalogItem::show.eq(true) & AppCatalogItem::external.eq(false))
        .get()
        .await?;
    let files: Vec<Value> = apps
        .into_iter()
        .map(|a| {
            json!({
                "slug": a.slug,
                "name": a.name,
                "version": a.version,
                "download_url": a.download_url,
                "icon": a.icon,
            })
        })
        .collect();
    Ok(json!({ "files": files }))
}

// ── Admin Analytics & Stats ────────────────────────────────────────────────

pub async fn stat_overview() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let today_start = now - now % 86400;
    let month_start = now - 30 * 86400;
    let last_month_start = now - 60 * 86400;
    let users = User::query().get().await?;
    let orders = Order::query().get().await?;
    let profiles = UserProfile::query().get().await?;
    let open_tickets = Ticket::query().filter(Ticket::closed.eq(false)).get().await?.len();
    let pending_cards = CardPayment::query()
        .filter(CardPayment::status.eq("claimed"))
        .get()
        .await?
        .len();
    let active_subs = Subscription::query()
        .filter(Subscription::expires.gt(now))
        .get()
        .await?
        .into_iter()
        .filter(|s| s.used_bytes < s.quota_bytes)
        .count();
    let online_count: i64 = match db::default_connection() {
        Ok(conn) => conn
            .query("SELECT COUNT(DISTINCT user_id) FROM node_alive_users WHERE updated_at >= datetime('now', '-5 minutes')")
            .scalar::<i64>()
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        Err(_) => 0,
    };

    let mut paid_orders = 0i64;
    let mut month_income = 0i64;
    let mut last_month_income = 0i64;
    let mut day_income = 0i64;
    for o in &orders {
        if o.status == "paid" {
            paid_orders += 1;
            let ts = o.updated_at.as_second();
            if ts >= month_start {
                month_income += o.amount;
            } else if ts >= last_month_start {
                last_month_income += o.amount;
            }
            if ts >= today_start {
                day_income += o.amount;
            }
        }
    }
    let month_new_users = users.iter().filter(|u| u.created_at.as_second() >= month_start).count();
    let day_new_users = users.iter().filter(|u| u.created_at.as_second() >= today_start).count();
    let commission_pending_total: i64 = profiles.iter().map(|p| p.commission_balance).sum();
    Ok(json!({
        "total_users": users.len(),
        "active_subscriptions": active_subs,
        "online_user": online_count,
        "day_register_total": day_new_users,
        "month_register_total": month_new_users,
        "month_income": month_income,
        "last_month_income": last_month_income,
        "day_income": day_income,
        "commission_pending_total": commission_pending_total,
        "commission_month_payout": 0,
        "commission_last_month_payout": 0,
        "paid_orders": paid_orders,
        "ticket_pending_total": open_tickets,
        "open_tickets": open_tickets,
        "pending_card_payments": pending_cards,
    }))
}

pub async fn stat_server_rank(day: i64) -> laravel::Result<Vec<Value>> {
    stat_server_rank_since(day).await
}

pub async fn stat_server_rank_since(since_day: i64) -> laravel::Result<Vec<Value>> {
    let rows = StatServer::query().filter(StatServer::day.ge(since_day)).get().await?;
    let nodes: BTreeMap<u64, Node> = Node::query().get().await?.into_iter().map(|n| (n.id, n)).collect();
    let mut agg: BTreeMap<u64, (String, i64, i64)> = BTreeMap::new();
    for r in rows {
        let entry = agg.entry(r.node_id).or_insert_with(|| (r.protocol.clone(), 0, 0));
        entry.1 += r.uploaded;
        entry.2 += r.downloaded;
    }
    let mut list: Vec<Value> = agg
        .into_iter()
        .map(|(nid, (proto, u, d))| {
            let name = nodes.get(&nid).map(|n| n.name.clone()).unwrap_or_default();
            let total = u + d;
            let total_gb = ((total as f64) / 1_073_741_824.0 * 100.0).round() / 100.0;
            json!({
                "server_id": nid,
                "server_name": name,
                "name": name,
                "server_type": proto,
                "u": u,
                "d": d,
                "total": total_gb,
                "total_bytes": total,
                "total_gb": total_gb,
            })
        })
        .collect();
    list.sort_by(|a, b| b["total_bytes"].as_i64().cmp(&a["total_bytes"].as_i64()));
    list.truncate(15);
    Ok(list)
}

/// 31-day order & revenue series compatible with PHP `StatController::getOrder`.
pub async fn stat_order_series() -> laravel::Result<Vec<Value>> {
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    let start = today - 30 * 86400;
    let orders = Order::query().get().await?;
    let mut buckets: BTreeMap<i64, (i64, i64, i64)> = BTreeMap::new();
    for i in 0..=30 {
        buckets.insert(start + i * 86400, (0, 0, 0));
    }
    for o in orders {
        let ts = o.created_at.as_second();
        if ts >= start {
            let day = ts - ts % 86400;
            let entry = buckets.entry(day).or_insert((0, 0, 0));
            entry.0 += 1;
            if o.status == "paid" {
                entry.1 += 1;
                entry.2 += o.amount;
            }
        }
    }
    let mut out = Vec::new();
    for (day, (_orders, paid, income)) in buckets {
        let z = day.div_euclid(86_400) + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let mm_dd = format!("{m:02}-{d:02}");
        out.push(json!({ "type": "收款金额", "date": mm_dd, "value": income, "day": day }));
        out.push(json!({ "type": "收款笔数", "date": mm_dd, "value": paid, "day": day }));
    }
    Ok(out)
}

pub async fn stat_user_rank(since_day: i64) -> laravel::Result<Vec<Value>> {
    let rows = TrafficLog::query().filter(TrafficLog::day.ge(since_day)).get().await?;
    let mut totals: BTreeMap<u64, (i64, i64)> = BTreeMap::new();
    for r in rows {
        let entry = totals.entry(r.user_id).or_insert((0, 0));
        entry.0 += r.uploaded;
        entry.1 += r.downloaded;
    }
    let users: BTreeMap<u64, String> = User::query()
        .get()
        .await?
        .into_iter()
        .map(|u| (u.id, u.email))
        .collect();
    let mut list: Vec<Value> = totals
        .into_iter()
        .map(|(uid, (u, d))| {
            let email = users.get(&uid).cloned().unwrap_or_default();
            let total = u + d;
            let total_gb = ((total as f64) / 1_073_741_824.0 * 100.0).round() / 100.0;
            json!({
                "user_id": uid,
                "email": email,
                "name": email,
                "u": u,
                "d": d,
                "total": total_gb,
                "total_bytes": total,
                "total_gb": total_gb,
            })
        })
        .collect();
    list.sort_by(|a, b| b["total_bytes"].as_i64().cmp(&a["total_bytes"].as_i64()));
    list.truncate(15);
    Ok(list)
}

pub async fn aggregate_daily_stats(day: i64) -> laravel::Result<DailyStat> {
    let next_day = day + 86400;
    let orders = Order::query().get().await?;
    let mut order_count = 0i64;
    let mut order_total = 0i64;
    let mut paid_count = 0i64;
    let mut paid_total = 0i64;
    for o in orders {
        let ts = o.created_at.as_second();
        if ts >= day && ts < next_day {
            order_count += 1;
            order_total += o.amount;
            if o.status == "paid" {
                paid_count += 1;
                paid_total += o.amount;
            }
        }
    }
    let register_count = User::query()
        .get()
        .await?
        .into_iter()
        .filter(|u| {
            let ts = u.created_at.as_second();
            ts >= day && ts < next_day
        })
        .count() as i64;
    let transfer_used_total: i64 = TrafficLog::query()
        .filter(TrafficLog::day.eq(day))
        .get()
        .await?
        .into_iter()
        .map(|t| t.uploaded + t.downloaded)
        .sum();
    if let Some(mut existing) = DailyStat::first_where(DailyStat::day.eq(day)).await? {
        update!(existing {
            order_count,
            order_total,
            paid_count,
            paid_total,
            register_count,
            transfer_used_total,
        })
        .await?;
        Ok(existing)
    } else {
        create!(DailyStat {
            day,
            order_count,
            order_total,
            commission_count: 0_i64,
            commission_total: 0_i64,
            paid_count,
            paid_total,
            register_count,
            invite_count: 0_i64,
            transfer_used_total,
        })
        .await
    }
}

// ── MariaDB Legacy Export -> SQLite Atomic Importer ────────────────────────

pub async fn import_legacy_json(data: &Value, dry_run: bool) -> laravel::Result<Value> {
    let plans_in = data.get("plans").and_then(Value::as_array).cloned().unwrap_or_default();
    let users_in = data.get("users").and_then(Value::as_array).cloned().unwrap_or_default();
    let nodes_in = data.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    let settings_in = data
        .get("settings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "plans": plans_in.len(),
            "users": users_in.len(),
            "nodes": nodes_in.len(),
            "settings": settings_in.len(),
        }));
    }

    db::transaction(async |_| {
        settings::save_bulk(&settings_in).await?;
        let mut plan_id_map: BTreeMap<u64, u64> = BTreeMap::new();
        let mut imported_plans = 0usize;
        for p in &plans_in {
            let legacy_id = p.get("id").and_then(Value::as_u64).unwrap_or(0);
            let name = p.get("name").and_then(Value::as_str).unwrap_or("پلن مهاجرتی");
            let quota_gib = p.get("transfer_enable").and_then(Value::as_i64).unwrap_or(50).max(1);
            let price = p
                .get("month_price")
                .or_else(|| p.get("price"))
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            let show = p
                .get("show")
                .map(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(1) != 0))
                .unwrap_or(true);
            let created = create!(Plan {
                name,
                quota_gib,
                months: 1_i32,
                price,
                enabled: show,
            })
            .await?;
            create!(PlanExtra {
                plan_id: created.id,
                group_id: p.get("group_id").and_then(Value::as_i64),
                content: p.get("content").and_then(Value::as_str).unwrap_or(""),
                sort: p.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                capacity_limit: p.get("capacity_limit").and_then(Value::as_i64).map(|v| v as i32),
                speed_limit: p.get("speed_limit").and_then(Value::as_i64).map(|v| v as i32),
                device_limit: p.get("device_limit").and_then(Value::as_i64).map(|v| v as i32),
                reset_traffic_method: p.get("reset_traffic_method").and_then(Value::as_i64).map(|v| v as i32),
                renew: true,
                show,
                carry_over_days: false,
                month_price: p.get("month_price").and_then(Value::as_i64),
                quarter_price: p.get("quarter_price").and_then(Value::as_i64),
                half_year_price: p.get("half_year_price").and_then(Value::as_i64),
                year_price: p.get("year_price").and_then(Value::as_i64),
                two_year_price: p.get("two_year_price").and_then(Value::as_i64),
                three_year_price: p.get("three_year_price").and_then(Value::as_i64),
                onetime_price: p.get("onetime_price").and_then(Value::as_i64),
                reset_price: p.get("reset_price").and_then(Value::as_i64),
                usd_prices_json: "{}",
                last_exchange_rate: 0_i64,
                custom_key: None::<String>,
            })
            .await?;
            if legacy_id > 0 {
                plan_id_map.insert(legacy_id, created.id);
            }
            imported_plans += 1;
        }

        let mut imported_users = 0usize;
        for u in &users_in {
            let Some(email) = u
                .get("email")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
            else {
                continue;
            };
            if email.is_empty() || User::first_where(User::email.eq(&email)).await?.is_some() {
                continue;
            }
            let name = u
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| email.split('@').next().unwrap_or("کاربر"));
            let pw_raw = u.get("password").and_then(Value::as_str).unwrap_or("");
            let pw_hash = if pw_raw.starts_with("$2y$") || pw_raw.starts_with("$2a$") || pw_raw.starts_with("$2b$") {
                laravel::hash::PasswordHash::from(pw_raw)
            } else {
                hash::make(if pw_raw.is_empty() { "ChangeMe123!" } else { pw_raw }).await?
            };
            let user = create!(User {
                name,
                email: &email,
                password: pw_hash,
            })
            .await?;
            let is_admin = u.get("is_admin").and_then(Value::as_i64).unwrap_or(0) != 0;
            if is_admin {
                create!(Administrator { user_id: user.id }).await?;
            }
            let mut prof = auth_api::ensure_profile(user.id).await?;
            update!(prof {
                banned: u.get("banned").and_then(Value::as_i64).unwrap_or(0) != 0,
                is_staff: u.get("is_staff").and_then(Value::as_i64).unwrap_or(0) != 0,
                discount: u.get("discount").and_then(Value::as_i64).unwrap_or(0) as i32,
                commission_balance: u.get("commission_balance").and_then(Value::as_i64).unwrap_or(0),
                telegram_id: u.get("telegram_id").and_then(Value::as_i64),
                loyalty_points: u.get("loyalty_points").and_then(Value::as_i64).unwrap_or(0),
            })
            .await?;
            let balance = u.get("balance").and_then(Value::as_i64).unwrap_or(0);
            if balance > 0 {
                let reference = format!("migration:balance:{}", user.id);
                create!(Posting {
                    user_id: user.id,
                    amount: balance,
                    reference: &reference,
                })
                .await?;
            }
            if let (Some(token), Some(uuid)) = (
                u.get("token").and_then(Value::as_str).filter(|s| !s.is_empty()),
                u.get("uuid").and_then(Value::as_str).filter(|s| !s.is_empty()),
            ) {
                create!(AccessKey {
                    user_id: user.id,
                    token,
                    uuid,
                })
                .await?;
            } else {
                access::issue(user.id, false).await?;
            }
            if let Some(legacy_pid) = u.get("plan_id").and_then(Value::as_u64)
                && let Some(&mapped_pid) = plan_id_map.get(&legacy_pid)
            {
                let transfer = u.get("transfer_enable").and_then(Value::as_i64).unwrap_or(0);
                let up = u.get("u").and_then(Value::as_i64).unwrap_or(0);
                let down = u.get("d").and_then(Value::as_i64).unwrap_or(0);
                let expires = u.get("expired_at").and_then(Value::as_i64).unwrap_or(0);
                if transfer > 0 && expires > 0 {
                    create!(Subscription {
                        user_id: user.id,
                        plan_id: mapped_pid,
                        expires,
                        quota_bytes: transfer,
                        used_bytes: up + down,
                        uploaded: up,
                    })
                    .await?;
                }
            }
            imported_users += 1;
        }

        let mut imported_nodes = 0usize;
        for n in &nodes_in {
            let proto = n
                .get("type")
                .or_else(|| n.get("protocol"))
                .and_then(Value::as_str)
                .unwrap_or("vless");
            if protocols::save_node(proto, n).await.is_ok() {
                imported_nodes += 1;
            }
        }

        let mut imported_groups = 0usize;
        if let Some(arr) = data.get("groups").and_then(Value::as_array) {
            for g in arr {
                let name = g.get("name").and_then(Value::as_str).unwrap_or("گروه");
                let price_per_gb = g.get("price_per_gb").and_then(Value::as_i64).unwrap_or(0).max(0);
                let addon_enabled = g
                    .get("addon_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(price_per_gb > 0);
                let note = g.get("addon_note").and_then(Value::as_str).unwrap_or("");
                create!(ServerGroup {
                    name,
                    addon_enabled,
                    price_per_gb,
                    addon_note: note,
                })
                .await?;
                imported_groups += 1;
            }
        }

        let mut imported_routes = 0usize;
        if let Some(arr) = data.get("routes").and_then(Value::as_array) {
            for r in arr {
                let remarks = r.get("remarks").and_then(Value::as_str).unwrap_or("قانون");
                let match_rules = r
                    .get("match")
                    .map(|v| v.as_str().map(ToOwned::to_owned).unwrap_or_else(|| v.to_string()))
                    .unwrap_or_else(|| "[]".into());
                let action = r.get("action").and_then(Value::as_str).unwrap_or("block");
                let action_value = r.get("action_value").and_then(Value::as_str);
                create!(ServerRoute {
                    remarks,
                    match_rules: &match_rules,
                    action,
                    action_value,
                })
                .await?;
                imported_routes += 1;
            }
        }

        let mut imported_coupons = 0usize;
        if let Some(arr) = data.get("coupons").and_then(Value::as_array) {
            let now = laravel::now().timestamp().as_second();
            for c in arr {
                let Some(code) = c.get("code").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if Coupon::first_where(Coupon::code.eq(code)).await?.is_some() {
                    continue;
                }
                create!(Coupon {
                    code,
                    name: c.get("name").and_then(Value::as_str).unwrap_or("کوپن"),
                    coupon_type: c.get("type").and_then(Value::as_i64).unwrap_or(2) as i32,
                    value: c.get("value").and_then(Value::as_i64).unwrap_or(10),
                    show: c.get("show").and_then(Value::as_bool).unwrap_or(true),
                    limit_use: c.get("limit_use").and_then(Value::as_i64).map(|v| v as i32),
                    limit_use_with_user: c.get("limit_use_with_user").and_then(Value::as_i64).map(|v| v as i32),
                    limit_plan_ids: "[]",
                    limit_period: "[]",
                    owner_user_id: None::<i64>,
                    is_gift: c.get("is_gift").and_then(Value::as_bool).unwrap_or(false),
                    gift_plan_id: None::<i64>,
                    gift_period: None::<String>,
                    gift_custom_snapshot: None::<String>,
                    used_count: c.get("used_count").and_then(Value::as_i64).unwrap_or(0) as i32,
                    started_at: c.get("started_at").and_then(Value::as_i64).unwrap_or(now - 60),
                    ended_at: c.get("ended_at").and_then(Value::as_i64).unwrap_or(now + 90 * 86400),
                })
                .await?;
                imported_coupons += 1;
            }
        }

        let mut imported_giftcards = 0usize;
        if let Some(arr) = data.get("giftcards").and_then(Value::as_array) {
            let now = laravel::now().timestamp().as_second();
            for g in arr {
                let Some(code) = g.get("code").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if Giftcard::first_where(Giftcard::code.eq(code)).await?.is_some() {
                    continue;
                }
                create!(Giftcard {
                    code,
                    name: g.get("name").and_then(Value::as_str).unwrap_or("کارت هدیه"),
                    card_type: g.get("type").and_then(Value::as_i64).unwrap_or(1) as i32,
                    value: g.get("value").and_then(Value::as_i64).unwrap_or(10000),
                    plan_id: g.get("plan_id").and_then(Value::as_i64),
                    limit_use: g.get("limit_use").and_then(Value::as_i64).unwrap_or(1) as i32,
                    used_count: g.get("used_count").and_then(Value::as_i64).unwrap_or(0) as i32,
                    started_at: g.get("started_at").and_then(Value::as_i64).unwrap_or(now - 60),
                    ended_at: g.get("ended_at").and_then(Value::as_i64).unwrap_or(now + 90 * 86400),
                })
                .await?;
                imported_giftcards += 1;
            }
        }

        let mut imported_notices = 0usize;
        if let Some(arr) = data.get("notices").and_then(Value::as_array) {
            for n in arr {
                create!(Notice {
                    title: n.get("title").and_then(Value::as_str).unwrap_or("اطلاعیه"),
                    content: n.get("content").and_then(Value::as_str).unwrap_or(""),
                    img_url: n.get("img_url").and_then(Value::as_str),
                    tags: "[]",
                    show: n.get("show").and_then(Value::as_bool).unwrap_or(true),
                    target_email: n.get("target_email").and_then(Value::as_str),
                })
                .await?;
                imported_notices += 1;
            }
        }

        let mut imported_knowledge = 0usize;
        if let Some(arr) = data.get("knowledge").and_then(Value::as_array) {
            for k in arr {
                create!(KnowledgeArticle {
                    language: k.get("language").and_then(Value::as_str).unwrap_or("fa-IR"),
                    category: k.get("category").and_then(Value::as_str).unwrap_or("عمومی"),
                    title: k.get("title").and_then(Value::as_str).unwrap_or("راهنما"),
                    body: k.get("body").and_then(Value::as_str).unwrap_or(""),
                    sort: k.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                    show: k.get("show").and_then(Value::as_bool).unwrap_or(true),
                })
                .await?;
                imported_knowledge += 1;
            }
        }

        let mut imported_products = 0usize;
        if let Some(arr) = data.get("products").and_then(Value::as_array) {
            for p in arr {
                let fields = p.get("fields").map(ToString::to_string).unwrap_or_else(|| "[]".into());
                create!(Product {
                    name: p.get("name").and_then(Value::as_str).unwrap_or("محصول"),
                    category: p.get("category").and_then(Value::as_str).unwrap_or("دیجیتال"),
                    description: p.get("description").and_then(Value::as_str).unwrap_or(""),
                    icon: p.get("icon").and_then(Value::as_str),
                    price: p.get("price").and_then(Value::as_i64).unwrap_or(0).max(0),
                    delivery_mode: p.get("delivery_mode").and_then(Value::as_str).unwrap_or("stock"),
                    fields_json: &fields,
                    unlimited_sealed: None::<String>,
                    show: p.get("show").and_then(Value::as_bool).unwrap_or(true),
                    sort: p.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                })
                .await?;
                imported_products += 1;
            }
        }

        let mut imported_apps = 0usize;
        if let Some(arr) = data.get("apps").and_then(Value::as_array) {
            for a in arr {
                let slug = a
                    .get("slug")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("app-{}", Uuid::new_v4().simple()));
                if AppCatalogItem::first_where(AppCatalogItem::slug.eq(&slug))
                    .await?
                    .is_some()
                {
                    continue;
                }
                let platforms = a
                    .get("platforms")
                    .map(ToString::to_string)
                    .unwrap_or_else(|| r#"["android"]"#.into());
                let size_str = a
                    .get("size")
                    .map(|v| v.as_str().map(ToOwned::to_owned).unwrap_or_else(|| v.to_string()))
                    .unwrap_or_default();
                create!(AppCatalogItem {
                    category: a.get("category").and_then(Value::as_str).unwrap_or("general"),
                    category_title: a.get("category_title").and_then(Value::as_str).unwrap_or("برنامه‌ها"),
                    slug: &slug,
                    name: a.get("name").and_then(Value::as_str).unwrap_or("App"),
                    description: a.get("description").and_then(Value::as_str).unwrap_or(""),
                    icon: a.get("icon").and_then(Value::as_str),
                    download_url: a.get("download_url").and_then(Value::as_str).unwrap_or(""),
                    urls_json: "{}",
                    version: a.get("version").and_then(Value::as_str).unwrap_or(""),
                    size: &size_str,
                    platforms_json: &platforms,
                    external: true,
                    show: a.get("show").and_then(Value::as_bool).unwrap_or(true),
                    sort: a.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                })
                .await?;
                imported_apps += 1;
            }
        }

        if let Some(arr) = data.get("banners").and_then(Value::as_array) {
            for b in arr {
                let _ = create!(AppBanner {
                    title: b.get("title").and_then(Value::as_str).unwrap_or(""),
                    image_url: b.get("image_url").and_then(Value::as_str).unwrap_or(""),
                    link_url: b.get("link_url").and_then(Value::as_str),
                    show: b.get("show").and_then(Value::as_bool).unwrap_or(true),
                    sort: b.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                })
                .await;
            }
        }

        if let Some(arr) = data.get("music_sections").and_then(Value::as_array) {
            for s in arr {
                let _ = create!(MusicSection {
                    name: s.get("name").and_then(Value::as_str).unwrap_or("بخش"),
                    icon: s.get("icon").and_then(Value::as_str).unwrap_or(""),
                    image: s.get("image").and_then(Value::as_str),
                    color: s.get("color").and_then(Value::as_str),
                    sort: s.get("sort").and_then(Value::as_i64).unwrap_or(0) as i32,
                    show: s.get("show").and_then(Value::as_bool).unwrap_or(true),
                })
                .await;
            }
        }

        let mut imported_tracks = 0usize;
        if let Some(arr) = data.get("music_tracks").and_then(Value::as_array) {
            for t in arr {
                let hash = t
                    .get("hash")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| access::hash(&Uuid::new_v4().to_string())[..32].to_owned());
                if MusicTrack::first_where(MusicTrack::hash.eq(&hash)).await?.is_some() {
                    continue;
                }
                create!(MusicTrack {
                    title: t.get("title").and_then(Value::as_str).unwrap_or("قطعه"),
                    artist: t.get("artist").and_then(Value::as_str).unwrap_or(""),
                    album: t.get("album").and_then(Value::as_str).unwrap_or(""),
                    hash: &hash,
                    format: t.get("format").and_then(Value::as_str).unwrap_or("mp3"),
                    size: t.get("size").and_then(Value::as_i64).unwrap_or(0),
                    duration: t.get("duration").and_then(Value::as_i64).unwrap_or(0) as i32,
                    cover: t.get("cover").and_then(Value::as_str),
                    color: t.get("color").and_then(Value::as_str),
                    stream_url: t.get("stream_url").and_then(Value::as_str),
                    lyrics: t.get("lyrics").and_then(Value::as_str),
                    play_count: t
                        .get("play_count")
                        .or_else(|| t.get("plays"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    download_count: t
                        .get("download_count")
                        .or_else(|| t.get("downloads"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    like_count: t
                        .get("like_count")
                        .or_else(|| t.get("likes"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    show: t.get("show").and_then(Value::as_bool).unwrap_or(true),
                })
                .await?;
                imported_tracks += 1;
            }
        }

        if let Some(arr) = data.get("bot_channels").and_then(Value::as_array) {
            for ch in arr {
                let _ = create!(BotChannel {
                    chat_id: ch.get("chat_id").and_then(Value::as_str).unwrap_or(""),
                    title: ch.get("title").and_then(Value::as_str).unwrap_or("کانال"),
                    invite_link: ch.get("invite_link").and_then(Value::as_str).unwrap_or(""),
                    enabled: ch.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
                .await;
            }
        }

        Ok(json!({
            "dry_run": false,
            "plans": imported_plans,
            "users": imported_users,
            "nodes": imported_nodes,
            "groups": imported_groups,
            "routes": imported_routes,
            "coupons": imported_coupons,
            "giftcards": imported_giftcards,
            "notices": imported_notices,
            "knowledge": imported_knowledge,
            "products": imported_products,
            "apps": imported_apps,
            "music_tracks": imported_tracks,
            "settings": settings_in.len(),
        }))
    })
    .await
}

// ── Maintenance Cron Jobs: Server Health, Ticket Auto-Close, Music Clean, Backup

/// Check enabled nodes for stale heartbeats (>5m) and alert admins on Telegram with 30m dedupe.
pub async fn check_servers_health() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let offline_threshold = settings::get_i64("server_offline_seconds", 300).await?.max(60);
    let nodes = Node::query().filter(Node::enabled.eq(true)).get().await?;
    let mut offline_names = Vec::new();
    let mut alerted = 0usize;
    for n in &nodes {
        if n.seen > 0 && now - n.seen > offline_threshold {
            offline_names.push(format!("{} ({}:{})", n.name, n.host, n.port));
            let key = format!("node_offline_alert:{}", n.id);
            if laravel::cache::get::<i32>(&key).await.ok().flatten().is_none() {
                let mins = (now - n.seen) / 60;
                let msg = format!(
                    "⚠️ هشدار نود آفلاین:\nنود «{}» ({}:{}) حدود {} دقیقه است گزارش وضعیت ارسال نکرده است.",
                    n.name, n.host, n.port, mins
                );
                let _ = notify_admins_telegram(&msg).await;
                let _ = laravel::cache::put(&key, &1_i32, 30.minutes()).await;
                alerted += 1;
            }
        }
    }
    Ok(json!({
        "checked": nodes.len(),
        "offline": offline_names.len(),
        "alerted": alerted,
        "offline_nodes": offline_names,
    }))
}

/// Automatically close open support tickets inactive for more than `ticket_auto_close_hours` (default 72h).
pub async fn auto_close_stale_tickets() -> laravel::Result<usize> {
    let hours = settings::get_i64("ticket_auto_close_hours", 72).await?;
    if hours <= 0 {
        return Ok(0);
    }
    let cutoff = laravel::now().timestamp().as_second() - hours * 3600;
    let open_tickets = Ticket::query().filter(Ticket::closed.eq(false)).get().await?;
    let mut closed = 0usize;
    for mut t in open_tickets {
        let last_msg = TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(t.id))
            .order_by(TicketMessage::id.desc())
            .first()
            .await?;
        let last_ts = last_msg
            .map(|m| m.created_at.as_second())
            .unwrap_or_else(|| t.updated_at.as_second());
        if last_ts < cutoff {
            update!(t { closed: true }).await?;
            closed += 1;
        }
    }
    Ok(closed)
}

/// Prune unfinished chunked music upload sessions older than 24 hours and delete their temporary storage files.
pub async fn clean_orphan_music() -> laravel::Result<Value> {
    let cutoff = laravel::now().timestamp().as_second() - 24 * 3600;
    let uploads = MusicUpload::query().get().await?;
    let mut removed_uploads = 0usize;
    for u in uploads {
        if u.created_at.as_second() < cutoff {
            if !u.temp_path.is_empty() {
                let _ = storage::delete(&u.temp_path).await;
            }
            let _ = u.delete().await;
            removed_uploads += 1;
        }
    }
    Ok(json!({ "removed_uploads": removed_uploads }))
}

/// Export a portable JSON snapshot backup to `storage/app/private/backups/` and notify admins on Telegram.
pub async fn send_scheduled_backup() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let backup = json!({
        "exported_at": now,
        "settings": settings::all_map().await?,
        "plans": Plan::query().get().await?,
        "plan_extras": PlanExtra::query().get().await?,
        "groups": ServerGroup::query().get().await?,
        "routes": ServerRoute::query().get().await?,
        "nodes": Node::query().get().await?,
        "users": User::query().get().await?,
        "user_profiles": UserProfile::query().get().await?,
        "subscriptions": Subscription::query().get().await?,
        "coupons": Coupon::query().get().await?,
        "giftcards": Giftcard::query().get().await?,
        "notices": Notice::query().get().await?,
        "knowledge": KnowledgeArticle::query().get().await?,
        "products": Product::query().get().await?,
        "apps": AppCatalogItem::query().get().await?,
        "banners": AppBanner::query().get().await?,
        "music_sections": MusicSection::query().get().await?,
        "music_tracks": MusicTrack::query().get().await?,
        "bot_channels": BotChannel::query().get().await?,
    });
    let serialized = serde_json::to_vec(&backup).unwrap_or_default();
    let path = format!("backups/irboard-backup-{now}.json");
    storage::put(&path, serialized.as_slice()).await?;
    let size = serialized.len();
    tracing::info!(target: "irboard::system", path = %path, bytes = size, "backup snapshot exported");
    let msg = format!(
        "✅ پشتیبان‌گیری خودکار ایربورد انجام شد.\nمسیر: {path}\nحجم: {} کیلوبایت",
        (size / 1024).max(1)
    );
    let notified = notify_admins_telegram(&msg).await.unwrap_or(0);
    Ok(json!({ "path": path, "bytes": size, "admins_notified": notified }))
}

/// Foreign-key safe deletion of a user and all dependent records (refuses self-delete or last admin).
pub async fn drop_user(admin_id: u64, target_id: u64) -> laravel::Result<()> {
    if admin_id == target_id {
        return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را حذف کنید."));
    }
    let _user = User::find_or_fail(target_id).await?;
    if Administrator::check(target_id).await? {
        let admin_count = Administrator::query().get().await?.len();
        if admin_count <= 1 {
            return Err(laravel::abort_with(422, "نمی‌توانید آخرین مدیر سیستم را حذف کنید."));
        }
    }
    db::transaction(async |_| {
        let order_ids: Vec<u64> = Order::query()
            .filter(Order::user_id.eq(target_id))
            .get()
            .await?
            .into_iter()
            .map(|o| o.id)
            .collect();
        for oid in &order_ids {
            let _ = db::query!("DELETE FROM order_extras WHERE order_id = {oid}")
                .statement()
                .await;
            let _ = db::query!("DELETE FROM payment_tracks WHERE order_id = {oid}")
                .statement()
                .await;
            let _ = db::query!("DELETE FROM card_payments WHERE order_id = {oid}")
                .statement()
                .await;
            let _ = db::query!("DELETE FROM product_deliveries WHERE order_id = {oid}")
                .statement()
                .await;
        }
        let ticket_ids: Vec<u64> = Ticket::query()
            .filter(Ticket::user_id.eq(target_id))
            .get()
            .await?
            .into_iter()
            .map(|t| t.id)
            .collect();
        for tid in &ticket_ids {
            let _ = db::query!("DELETE FROM ticket_messages WHERE ticket_id = {tid}")
                .statement()
                .await;
        }
        let _ = db::query!("DELETE FROM ticket_messages WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM tickets WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM api_sessions WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM quick_login_tokens WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM access_keys WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM subscriptions WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM user_profiles WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM user_groups WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM user_group_usages WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM user_networks WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM invite_codes WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM loyalty_logs WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM reserved_plans WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM coupon_usages WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM giftcard_usages WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM music_downloads WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM music_likes WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM product_deliveries WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM card_payments WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM orders WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM postings WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM traffic_logs WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM node_alive_users WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM administrators WHERE user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM commission_logs WHERE user_id = {target_id} OR invite_user_id = {target_id}")
            .statement()
            .await;
        let _ = db::query!("DELETE FROM reseller_logs WHERE staff_id = {target_id} OR user_id = {target_id}")
            .statement()
            .await;
        User::query().filter(User::id.eq(target_id)).delete().await?;
        Ok(())
    })
    .await?;
    tracing::warn!(target: "irboard::security", admin_id, target_id, "user permanently deleted");
    Ok(())
}

/// Find (and optionally delete when `apply` is true) non-admin users whose subscription expired
/// more than `days` ago.
pub async fn clear_inactive_users(days: i64, apply: bool) -> laravel::Result<Value> {
    let window = days.max(1);
    let cutoff = laravel::now().timestamp().as_second() - window * 86_400;
    let admins: std::collections::BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let subs = Subscription::query()
        .filter(Subscription::expires.gt(0_i64) & Subscription::expires.lt(cutoff))
        .get()
        .await?;
    let mut eligible = Vec::new();
    for s in subs {
        if admins.contains(&s.user_id) {
            continue;
        }
        eligible.push(s.user_id);
    }
    let mut deleted = 0usize;
    if apply {
        for uid in &eligible {
            if drop_user(0, *uid).await.is_ok() {
                deleted += 1;
            }
        }
    }
    Ok(json!({
        "days": window,
        "apply": apply,
        "eligible": eligible.len(),
        "deleted": deleted,
    }))
}

/// Reset a user's traffic counters and/or access token/UUID.
pub async fn reset_user_account(email: &str, reset_traffic: bool, reset_secret: bool) -> laravel::Result<Value> {
    let normalized = email.trim().to_ascii_lowercase();
    let user = User::first_where(User::email.eq(&normalized))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "کاربر یافت نشد."))?;
    let mut traffic_reset = false;
    let mut secret_reset = false;
    if reset_traffic && let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(user.id)).await? {
        update!(sub {
            used_bytes: 0_i64,
            uploaded: 0_i64,
        })
        .await?;
        traffic_reset = true;
    }
    if reset_secret {
        access::issue(user.id, true).await?;
        secret_reset = true;
    }
    Ok(json!({
        "user_id": user.id,
        "email": user.email,
        "traffic_reset": traffic_reset,
        "secret_reset": secret_reset,
    }))
}

/// Summarize auto-renewal health across opted-in users.
pub async fn renewal_health_report() -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let profiles = UserProfile::query()
        .filter(UserProfile::auto_renewal.eq(true) & UserProfile::banned.eq(false))
        .get()
        .await?;
    let mut due_soon = 0usize;
    let mut low_balance = 0usize;
    for prof in &profiles {
        let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? else {
            continue;
        };
        let low_quota = sub.quota_bytes - sub.used_bytes < 200 * 1_048_576;
        let near_expiry = sub.expires <= now + 86_400 && sub.expires >= now - 7 * 86_400;
        if low_quota || near_expiry {
            due_soon += 1;
            if let Some(plan) = Plan::find(sub.plan_id).await?
                && billing::balance(prof.user_id).await? < plan.price
            {
                low_balance += 1;
            }
        }
    }
    Ok(json!({
        "opted_in": profiles.len(),
        "due_soon": due_soon,
        "insufficient_balance": low_balance,
        "healthy": low_balance == 0,
    }))
}

/// Snapshot current per-user active device counts into `stat_user_devices` for today (UTC).
pub async fn sample_user_devices() -> laravel::Result<Value> {
    use crate::models::StatUserDevice;
    let now = laravel::now().timestamp().as_second();
    let day = now - now.rem_euclid(86_400);
    let profiles = UserProfile::query()
        .filter(UserProfile::device_count.gt(0_i32))
        .get()
        .await?;
    let mut sampled = 0usize;
    for prof in profiles {
        let count = prof.device_count.max(0);
        if let Some(mut row) = StatUserDevice::query()
            .filter(StatUserDevice::user_id.eq(prof.user_id) & StatUserDevice::day.eq(day))
            .first()
            .await?
        {
            let next_peak = row.peak.max(count);
            let next_samples = row.samples.saturating_add(1);
            let next_total = row.total_count.saturating_add(i64::from(count));
            update!(row {
                peak: next_peak,
                samples: next_samples,
                total_count: next_total,
            })
            .await?;
        } else {
            create!(StatUserDevice {
                user_id: prof.user_id,
                day,
                peak: count,
                samples: 1_i32,
                total_count: i64::from(count),
            })
            .await?;
        }
        sampled += 1;
    }
    Ok(json!({
        "day": day,
        "sampled_users": sampled,
    }))
}
