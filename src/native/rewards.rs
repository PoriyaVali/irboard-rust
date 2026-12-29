use super::*;

fn optional(p: &V, k: &str) -> Result<Option<i64>> {
    if p[k].is_null() || p[k] == "" {
        Ok(None)
    } else {
        Ok(Some(number(p, k)?))
    }
}

pub(super) fn admin(db: &Db, route: &str, p: &V) -> Result<V> {
    let v = match route {
        "giftcard/fetch" => rows(db, "SELECT * FROM gift_cards ORDER BY id DESC", [])?,
        "giftcard/drop" => json!(
            db.execute(
                "UPDATE gift_cards SET remaining=0 WHERE id=?",
                [number(p, "id")?]
            )? == 1
        ),
        "giftcard/generate" => {
            let kind = number(p, "type")?;
            let amount = number(p, "value")?;
            let max = match kind {
                1 => 1_000_000_000_000,
                2 | 5 => 36500,
                3 => 1000000,
                4 => 0,
                _ => return Err(INVALID),
            };
            let count = optional(p, "limit_use")?.unwrap_or(1);
            let plan = optional(p, "plan_id")?;
            if plan.is_some_and(|v| v <= 0) {
                return Err(INVALID);
            }
            let start = optional(p, "started_at")?;
            let end = optional(p, "ended_at")?;
            if !(1..=1000000).contains(&count)
                || amount < 0
                || amount > max
                || (kind < 4 && amount == 0)
                || (kind == 5) != plan.is_some()
                || matches!((start,end),(Some(a),Some(b)) if a>=b)
            {
                return Err(INVALID);
            }
            let code = token();
            db.execute("INSERT INTO gift_cards(code,type,value,plan_id,remaining,starts,ends) VALUES(?,?,?,?,?,?,?)",params![code,kind,amount,plan,count,start,end])?;
            json!({"code":code,"id":db.last_insert_rowid()})
        }
        "invite/rate" => {
            db.execute(
                "UPDATE referral_settings SET rate=? WHERE id=1",
                [number(p, "rate")?],
            )?;
            json!(true)
        }
        "invite/fetch" => rows(
            db,
            "SELECT i.id,i.code,u.email,(SELECT count(*) FROM referrals r WHERE r.invite_id=i.id) AS registrations,(SELECT rate FROM referral_settings) AS rate FROM invites i JOIN users u ON u.id=i.user_id ORDER BY i.id DESC",
            [],
        )?,
        _ => return Err(MISSING),
    };
    Ok(data(v))
}

