// All amounts in this module are rials. Remote I/O must run outside SQLite locks.
use super::*;

const FAILURE: Error = Error(502, "پاسخ درگاه پرداخت تأیید نشد");
#[derive(Clone)]
pub(super) struct Gateway {
    merchant: String,
    callback: String,
}

impl Gateway {
    pub fn from_env() -> std::result::Result<Option<Self>, Box<dyn std::error::Error>> {
        let Some(value) = env::var_os("IRBOARD_ZIBAL_MERCHANT") else {
            return Ok(None);
        };
        let merchant = value.into_string().map_err(|_| "invalid merchant")?;
        let base = env::var("IRBOARD_ZIBAL_ORIGIN")?;
        let origin = base.parse::<axum::http::Uri>()?;
        if merchant.trim().is_empty()
            || origin.scheme_str() != Some("https")
            || origin.host().is_none()
            || origin.path() != "/"
            || origin.query().is_some()
            || base.contains('@')
        {
            return Err("Zibal needs a merchant and an HTTPS origin without a path".into());
        }
        Ok(Some(Self {
            merchant,
            callback: format!("{}/api/v1/guest/payment/zibal", base.trim_end_matches('/')),
        }))
    }
    fn call(&self, action: &str, mut params: V) -> Result<V> {
        params["merchant"] = json!(self.merchant);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(12)))
            .build()
            .into();
        let mut response = agent
            .post(format!("https://gateway.zibal.ir/v1/{action}"))
            .send_json(&params)
            .map_err(|_| FAILURE)?;
        if !response.status().is_success() {
            return Err(FAILURE);
        }
        response
            .body_mut()
            .with_config()
            .limit(65536)
            .read_json()
            .map_err(|_| FAILURE)
    }
}

fn checkout_info(db: &Db, auth: &str, trade: &str) -> Result<i64> {
    let amount:i64=db.query_row("SELECT o.total_amount FROM orders o JOIN sessions s ON s.user_id=o.user_id
 JOIN users u ON u.id=o.user_id JOIN plans p ON p.id=o.plan_id
 WHERE s.digest=? AND s.expires>unixepoch() AND u.banned=0 AND o.trade_no=?
 AND o.status=0 AND (o.plan_id=0 OR (p.enabled=1 AND (u.expired_at IS NULL OR u.expired_at<=unixepoch() OR u.plan_id=o.plan_id)))",
 params![digest(auth),trade],|r|r.get(0)).optional()?.ok_or(DENIED)?;
    if amount <= 0 {
        return Err(INVALID);
    }
    Ok(amount)
}
pub(super) fn request(store: &Store, auth: &str, p: &V) -> Result<Response> {
    let gateway = store.gateway.as_ref().ok_or(INVALID)?;
    let trade = field(p, "trade_no")?;
    let amount = {
        let db = store.db.lock().map_err(|_| INTERNAL)?;
        checkout_info(&db, auth, trade)?
    };
    let response = gateway.call(
        "request",
        json!({"amount":amount,"callbackUrl":gateway.callback,"orderId":trade}),
    )?;
    if response["result"] != 100 {
        return Err(FAILURE);
    }
    let track = number(&response, "trackId").map_err(|_| FAILURE)?;
    let db = store.db.lock().map_err(|_| INTERNAL)?;
    if checkout_info(&db, auth, trade)? != amount {
        return Err(DENIED);
    }
    db.execute(
        "INSERT INTO gateway_payments(track_id,trade_no,amount) VALUES(?,?,?)",
        params![track, trade, amount],
    )?;
    Ok(
        Json(json!({"type":1,"data":format!("https://gateway.zibal.ir/start/{track}")}))
            .into_response(),
    )
}

pub(super) fn callback(store: &Store, p: &V) -> Result<Response> {
    let gateway = store.gateway.as_ref().ok_or(MISSING)?;
    let track = number(p, "trackId")?;
    {
        let db = store.db.lock().map_err(|_| INTERNAL)?;
        let verified: bool = db.query_row(
            "SELECT verified_at IS NOT NULL FROM gateway_payments WHERE track_id=?",
            [track],
            |r| r.get(0),
        )?;
        if verified {
            return Ok("این پرداخت قبلاً ثبت شده است.".into_response());
        }
    }
    // Never authorize based on callback fields such as success, orderId or amount.
    let result = gateway.call("verify", json!({"trackId":track}))?;
    let mut db = store.db.lock().map_err(|_| INTERNAL)?;
    let outcome = settle(&mut db, track, &result)?;
    Ok(match outcome.as_str() {
        "subscription" => "پرداخت تأیید شد و اشتراک فعال شد.",
        _ => "پرداخت تأیید شد و مبلغ به اعتبار حساب اضافه شد.",
    }
    .into_response())
}

