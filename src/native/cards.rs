use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn destination() -> Option<(String, String)> {
    let n = env::var("IRBOARD_CARD_NUMBER").ok()?;
    let holder = env::var("IRBOARD_CARD_HOLDER").ok()?;
    (n.len() == 16 && n.bytes().all(|b| b.is_ascii_digit()) && !holder.trim().is_empty())
        .then_some((n, holder))
}
pub(super) fn methods(zibal: bool) -> V {
    let mut list = vec![json!({"id":1,"name":"اعتبار حساب","payment":"Balance"})];
    if zibal {
        list.push(json!({"id":2,"name":"زیبال","payment":"ZibalPayment"}))
    }
    if destination().is_some() {
        list.push(json!({"id":3,"name":"کارت به کارت","payment":"Card2Card"}))
    }
    data(json!(list))
}
fn receipt(p: &V) -> Result<Option<String>> {
    let Some(s) = p["receipt"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let (prefix, encoded) = s.split_once(',').ok_or(INVALID)?;
    let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(INVALID);
    }
    match prefix {
        "data:image/png;base64" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {}
        "data:image/jpeg;base64" if bytes.starts_with(&[255, 216, 255]) => {}
        _ => return Err(INVALID),
    }
    Ok(Some(s.into()))
}
fn expire(db: &Db) -> Result<()> {
    db.execute("UPDATE card_claims SET status='expired' WHERE status='pending' AND expires_at<=unixepoch()",[])?;
    Ok(())
}
pub(super) fn user(db: &Db, uid: i64, path: &str, p: &V) -> Result<V> {
    expire(db)?;
    let trade = field(p, "trade_no")?;
    let order = one(
        db,
        "SELECT status,total_amount FROM orders WHERE user_id=? AND trade_no=?",
        params![uid, trade],
    )?;
    if path == "order/checkout" {
        if order["status"] != 0 || destination().is_none() {
            return Err(INVALID);
        }
        let amount = number(&order, "total_amount")?;
        if amount <= 0 {
            return Err(INVALID);
        }
        db.execute("INSERT INTO card_claims(trade_no,expected_amount) SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM card_claims WHERE trade_no=?1 AND status IN ('pending','claimed'))",params![trade,amount])?;
    }
    let mut claim=one(db,"SELECT id,id payment_id,trade_no,expected_amount amount,status,expires_at,
 max(0,expires_at-unixepoch()) remaining_seconds,claimed_at,tracking_number,reject_reason,receipt IS NOT NULL has_receipt
 FROM card_claims WHERE trade_no=? ORDER BY id DESC LIMIT 1",[trade])?;
    let id = number(&claim, "id")?;
    match path {
        "order/checkout" | "card-payment/info" => {
            let (card, holder) = destination().ok_or(MISSING)?;
            claim["card_number"] = json!(card);
            claim["card_holder"] = json!(holder);
            claim["amount_toman"] = json!(number(&claim, "amount")? as f64 / 10.);
            claim["can_claim"] = json!(claim["status"] == "pending");
            Ok(json!({"type":0,"data":claim}))
        }
        "card-payment/claim" if claim["status"] == "pending" => {
            let tracking = p["tracking_number"].as_str().unwrap_or("").trim();
            let image = receipt(p)?;
            if tracking.is_empty() && image.is_none()
                || !tracking.is_empty()
                    && (!(4..=30).contains(&tracking.len())
                        || !tracking.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(INVALID);
            }
            db.execute("UPDATE card_claims SET tracking_number=?,receipt=?,status='claimed',claimed_at=unixepoch() WHERE id=?",params![tracking,image,id])?;
            Ok(data(json!(true)))
        }
        "card-payment/receipt" if claim["status"] == "claimed" => {
            db.execute(
                "UPDATE card_claims SET receipt=? WHERE id=?",
                params![receipt(p)?.ok_or(INVALID)?, id],
            )?;
            Ok(data(json!(true)))
        }
        "card-payment/cancel" if claim["status"] == "pending" => {
            db.execute("UPDATE card_claims SET status='cancelled' WHERE id=?", [id])?;
            Ok(data(json!(true)))
        }
        _ => Err(Error(409, "وضعیت پرداخت تغییر کرده است")),
    }
}

pub(super) fn admin(db: &Db, path: &str, p: &V) -> Result<V> {
    expire(db)?;
    if path == "card-payment/list" {
        return Ok(data(rows(
            db,
            "SELECT c.id,c.status,c.trade_no,c.expected_amount,c.actual_amount,c.tracking_number,c.receipt IS NOT NULL has_receipt,c.claimed_at,o.user_id,u.email FROM card_claims c JOIN orders o USING(trade_no) JOIN users u ON u.id=o.user_id WHERE ?1 IS NULL OR c.status=?1 ORDER BY c.id DESC",
            [p["status"].as_str()],
        )?));
    }
    if path == "card-payment/stats" {
        return Ok(data(rows(
            db,
            "SELECT status,count(*) AS count,coalesce(sum(actual_amount),0) total FROM card_claims GROUP BY status",
            [],
        )?));
    }
    let id = number(p, "id")?;
    let record = one(
        db,
        "SELECT c.*,o.user_id FROM card_claims c JOIN orders o USING(trade_no) WHERE c.id=?",
        [id],
    )?;
    if path == "card-payment/detail" {
        return Ok(data(record));
    }
    if record["status"] != "claimed" {
        return Err(Error(409, "پرداخت در انتظار بررسی نیست"));
    }
    if path == "card-payment/reject" {
        db.execute(
            "UPDATE card_claims SET reject_reason=?,status='rejected' WHERE id=?",
            params![field(p, "reason")?, id],
        )?;
        return Ok(data(json!(true)));
    }
    let expected = number(&record, "expected_amount")?;
    let amount = match path {
        "card-payment/verify-full" => expected,
        "card-payment/verify-different" => number(p, "actual_amount")?,
        _ => return Err(MISSING),
    };
    if !(1..=1_000_000_000_000).contains(&amount) {
        return Err(INVALID);
    }
    let reference = field(p, "bank_reference")?.trim();
    if !(4..=64).contains(&reference.len()) || !reference.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID);
    }
    let status = match amount.cmp(&expected) {
        std::cmp::Ordering::Greater => "verified_excess",
        std::cmp::Ordering::Less => "verified_partial",
        std::cmp::Ordering::Equal => "verified_full",
    };
    db.execute("UPDATE card_claims SET status=?,actual_amount=?,bank_reference=?,verified_at=unixepoch() WHERE id=?",params![status,amount,reference,id])?;
    let outcome = payment::apply_credit(
        db,
        field(&record, "trade_no")?,
        amount,
        &format!("card:{reference}"),
    )?;
    Ok(data(json!({"outcome":outcome,"status":status})))
}
