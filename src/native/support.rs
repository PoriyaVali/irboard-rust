use super::*;
pub(super) fn handle(db: &Db, id: i64, route: &str, p: &V) -> Result<V> {
    let v = match route {
        "notice/fetch" => rows(db, "SELECT * FROM notices ORDER BY id DESC", [])?,
        "ticket/fetch" if p.get("id").is_none() => rows(
            db,
            "SELECT * FROM tickets WHERE user_id=? ORDER BY updated_at DESC,id DESC",
            [id],
        )?,
        "ticket/save" => {
            let level = number(p, "level")?;
            if !(0..=2).contains(&level) {
                return Err(INVALID);
            }
            db.execute(
                "INSERT INTO tickets(user_id,subject,level) VALUES(?,?,?)",
                params![id, field(p, "subject")?, level],
            )?;
            db.execute(
                "INSERT INTO messages(ticket_id,user_id,message) VALUES(last_insert_rowid(),?,?)",
                params![id, field(p, "message")?],
            )?;
            json!(true)
        }
        _ => {
            let tid = number(p, "id")?;
            let mut ticket = one(
                db,
                "SELECT * FROM tickets WHERE id=? AND user_id=?",
                [tid, id],
            )?;
            match route {
                "ticket/fetch" => {
                    let mut messages = rows(
                        db,
                        "SELECT * FROM messages WHERE ticket_id=? ORDER BY id",
                        [tid],
                    )?;
                    for m in messages.as_array_mut().unwrap() {
                        m["is_me"] = json!(m["user_id"] == id)
                    }
                    ticket["message"] = messages;
                    ticket
                }
                "ticket/close" => {
                    db.execute(
                        "UPDATE tickets SET status=1,updated_at=unixepoch() WHERE id=?",
                        [tid],
                    )?;
                    json!(true)
                }
                "ticket/reply" if ticket["status"] == 0 => {
                    db.execute(
                        "INSERT INTO messages(ticket_id,user_id,message) VALUES(?,?,?)",
                        params![tid, id, field(p, "message")?],
                    )?;
                    db.execute(
                        "UPDATE tickets SET reply_status=0,updated_at=unixepoch() WHERE id=?",
                        [tid],
                    )?;
                    json!(true)
                }
                _ => return Err(Error(409, "تیکت بسته است")),
            }
        }
    };
    Ok(data(v))
}
