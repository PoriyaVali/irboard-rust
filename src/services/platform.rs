use crate::models::{
    AccessKey, Administrator, AppCatalogItem, CardPayment, DailyStat, MirrorExport, MusicTrack, Node, Order, Plan,
    PlanExtra, Posting, ResellerLog, StatServer, Subscription, TelegramLinkCode, Ticket, TicketMessage, TrafficLog,
    User, UserProfile,
};
use crate::services::{access, auth_api, billing, commerce, protocols, settings};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use laravel::{
    db, hash,
    http::client,
    model::{create, update},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

// ── Telegram Bot & SSO ─────────────────────────────────────────────────────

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
        let reply = handle_telegram_callback(from_id, data).await?;
        let _ = send_telegram_message(chat_id, &reply, None).await;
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

    let reply = match cmd.as_str() {
        "/start" if arg.starts_with("bind_") => bind_telegram_code(from_id, arg.trim_start_matches("bind_")).await?,
        "/bind" => bind_telegram_code(from_id, arg).await?,
        "/unbind" => {
            if let Some(mut prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                update!(prof {
                    telegram_id: None::<i64>
                })
                .await?;
                "اتصال تلگرام از حساب شما حذف شد.".into()
            } else {
                "حسابی به این تلگرام متصل نیست.".into()
            }
        }
        "/start" | "/menu" => {
            "به ربات ایربورد خوش آمدید.\nدستورات: /bind <کد> | /traffic | /plans | /getlatesturl | /ticket موضوع|پیام | /unbind".into()
        }
        "/plans" => {
            let plans = Plan::query()
                .filter(Plan::enabled.eq(true))
                .order_by(Plan::price.asc())
                .get()
                .await?;
            if plans.is_empty() {
                "فعلاً پلن فعالی ثبت نشده است.".into()
            } else {
                plans
                    .into_iter()
                    .map(|p| format!("• {} — {} گیگابایت / {} ماه — {} ریال", p.name, p.quota_gib, p.months, p.price))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "/traffic" | "/services" | "/account" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let bal = billing::balance(prof.user_id).await?;
                if let Some(sub) = Subscription::first_where(Subscription::user_id.eq(prof.user_id)).await? {
                    let used_gb = sub.used_bytes as f64 / protocols::BYTES_PER_GB as f64;
                    let total_gb = sub.quota_bytes as f64 / protocols::BYTES_PER_GB as f64;
                    format!("مصرف: {used_gb:.2} از {total_gb:.2} GiB\nاعتبار کیف پول: {bal} ریال\nامتیاز وفاداری: {}", prof.loyalty_points)
                } else {
                    format!("اشتراک فعالی ندارید.\nاعتبار کیف پول: {bal} ریال")
                }
            } else {
                "ابتدا حساب خود را با دستور /bind <کد> متصل کنید.".into()
            }
        }
        "/getlatesturl" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let key = auth_api::ensure_access_key(prof.user_id).await?;
                let base = settings::get_or("app_url", &laravel::config().app.url).await?;
                format!("{}/api/v1/client/subscribe?token={}", base.trim_end_matches('/'), key.token)
            } else {
                "ابتدا حساب خود را متصل کنید.".into()
            }
        }
        "/ticket" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await? {
                let (subject, body) = rest.split_once('|').unwrap_or(("پشتیبانی تلگرام", rest.as_str()));
                if body.trim().is_empty() {
                    "قالب صحیح: /ticket موضوع | متن پیام".into()
                } else if Ticket::query()
                    .filter(Ticket::user_id.eq(prof.user_id) & Ticket::closed.eq(false))
                    .first()
                    .await?
                    .is_some()
                {
                    "شما یک تیکت باز دارید.".into()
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
                    format!("تیکت #{} ثبت شد.", t.id)
                }
            } else {
                "ابتدا حساب خود را متصل کنید.".into()
            }
        }
        "/admin" | "/search" => {
            if let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
                && Administrator::check(prof.user_id).await?
            {
                if cmd == "/search" && !arg.is_empty() {
                    if let Some(u) = User::first_where(User::email.eq(arg.to_ascii_lowercase())).await? {
                        let bal = billing::balance(u.id).await?;
                        format!("کاربر #{}: {} | اعتبار: {bal}", u.id, u.email)
                    } else {
                        "کاربری با این ایمیل پیدا نشد.".into()
                    }
                } else {
                    let stats = stat_overview().await?;
                    format!(
                        "پنل مدیریت\nکل کاربران: {}\nسفارش‌های پرداخت‌شده: {}\nتیکت‌های باز: {}",
                        stats["total_users"], stats["paid_orders"], stats["open_tickets"]
                    )
                }
            } else {
                "این دستور مخصوص مدیران است.".into()
            }
        }
        _ => "دستور شناخته نشد. /menu را بفرستید.".into(),
    };

    let _ = send_telegram_message(chat_id, &reply, None).await;
    Ok(json!({ "ok": true, "reply": reply }))
}