pub(super) fn redeem(db: &Db, uid: i64, p: &V) -> Result<V> {
    let card = one(
        db,
        "SELECT id,type,value,plan_id FROM gift_cards WHERE code=? AND remaining>0 AND (starts IS NULL OR starts<=unixepoch()) AND (ends IS NULL OR ends>unixepoch())",
        [field(p, "giftcard")?.trim()],
    )?;
    let id = number(&card, "id")?;
    let amount = number(&card, "value")?;
    let kind = number(&card, "type")?;
    db.execute(
        "INSERT INTO gift_uses(card_id,user_id) VALUES(?,?)",
        [id, uid],
    )?;
    let n=match kind{
 1=>{
 db.execute("INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",params![uid,amount,format!("gift:{id}:{uid}")])?;
 db.execute("UPDATE users SET balance=balance+? WHERE id=?",[amount,uid])?
 },
 2=>db.execute("UPDATE users SET expired_at=max(expired_at,unixepoch())+?*86400 WHERE id=? AND expired_at IS NOT NULL AND plan_id IS NOT NULL",[amount,uid])?,
 3=>db.execute("UPDATE users SET transfer_enable=transfer_enable+?*1073741824 WHERE id=? AND plan_id IS NOT NULL",[amount,uid])?,
 4=>db.execute("UPDATE users SET u=0,d=0 WHERE id=? AND plan_id IS NOT NULL",[uid])?,
 5=>db.execute("UPDATE users SET plan_id=?1,transfer_enable=(SELECT transfer_enable*1073741824 FROM plans WHERE id=?1),u=0,d=0,
 expired_at=CASE WHEN ?2=0 THEN 253402300799 ELSE unixepoch()+?2*86400 END WHERE id=?3 AND (plan_id IS NULL OR expired_at<=unixepoch())",[number(&card,"plan_id")?,amount,uid])?,
 _=>return Err(INVALID)
 };
    if n != 1 {
        return Err(Error(409, "این هدیه با اشتراک فعلی سازگار نیست"));
    }
    db.execute(
        "UPDATE gift_cards SET remaining=remaining-1 WHERE id=?",
        [id],
    )?;
    Ok(json!({"data":true,"type":kind,"value":amount}))
}

pub(super) fn attach(db: &Db, uid: i64, code: &str) -> Result<()> {
    if db.execute("INSERT INTO referrals(user_id,referrer,invite_id) SELECT ?,i.user_id,i.id FROM invites i JOIN users u ON u.id=i.user_id WHERE i.code=? AND u.banned=0",params![uid,code])?!=1{return Err(Error(422,"کد دعوت معتبر نیست"))}
    Ok(())
}
pub(super) fn commission(db: &Db, uid: i64, trade: &str, price: i64) -> Result<()> {
    let referral:Option<(i64,i64)>=db.query_row("SELECT r.referrer,s.rate FROM referrals r JOIN users u ON u.id=r.referrer CROSS JOIN referral_settings s WHERE r.user_id=? AND u.banned=0 AND s.rate>0",[uid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((recipient, rate)) = referral {
        let reward = price.checked_mul(rate).ok_or(INVALID)? / 100;
        if reward > 0 {
            db.execute(
                "INSERT INTO commissions(trade_no,user_id,order_amount,get_amount) VALUES(?,?,?,?)",
                params![trade, recipient, price, reward],
            )?;
            db.execute(
                "UPDATE users SET balance=balance+? WHERE id=?",
                [reward, recipient],
            )?;
            db.execute(
                "INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",
                params![recipient, reward, format!("invite:{trade}")],
            )?;
        }
    }
    Ok(())
}
pub(super) fn invite(db: &Db, uid: i64, route: &str, p: &V) -> Result<V> {
    match route {
        "invite/save" => {
            if db.execute("INSERT INTO invites(user_id,code) SELECT ?1,?2 WHERE (SELECT count(*) FROM invites WHERE user_id=?1)<5",params![uid,&token()[..12]])?!=1{return Err(Error(409,"حداکثر پنج کد دعوت مجاز است"))}
            Ok(data(json!(true)))
        }
        "invite/fetch" => {
            let codes = rows(
                db,
                "SELECT id,code,created_at,0 AS status FROM invites WHERE user_id=?",
                [uid],
            )?;
            let stat=db.query_row("SELECT (SELECT count(*) FROM referrals WHERE referrer=?1),coalesce(sum(get_amount),0),(SELECT rate FROM referral_settings) FROM commissions WHERE user_id=?1",[uid],|r|Ok(json!([r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,0,r.get::<_,i64>(2)?,0])))?;
            Ok(data(json!({"stat":stat,"codes":codes})))
        }
        "invite/details" => {
            let size = number(p, "page_size").unwrap_or(10).clamp(10, 100);
            let offset = (number(p, "current").unwrap_or(1).clamp(1, 1000000) - 1) * size;
            let list = rows(
                db,
                "SELECT id,trade_no,order_amount,get_amount,created_at FROM commissions WHERE user_id=? ORDER BY id DESC LIMIT ? OFFSET ?",
                [uid, size, offset],
            )?;
            let total: i64 = db.query_row(
                "SELECT count(*) FROM commissions WHERE user_id=?",
                [uid],
                |r| r.get(0),
            )?;
            Ok(json!({"data":list,"total":total}))
        }
        _ => Err(MISSING),
    }
}
