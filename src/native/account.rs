use super::*;

pub(super) fn password<'a>(p: &'a V, key: &str) -> Result<&'a str> {
    field(p, key).and_then(|s| {
        if (8..=72).contains(&s.len()) && !s.contains('\0') {
            Ok(s)
        } else {
            Err(Error(422, "رمز باید بین ۸ و ۷۲ بایت باشد"))
        }
    })
}
pub(super) fn authenticate(db: &Db, path: &str, p: &V, register: bool) -> Result<V> {
    let email = field(p, "email")?.trim().to_ascii_lowercase();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(INVALID);
    };
    if local.is_empty()
        || !domain.contains('.')
        || domain.contains('@')
        || email.len() > 254
        || email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>".contains(c))
    {
        return Err(INVALID);
    }
    let pass = password(p, "password")?;
    if path.ends_with("/register") || path == "admin/user/generate" {
        if !register {
            return Err(Error(403, "ثبت‌نام غیرفعال است"));
        }
        db.execute(
            "INSERT INTO users(email,password,uuid,token) VALUES(?,?,?,?)",
            params![
                email,
                bcrypt::hash(pass, 12).map_err(|_| INTERNAL)?,
                Uuid::new_v4().to_string(),
                token()
            ],
        )?;
    }
    if path == "admin/user/generate" {
        return Ok(data(json!(db.last_insert_rowid())));
    }
    if path.ends_with("/register")
        && let Some(code) = p["invite_code"]
            .as_str()
            .map(str::trim)
            .filter(|c| !c.is_empty())
    {
        rewards::attach(db, db.last_insert_rowid(), code)?;
    }
    let record = db
        .query_row(
            "SELECT id,password,token,banned FROM users WHERE email=?",
            [&email],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?;
    let invalid = Error(403, "ایمیل یا رمز عبور صحیح نیست");
    let Some((id, hash, sub, banned)) = record else {
        let _ = bcrypt::hash(pass, 12);
        return Err(invalid);
    };
    if (path.ends_with("/login") && !bcrypt::verify(pass, &hash).unwrap_or(false)) || banned {
        return Err(invalid);
    }
    let key = token();
    db.execute(
        "UPDATE users SET last_login_at=unixepoch() WHERE id=?",
        [id],
    )?;
    db.execute("DELETE FROM sessions WHERE expires<=unixepoch()", [])?;
    db.execute(
        "INSERT INTO sessions(id,user_id,digest,expires) VALUES(?,?,?,unixepoch()+2592000)",
        params![token(), id, digest(&key)],
    )?;
    Ok(data(json!({"auth_data":key,"token":sub,"is_admin":false})))
}
const TRAFFIC: &str = "SELECT user_id,u,d,record_at,1 server_rate FROM traffic WHERE user_id=?1 AND record_at>=CASE WHEN ?2>0 THEN unixepoch('now','start of day')-86400*?2 ELSE unixepoch('now','start of month') END ORDER BY record_at DESC";
const PROFILE: &str = "SELECT email,uuid,balance,created_at,last_login_at,expired_at,plan_id,transfer_enable,banned,remind_traffic,remind_expire,0 is_staff,0 commission_balance,0 auto_renewal,0 reserved_count,NULL device_limit,(SELECT chat_id FROM telegram_links WHERE user_id=users.id) telegram_id FROM users WHERE id=?";
const COUNTS: &str = "SELECT (SELECT count(*) FROM orders WHERE status=0 AND user_id=?1),(SELECT count(*) FROM tickets WHERE status=0 AND user_id=?1),(SELECT count(*) FROM referrals WHERE referrer=?1)";
const SESSIONS: &str = "SELECT id session_id,created_at login_at,expires,digest=? current FROM sessions WHERE user_id=? AND expires>unixepoch()";

pub(super) fn handle(db: &Db, id: i64, route: &str, p: &V, auth: &str) -> Result<V> {
    let value = match route {
        "wallet/options" => json!(
            [100000, 500000, 1000000, 2000000, 5000000, 10000000]
                .into_iter()
                .map(|amount| json!({"amount":amount,"bonus":0,"total":amount}))
                .collect::<Vec<_>>()
        ),
        "wallet/history" => rows(
            db,
            "SELECT trade_no,total_amount AS amount,status,created_at,paid_at FROM orders WHERE user_id=? AND period='deposit' AND status IN (2,3) ORDER BY id DESC LIMIT 20",
            [id],
        )?,
        "stat/getTrafficLog" => {
            let days = number(p, "days").unwrap_or(0).clamp(0, 90);
            rows(db, TRAFFIC, [id, days])?
        }
        "info" => one(db, PROFILE, [id])?,
        "checkLogin" => json!({"is_login":true,"is_staff":false}),
        "comm/config" => {
            json!({"currency":"IRR","currency_symbol":"﷼","is_telegram":0,"withdraw_close":1,"withdraw_methods":[]})
        }
        "getStat" => db.query_row(COUNTS, [id], |r| {
            Ok(json!([
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?
            ]))
        })?,
        "getActiveSession" => rows(db, SESSIONS, params![digest(auth), id])?,
        "removeActiveSession" => json!(
            db.execute(
                "DELETE FROM sessions WHERE user_id=? AND id=?",
                params![id, field(p, "session_id")?]
            )? == 1
        ),
        "logout" => json!(db.execute("DELETE FROM sessions WHERE digest=?", [digest(auth)])? == 1),
        "changePassword" => {
            let old: String =
                db.query_row("SELECT password FROM users WHERE id=?", [id], |r| r.get(0))?;
            if !bcrypt::verify(password(p, "old_password")?, &old).unwrap_or(false) {
                return Err(DENIED);
            }
            let hash = bcrypt::hash(password(p, "new_password")?, 12).map_err(|_| INTERNAL)?;
            db.execute("UPDATE users SET password=? WHERE id=?", params![hash, id])?;
            db.execute("DELETE FROM sessions WHERE user_id=?", [id])?;
            telegram::revoke(db, id)?;
            json!(true)
        }
        "update" => {
            for key in ["remind_expire", "remind_traffic"] {
                if p.get(key).is_some() {
                    let n = number(p, key)?;
                    if !matches!(n, 0 | 1) {
                        return Err(INVALID);
                    }
                    db.execute(&format!("UPDATE users SET {key}=? WHERE id=?"), [n, id])?;
                }
            }
            json!(true)
        }
        _ => return Err(MISSING),
    };
    Ok(data(value))
}