async fn handle_telegram_callback(from_id: i64, data: &str) -> laravel::Result<String> {
    if let Some(id_s) = data.strip_prefix("card_verify_full_")
        && let Ok(cid) = id_s.parse::<u64>()
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(prof.user_id).await?
    {
        commerce::card_verify_full(prof.user_id, cid).await?;
        return Ok(format!("پرداخت کارت‌به‌کارت #{cid} تأیید کامل شد."));
    }
    if let Some(id_s) = data.strip_prefix("card_reject_")
        && let Ok(cid) = id_s.parse::<u64>()
        && let Some(prof) = UserProfile::first_where(UserProfile::telegram_id.eq(Some(from_id))).await?
        && Administrator::check(prof.user_id).await?
    {
        commerce::card_reject(prof.user_id, cid, "رد شده توسط مدیر از تلگرام").await?;
        return Ok(format!("پرداخت کارت‌به‌کارت #{cid} رد شد."));
    }
    Ok("عملیات پردازش شد.".into())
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
    let users = User::query().get().await?;
    let orders = Order::query().get().await?;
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

    let mut paid_orders = 0i64;
    let mut month_income = 0i64;
    let mut day_income = 0i64;
    for o in &orders {
        if o.status == "paid" {
            paid_orders += 1;
            let ts = o.updated_at.as_second();
            if ts >= month_start {
                month_income += o.amount;
            }
            if ts >= today_start {
                day_income += o.amount;
            }
        }
    }
    let month_new_users = users.iter().filter(|u| u.created_at.as_second() >= month_start).count();
    Ok(json!({
        "total_users": users.len(),
        "active_subscriptions": active_subs,
        "month_register_total": month_new_users,
        "month_income": month_income,
        "day_income": day_income,
        "paid_orders": paid_orders,
        "ticket_pending_total": open_tickets,
        "open_tickets": open_tickets,
        "pending_card_payments": pending_cards,
    }))
}

pub async fn stat_server_rank(day: i64) -> laravel::Result<Vec<Value>> {
    let rows = StatServer::query().filter(StatServer::day.eq(day)).get().await?;
    let nodes: BTreeMap<u64, Node> = Node::query().get().await?.into_iter().map(|n| (n.id, n)).collect();
    let mut list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let name = nodes.get(&r.node_id).map(|n| n.name.clone()).unwrap_or_default();
            json!({
                "server_id": r.node_id,
                "server_name": name,
                "server_type": r.protocol,
                "u": r.uploaded,
                "d": r.downloaded,
                "total": r.uploaded + r.downloaded,
            })
        })
        .collect();
    list.sort_by(|a, b| b["total"].as_i64().cmp(&a["total"].as_i64()));
    list.truncate(15);
    Ok(list)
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
            json!({
                "user_id": uid,
                "email": users.get(&uid).cloned().unwrap_or_default(),
                "u": u,
                "d": d,
                "total": u + d,
            })
        })
        .collect();
    list.sort_by(|a, b| b["total"].as_i64().cmp(&a["total"].as_i64()));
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

        Ok(json!({
            "dry_run": false,
            "plans": imported_plans,
            "users": imported_users,
            "nodes": imported_nodes,
            "settings": settings_in.len(),
        }))
    })
    .await
}
