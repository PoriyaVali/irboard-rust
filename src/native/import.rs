// Fixed schemas only: untrusted input never supplies SQL or column names.
use super::*;
use rusqlite::{params_from_iter, types::Value};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
};

type ImportResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn insert(db: &Db, row: &[V], scale: i64) -> ImportResult<&'static str> {
    let (table, columns, price) = match row.first().and_then(V::as_str) {
        Some("plans") => ("plans", "id,name,transfer_enable,month_price,enabled", 4),
        Some("users") => {
            let hash = row
                .get(3)
                .and_then(V::as_str)
                .ok_or("missing password hash")?;
            let parsed = hash
                .parse::<bcrypt::HashParts>()
                .map_err(|_| "unsupported password format, expected bcrypt")?;
            if !(4..=15).contains(&parsed.get_cost()) {
                return Err("unsupported bcrypt cost".into());
            }
            let uuid = row.get(4).and_then(V::as_str).ok_or("missing UUID")?;
            Uuid::parse_str(uuid).map_err(|_| "invalid UUID")?;
            if !row
                .get(5)
                .and_then(V::as_str)
                .is_some_and(|t| t.len() == 32 && t.bytes().all(|b| b.is_ascii_alphanumeric()))
            {
                return Err("invalid subscription token".into());
            }
            (
                "users",
                "id,email,password,uuid,token,created_at,last_login_at,balance,banned,plan_id,expired_at,transfer_enable,u,d,remind_expire,remind_traffic",
                8,
            )
        }
        Some("orders") if matches!(row.get(7).and_then(V::as_i64), Some(2 | 3)) => (
            "orders",
            "id,trade_no,user_id,plan_id,period,total_amount,status,created_at,paid_at",
            6,
        ),
        Some("tickets") => (
            "tickets",
            "id,user_id,subject,level,status,reply_status,created_at,updated_at",
            0,
        ),
        Some("messages") => ("messages", "id,ticket_id,user_id,message,created_at", 0),
        Some("notices") => ("notices", "id,title,content,created_at", 0),
        Some("traffic") => ("traffic", "user_id,record_at,u,d", 0),
        Some("device_stats") => ("device_stats", "user_id,record_at,peak,total,samples", 0),
        _ => return Err("unsupported record".into()),
    };
    let count = columns.split(',').count();
    if row.len() != count + 1 {
        return Err("incorrect column count".into());
    }
    let mut args = Vec::with_capacity(count);
    for (i, (key, v)) in columns.split(',').zip(&row[1..]).enumerate() {
        let value = match (key, v) {
            ("last_login_at" | "paid_at" | "plan_id" | "expired_at", V::Null) => Value::Null,
            ("user_id", V::Null) if table == "messages" => Value::Null,
            (
                "name" | "email" | "password" | "uuid" | "token" | "trade_no" | "period"
                | "subject" | "message" | "title" | "content",
                V::String(text),
            ) => Value::Text(text.clone()),
            (k, _) => {
                let mut n = v
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .ok_or("invalid numeric field")?;
                if (i == 0 || k.ends_with("_id") || k == "samples") && n == 0 {
                    return Err("zero identifier or sample count".into());
                }
                if i + 1 == price {
                    n = n.checked_mul(scale).ok_or("amount overflow")?
                }
                Value::Integer(n)
            }
        };
        args.push(value);
    }
    let sql = format!(
        "INSERT INTO {table}({columns}) VALUES({})",
        vec!["?"; count].join(",")
    );
    db.prepare_cached(&sql)?.execute(params_from_iter(args))?;
    Ok(table)
}

pub(super) fn run(db: &Db, path: &str, unit: &str, commit: bool) -> ImportResult<()> {
    let scale = match unit {
        "rial" => 1,
        "toman" => 10,
        _ => return Err("choose rial or toman explicitly".into()),
    };
    let reader = BufReader::new(File::open(path)?);
    let tx = db.unchecked_transaction()?;
    let mut totals = BTreeMap::new();
    for table in [
        "plans",
        "users",
        "tickets",
        "notices",
        "orders",
        "nodes",
        "coupons",
        "catalog",
        "products",
        "gift_cards",
        "knowledge",
        "admin_access",
        "admin_events",
    ] {
        let occupied: bool =
            tx.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                r.get(0)
            })?;
        if occupied {
            return Err("import requires a fresh empty database".into());
        }
    }
    let mut finished = false;
    for (index, line) in reader.lines().enumerate() {
        let n = index + 1;
        let row: Vec<V> =
            serde_json::from_str(&line?).map_err(|_| format!("invalid JSON at line {n}"))?;
        if finished {
            return Err("unexpected rows after footer".into());
        }
        if index == 0 {
            if json!(row) != json!(["irboard", 1]) {
                return Err("missing import header".into());
            }
            continue;
        }
        if row.first() == Some(&json!("end")) {
            if row.len() != 5 {
                return Err("invalid footer".into());
            }
            for (idx, k) in ["plans", "users", "orders", "notices"].iter().enumerate() {
                let expected = row[idx + 1].as_u64().ok_or("invalid total")?;
                let actual = totals.get(*k).copied().unwrap_or(0u64);
                if expected < actual || (idx < 2 && expected != actual) {
                    return Err("record count mismatch".into());
                }
                if expected > actual {
                    eprintln!("Skipped {} {k} outside the export scope", expected - actual)
                }
            }
            finished = true;
            continue;
        }
        let table = insert(&tx, &row, scale).map_err(|e| format!("line {n}: {e}"))?;
        *totals.entry(table).or_insert(0) += 1;
    }
    if !finished {
        return Err("incomplete export".into());
    }
    if commit {
        tx.commit()?
    } else {
        tx.rollback()?
    }
    println!("{}", json!({"committed":commit,"counts":totals}));
    Ok(())
}
