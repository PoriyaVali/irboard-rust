use super::*;
fn plan(db: &Db, id: i64) -> Result<V> {
    one(
        db,
        "SELECT id,name,month_price,transfer_enable,enabled AS show,1 renew FROM plans WHERE id=?",
        [id],
    )
}
pub(super) fn feed(db: &Db, p: &V) -> Result<Response> {
    let s = one(
        db,
        "SELECT id,uuid,feed,u,d,transfer_enable,expired_at FROM users WHERE token=? AND banned=0 AND expired_at>unixepoch() AND u+d<transfer_enable",
        [field(p, "token")?],
    )?;
    let usage = format!(
        "upload={}; download={}; total={}; expire={}",
        s["u"], s["d"], s["transfer_enable"], s["expired_at"]
    );
    Ok((
        [
            ("subscription-userinfo", usage),
            ("x-content-type-options", "nosniff".into()),
        ],
        match s["feed"].as_str() {
            Some(manual) => manual.to_owned(),
            None => subscriptions::render(
                db,
                number(&s, "id")?,
                field(&s, "uuid")?,
                p["flag"] == "raw",
            )?,
        },
    )
        .into_response())
}
pub(super) fn handle(db: &Db, id: i64, route: &str, p: &V, base: &str) -> Result<V> {
    let value = match route {
        "resetSecurity" => {
            let new_token = token();
            db.execute(
                "UPDATE users SET token=?,uuid=?,feed=NULL WHERE id=?",
                params![new_token, Uuid::new_v4().to_string(), id],
            )?;
            json!(format!("{base}/api/v1/client/subscribe?token={new_token}"))
        }
        "getSubscribe" => {
            let mut s = one(
                db,
                "SELECT email,uuid,token,plan_id,expired_at,transfer_enable,u,d,0 is_staff,0 auto_renewal,NULL device_limit FROM users WHERE id=?",
                [id],
            )?;
            if let Some(pid) = s["plan_id"].as_i64() {
                s["plan"] = plan(db, pid)?
            }
            s["subscribe_url"] = json!(format!(
                "{base}/api/v1/client/subscribe?token={}",
                s["token"].as_str().ok_or(INTERNAL)?
            ));
            let ips = nodes::addresses(db, id)?;
            s["ips"] = json!(ips);
            s["alive_ip"] = json!(ips.len());
            s
        }
        "plan/fetch" => {
            let v = if p.get("id").is_some() {
                let v = plan(db, number(p, "id")?)?;
                if v["show"] != 1 {
                    return Err(MISSING);
                }
                v
            } else {
                rows(
                    db,
                    "SELECT id,name,month_price,transfer_enable,1 AS show,1 renew FROM plans WHERE enabled=1 ORDER BY id",
                    [],
                )?
            };
            return Ok(json!({"data":v,"gift_purchase_enabled":false}));
        }
        "order/save" if number(p, "plan_id").ok() == Some(0) => {
            let amount = number(p, "deposit_amount")?;
            if !(1..=1_000_000_000_000).contains(&amount) {
                return Err(INVALID);
            }
            let trade = token();
            db.execute("INSERT OR IGNORE INTO plans(id,name,transfer_enable,month_price,enabled) VALUES(0,'__digital_goods__',1,0,0)",[])?;
            db.execute("INSERT INTO orders(user_id,trade_no,period,plan_id,total_amount) VALUES(?,?,'deposit',0,?)",params![id,trade,amount])?;
            json!(trade)
        }
        "order/save" => {
            if field(p, "period")? != "month_price" {
                return Err(INVALID);
            }
            let pid = number(p, "plan_id")?;
            let pl = plan(db, pid)?;
            if pl["show"] != 1 {
                return Err(MISSING);
            }
            let price = number(&pl, "month_price")?;
            let trade = token();
            let code = p["coupon_code"].as_str().unwrap_or("").trim();
            let (discount, cid) = if code.is_empty() {
                (0, None)
            } else {
                let c = coupon(db, id, code)?;
                (price * number(&c, "value")? / 100, Some(number(&c, "id")?))
            };
            db.execute(
                "INSERT INTO orders(trade_no,user_id,plan_id,total_amount) VALUES(?,?,?,?)",
                params![trade, id, pid, price - discount],
            )?;
            if let Some(cid) = cid {
                db.execute(
                    "INSERT INTO discounts(trade_no,coupon_id,user_id,amount) VALUES(?,?,?,?)",
                    params![trade, cid, id, discount],
                )?;
            }
            json!(trade)
        }
        "order/fetch" => {
            let status = if p.get("status").is_some() {
                Some(number(p, "status")?)
            } else {
                None
            };
            let mut list = rows(
                db,
                "SELECT trade_no,plan_id,period,total_amount,status,created_at,paid_at FROM orders WHERE user_id=?1 AND (?2 IS NULL OR status=?2) ORDER BY id DESC",
                params![id, status],
            )?;
            for o in list.as_array_mut().unwrap() {
                if o["plan_id"] == 0 {
                    products::present(db, o)?
                } else {
                    o["plan"] = plan(db, number(o, "plan_id")?)?
                }
            }
            list
        }

        _ => {
            let trade = field(p, "trade_no")?;
            let mut o = one(
                db,
                "SELECT trade_no,plan_id,period,total_amount,status,created_at,paid_at FROM orders WHERE user_id=? AND trade_no=?",
                params![id, trade],
            )?;
            let pid = number(&o, "plan_id")?;
            match route {
                "order/detail" => {
                    if pid == 0 {
                        products::present(db, &mut o)?
                    } else {
                        o["plan"] = plan(db, pid)?;
                    }
                    o
                }
                "order/check" => o["status"].clone(),
                "order/cancel" | "order/checkout" if o["status"] != 0 => {
                    return Err(Error(409, "سفارش باز نیست"));
                }
                "order/cancel" => {
                    db.execute("UPDATE orders SET status=2 WHERE trade_no=?", [trade])?;
                    json!(true)
                }
                "order/checkout" => {
                    let amount = number(&o, "total_amount")?;
                    if o["period"] == "deposit" {
                        return Err(INVALID);
                    }
                    if pid == 0 {
                        return products::pay(db, id, trade, amount);
                    }
                    let pl = plan(db, pid)?;
                    if pl["show"] != 1 {
                        return Err(MISSING);
                    }
                    let quota = number(&pl, "transfer_enable")? * 1073741824;
                    // Keep the current period's usage on early renewal.
                    let updated = db.execute(
                        "UPDATE users SET balance=balance-?1,plan_id=?2,transfer_enable=CASE WHEN expired_at>unixepoch() THEN transfer_enable+?3 ELSE ?3 END,
 u=CASE WHEN expired_at>unixepoch() THEN u ELSE 0 END,
 d=CASE WHEN expired_at>unixepoch() THEN d ELSE 0 END,
 expired_at=max(coalesce(expired_at,0),unixepoch())+2592000
 WHERE id=?4 AND balance>=?1 AND (expired_at IS NULL OR expired_at<=unixepoch() OR plan_id=?2)",
                        params![amount, pid, quota, id],
                    )?;
                    if updated != 1 {
                        return Err(Error(409, "اعتبار کافی نیست یا پلن دیگری فعال است"));
                    }
                    db.execute(
                        "UPDATE orders SET status=3,paid_at=unixepoch() WHERE trade_no=?",
                        [trade],
                    )?;
                    db.execute(
                        "INSERT INTO ledger(user_id,amount,reference) VALUES(?,?,?)",
                        params![id, -amount, format!("order:{trade}")],
                    )?;
                    rewards::commission(db, id, trade, amount)?;
                    return Ok(json!({"type":-1,"data":true}));
                }
                _ => return Err(MISSING),
            }
        }
    };
    Ok(data(value))
}

pub(super) fn coupon(db: &Db, id: i64, code: &str) -> Result<V> {
    one(
        db,
        "SELECT id,code,2 AS type,percent AS value FROM coupons c WHERE code=? AND enabled=1 AND NOT EXISTS(SELECT 1 FROM discounts d WHERE d.coupon_id=c.id AND user_id=?)",
        params![code.trim(), id],
    )
}