fn settle(db: &mut Db, track: i64, verified: &V) -> Result<String> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let payment=one(&tx,"SELECT g.trade_no,g.amount,g.outcome,o.user_id,o.status,o.total_amount,u.banned
 FROM gateway_payments g JOIN orders o ON o.trade_no=g.trade_no JOIN users u ON o.user_id=u.id WHERE g.track_id=?",[track])?;
    if let Some(done) = payment["outcome"].as_str() {
        return Ok(done.into());
    }
    let trade = field(&payment, "trade_no")?;
    let amount = number(&payment, "amount")?;

    if !matches!(verified["result"].as_i64(), Some(100 | 201))
        || verified["orderId"] != trade
        || number(verified, "amount").ok() != Some(amount)
        || (verified.get("trackId").is_some() && number(verified, "trackId").ok() != Some(track))
    {
        return Err(FAILURE);
    }
    let outcome = apply_credit(&tx, trade, amount, &format!("zibal:{track}"))?;
    tx.execute(
        "UPDATE gateway_payments SET verified_at=unixepoch(),outcome=? WHERE track_id=?",
        params![outcome, track],
    )?;
    tx.commit()?;
    Ok(outcome.into())
}

pub(super) fn apply_credit(
    tx: &Db,
    trade: &str,
    amount: i64,
    reference: &str,
) -> Result<&'static str> {
    let payment = one(
        tx,
        "SELECT o.user_id,o.status,o.total_amount,o.period,u.banned FROM orders o JOIN users u ON u.id=o.user_id WHERE trade_no=?",
        [trade],
    )?;
    let uid = number(&payment, "user_id")?;
    tx.execute(
        "UPDATE users SET balance=balance+? WHERE id=?",
        [amount, uid],
    )?;
    tx.execute(
        "INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",
        params![uid, amount, reference],
    )?;
    // When a separate payment or cancellation won the race, keep the real
    // payment as wallet credit and never activate the same order twice.
    let mut outcome = "balance";
    if payment["period"] == "deposit" {
        if payment["status"] == 0 {
            tx.execute(
                "UPDATE orders SET status=3,total_amount=?,paid_at=unixepoch() WHERE trade_no=?",
                params![amount, trade],
            )?;
        }
        return Ok(outcome);
    }
    if payment["status"] == 0
        && payment["banned"] == 0
        && number(&payment, "total_amount")? <= amount
    {
        tx.execute_batch("SAVEPOINT activate")?;
        match commerce::handle(tx, uid, "order/checkout", &json!({"trade_no":trade}), "") {
            Ok(_) => outcome = "subscription",
            Err(Error(404 | 409, _)) => tx.execute_batch("ROLLBACK TO activate")?,
            Err(e) => return Err(e),
        }
        tx.execute_batch("RELEASE activate")?;
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Db {
        let db = Db::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch(
            "INSERT INTO users(email,password,uuid,token) VALUES('a','a','a','a');
 INSERT INTO plans(name,transfer_enable,month_price) VALUES('a',1,250);
 INSERT INTO orders(trade_no,user_id,plan_id,total_amount) VALUES('trade',1,1,250);
 INSERT INTO gateway_payments(track_id,trade_no,amount) VALUES(22,'trade',250),(23,'trade',250);",
        )
        .unwrap();
        db
    }
    #[test]
    fn mismatches_rollback() {
        let mut db = fixture();
        for bad in [
            json!({"result":100,"orderId":"other","amount":250}),
            json!({"result":201,"orderId":"trade","amount":251}),
            json!({"result":100,"orderId":"trade","trackId":33,"amount":250}),
            json!({"result":102,"orderId":"trade","amount":250}),
        ] {
            assert!(settle(&mut db, 22, &bad).is_err());
        }
        assert_eq!(rows(&db, "SELECT * FROM ledger", []).unwrap(), json!([]));
    }
    #[test]
    fn retry_and_second_receipt() {
        let mut db = fixture();
        let receipt = json!({"result":201,"orderId":"trade","amount":250});
        for _ in 0..2 {
            assert_eq!(settle(&mut db, 22, &receipt).unwrap(), "subscription")
        }
        assert_eq!(settle(&mut db, 23, &receipt).unwrap(), "balance");
        assert_eq!(
            one(&db, "SELECT balance FROM users", []).unwrap()["balance"],
            250
        );
        assert_eq!(
            one(&db, "SELECT count(*) n FROM ledger", []).unwrap()["n"],
            3
        )
    }
}
