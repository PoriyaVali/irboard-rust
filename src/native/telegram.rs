// The webhook answers Telegram's request inline. No outbound Bot API calls.
use super::*;
use aws_lc_rs::hmac;

fn settings() -> Option<(String, String)> {
    let name = env::var("IRBOARD_TELEGRAM_USERNAME").ok()?;
    let secret = env::var("IRBOARD_TELEGRAM_SECRET").ok()?;
    if !(5..=32).contains(&name.len())
        || !name.to_ascii_lowercase().ends_with("bot")
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        || !(32..=256).contains(&secret.len())
        || !secret
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    Some((name, secret))
}
pub(super) fn user(db: &Db, id: i64, path: &str) -> Result<V> {
    if path == "unbindTelegram" {
        revoke(db, id)?;
        return Ok(data(json!(true)));
    }
    let (name, _) = settings().ok_or(MISSING)?;
    if path == "telegram/getBotInfo" {
        return Ok(data(json!({"username":name})));
    }
    let code = token();
    db.execute("INSERT OR REPLACE INTO telegram_challenges(user_id,digest,expires) VALUES(?,?,unixepoch()+300)",params![id,digest(&code)])?;
    Ok(data(
        json!({"url":format!("https://t.me/{name}?start={code}")}),
    ))
}
pub(super) fn revoke(db: &Db, uid: i64) -> Result<()> {
    db.execute("DELETE FROM telegram_challenges WHERE user_id=?", [uid])?;
    db.execute("DELETE FROM telegram_links WHERE user_id=?", [uid])?;
    Ok(())
}
fn reply(id: i64, text: &str) -> V {
    json!({"method":"sendMessage","chat_id":id,"text":text.chars().take(3500).collect::<String>(),"protect_content":true})
}
fn ok() -> V {
    json!({"ok":true})
}
pub(super) fn webhook(db: &Db, h: &HeaderMap, p: &V) -> Result<V> {
    let (_, secret) = settings().ok_or(DENIED)?;
    let received = h
        .get("x-telegram-bot-api-secret-token")
        .ok_or(DENIED)?
        .as_bytes();
    let verifier = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&verifier, secret.as_bytes());
    hmac::verify(&verifier, received, tag.as_ref()).map_err(|_| DENIED)?;
    let m = &p["message"];
    if m["chat"]["type"] != "private"
        || m["from"]["is_bot"] != false
        || m["text"].as_str().is_none()
    {
        return Ok(ok());
    }
    let chat = number(&m["chat"], "id")?;
    if chat <= 0 || number(&m["from"], "id")? != chat {
        return Ok(ok());
    }
    let update = number(p, "update_id")?;
    db.execute(
        "DELETE FROM telegram_updates WHERE received<unixepoch()-172800",
        [],
    )?;
    if db.execute(
        "INSERT OR IGNORE INTO telegram_updates(update_id) VALUES(?)",
        [update],
    )? == 0
    {
        return Ok(ok());
    }
    let text = field(m, "text")?.trim();
    let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
    if cmd == "/start" && !arg.is_empty() {
        let uid: Option<i64> = db
            .query_row(
                "SELECT c.user_id FROM telegram_challenges c JOIN users u ON u.id=c.user_id
 WHERE c.digest=? AND c.expires>unixepoch() AND u.banned=0",
                [digest(arg.trim())],
                |r| r.get(0),
            )
            .optional()?;
        let Some(uid) = uid else {
            return Ok(reply(chat, "پیوند معتبر نیست یا منقضی شده است."));
        };
        db.execute("DELETE FROM telegram_challenges WHERE user_id=?", [uid])?;
        if db.execute(
            "INSERT OR IGNORE INTO telegram_links(user_id,chat_id) VALUES(?,?)",
            [uid, chat],
        )? == 0
        {
            return Ok(reply(chat, "ابتدا اتصال قبلی را از پنل قطع کنید."));
        }
        return Ok(reply(chat, "حساب متصل شد. برای راهنما /help را بفرستید."));
    }
    let user:Option<i64>=db.query_row("SELECT user_id FROM telegram_links JOIN users ON users.id=user_id WHERE chat_id=? AND banned=0",[chat],|r|r.get(0)).optional()?;
    let Some(uid) = user else {
        return Ok(reply(
            chat,
            "برای اتصال از بخش تلگرام فروشگاه، پیوند یک‌بارمصرف بگیرید.",
        ));
    };
    let answer=match cmd{
 "/wallet"=>format!("اعتبار حساب {} ریال",db.query_row("SELECT balance FROM users WHERE id=?",[uid],|r|r.get::<_,i64>(0))?),
 "/traffic"|"/account"|"/services"=>db.query_row("SELECT coalesce(p.name,'بدون پلن'),u.u+u.d,u.transfer_enable,coalesce(date(u.expired_at,'unixepoch'),'-') FROM users u LEFT JOIN plans p ON u.plan_id=p.id WHERE u.id=?",[uid],|r|Ok(format!("{}\nمصرف {:.2} از {:.2} گیگابایت\nانقضا {}",r.get::<_,String>(0)?,r.get::<_,i64>(1)? as f64/1073741824.,r.get::<_,i64>(2)? as f64/1073741824.,r.get::<_,String>(3)?)))?,
 "/orders"|"/plans"=>{
 let sql=if cmd=="/orders"{"SELECT coalesce(g.name,p.name),o.total_amount,CASE o.status WHEN 3 THEN 'پرداخت شد' WHEN 2 THEN 'لغو شد' ELSE 'در انتظار' END FROM orders o JOIN plans p ON p.id=o.plan_id LEFT JOIN purchases x ON o.trade_no=x.trade_no LEFT JOIN products g ON x.product_id=g.id WHERE o.user_id=? ORDER BY o.id DESC LIMIT 10"}else{"SELECT name,month_price,'ماهانه' FROM plans WHERE enabled=1 AND ?>0 ORDER BY id LIMIT 20"};
 let mut stmt=db.prepare(sql)?;
 let list=stmt.query_map([uid],|r|Ok(format!("{} · {} ریال · {}",r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
 if list.is_empty(){"موردی ثبت نشده است.".into()}else{list.join("\n")}
 },
 "/support" if !arg.trim().is_empty()=>{
 support::handle(db,uid,"ticket/save",&json!({"subject":"پشتیبانی تلگرام","message":arg,"level":1}))?;
 "تیکت شما ثبت شد.".into()
 },
 "/unbind"=>{revoke(db,uid)?;"اتصال قطع شد.".into()},
 _=>"/account وضعیت اشتراک\n/traffic مصرف\n/wallet اعتبار\n/plans پلن‌ها\n/orders سفارش‌ها\n/support متن پیام\n/unbind قطع اتصال".into()
 };
    Ok(reply(chat, &answer))
}
