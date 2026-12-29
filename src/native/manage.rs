use super::*;
pub(super) fn run(
    db: &Db,
    args: Vec<String>,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let tx = db.unchecked_transaction()?;
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    if let [mode @ ("import" | "check-import"), path, unit] = a.as_slice() {
        drop(tx);
        return import::run(db, path, unit, *mode == "import");
    }
    if let ["node", name, path] = a.as_slice() {
        let input: V = serde_json::from_slice(&std::fs::read(path)?)?;
        let config = nodes::normalize(input).map_err(|_| "invalid node configuration")?;
        let key = format!("{}{}", token(), token());
        let id:i64=tx.query_row("INSERT INTO nodes(name,digest,config) VALUES(?,?,?) ON CONFLICT(name) DO UPDATE SET digest=excluded.digest,config=excluded.config,last_seen=NULL RETURNING id",params![name,digest(&key),config.to_string()],|r|r.get(0))?;
        tx.commit()?;
        println!("{}", json!({"node_id":id,"token":key}));
        return Ok(());
    }
    if a == ["admin-key"] {
        let key = format!("{}{}", token(), token());
        tx.execute("INSERT OR REPLACE INTO admin_access(slot,digest,expires) VALUES(1,?,unixepoch()+43200)",[digest(&key)])?;
        tx.commit()?;
        println!("{key}");
        return Ok(());
    }
    if a == ["admin-revoke"] {
        tx.execute("DELETE FROM admin_access", [])?;
        tx.commit()?;
        return Ok(());
    }
    let count = match a.as_slice() {
        ["plan", name, gb, price] => tx.execute(
            "INSERT INTO plans(name,transfer_enable,month_price) VALUES(?,?,?)",
            params![name, gb.parse::<i64>()?, price.parse::<i64>()?],
        )?,
        ["credit", email, amount, reference] => {
            let amount = amount.parse::<i64>()?;
            if amount <= 0 || reference.is_empty() {
                return Err("invalid credit".into());
            }
            tx.execute("INSERT INTO ledger(user_id,amount,reference) SELECT id,?,? FROM users WHERE email=?",params![amount,format!("credit:{reference}"),email])?;
            tx.execute(
                "UPDATE users SET balance=balance+? WHERE email=?",
                params![amount, email],
            )?
        }
        ["ban" | "unban", email] => {
            tx.execute(
                "DELETE FROM sessions WHERE user_id=(SELECT id FROM users WHERE email=?)",
                [email],
            )?;
            tx.execute(
                "UPDATE users SET banned=? WHERE email=?",
                params![a[0] == "ban", email],
            )?
        }
        ["feed", email, path] => {
            let contents = std::fs::read_to_string(path)?;
            if contents.trim().is_empty() || contents.len() > 1048576 {
                return Err("expected 1-1048576 bytes".into());
            }
            tx.execute(
                "UPDATE users SET feed=? WHERE email=?",
                params![contents, email],
            )?
        }
        ["usage", email, u, d] => {
            let (u, d) = (u.parse::<i64>()?, d.parse::<i64>()?);
            if u < 0 || d < 0 {
                return Err("negative usage".into());
            }
            tx.execute(
                "INSERT INTO traffic(user_id,record_at,u,d)
                 SELECT id,unixepoch('now','start of day'),max(?1-u,0),max(?2-d,0)
                 FROM users WHERE email=?3
                 ON CONFLICT(user_id,record_at) DO UPDATE SET u=u+excluded.u,d=d+excluded.d",
                params![u, d, email],
            )?;
            tx.execute(
                "UPDATE users SET u=?,d=? WHERE email=?",
                params![u, d, email],
            )?
        }
        ["notice", title, content] => tx.execute(
            "INSERT INTO notices(title,content) VALUES(?,?)",
            [title, content],
        )?,
        ["reply", id, message] => {
            tx.execute(
                "INSERT INTO messages(ticket_id,message) VALUES(?,?)",
                [id, message],
            )?;
            tx.execute(
                "UPDATE tickets SET reply_status=1,updated_at=unixepoch() WHERE id=? AND status=0",
                [id],
            )?
        }
        ["tickets"] | ["users"] | ["orders"] | ["plans"] | ["messages"] | ["ledger"] => {
            let sql = if a[0] == "users" {
                "SELECT id,email,plan_id,expired_at,balance,banned,u,d FROM users".into()
            } else {
                format!("SELECT * FROM {}", a[0])
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&rows(&tx, &sql, []).map_err(|_| "query failed")?)?
            );
            return Ok(());
        }
        _ => return Err("unknown command or arguments, see README.md".into()),
    };
    if count != 1 {
        return Err("record missing or closed".into());
    }
    tx.commit()?;
    Ok(())
}
