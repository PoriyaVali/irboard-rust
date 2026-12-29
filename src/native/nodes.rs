use super::*;

pub(super) fn normalize(mut cfg: V) -> Result<V> {
    field(&cfg, "protocol")?;
    let port = number(&cfg, "server_port")?;
    if !(1..=65535).contains(&port) {
        return Err(INVALID);
    }
    cfg["server_port"] = json!(port);
    if !cfg["base_config"].is_null() && !cfg["base_config"].is_object() {
        return Err(INVALID);
    }
    for (key, min) in [("push_interval", 10), ("pull_interval", 5)] {
        let value = number(&cfg["base_config"], key).unwrap_or(60);
        cfg["base_config"][key] = json!(if value <= 0 { 60 } else { min.max(value) });
    }
    for key in ["node_report_min_traffic", "device_online_min_traffic"] {
        cfg["base_config"][key] =
            json!(number(&cfg["base_config"], key).unwrap_or_default().max(0));
    }
    cfg["ignore_client_bandwidth"] = json!(
        ["up_mbps", "down_mbps"]
            .iter()
            .all(|k| number(&cfg, k).unwrap_or_default() == 0)
    );
    Ok(cfg)
}
fn authenticate(db: &Db, h: &HeaderMap, p: &V) -> Result<(i64, String)> {
    let id = number(p, "node_id")?;
    let key = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| p["token"].as_str())
        .ok_or(DENIED)?;
    let config: String = db
        .query_row(
            "SELECT config FROM nodes WHERE id=? AND digest=? AND enabled=1",
            params![id, digest(key)],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(DENIED)?;
    db.execute("UPDATE nodes SET last_seen=unixepoch() WHERE id=?", [id])?;
    Ok((id, config))
}
fn cached(h: &HeaderMap, config: String) -> Result<Response> {
    let etag = format!("\"{}\"", digest(&config));
    let mut response = if h
        .get(header::IF_NONE_MATCH)
        .is_some_and(|v| v == etag.as_str())
    {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, "application/json")], config).into_response()
    };
    response
        .headers_mut()
        .insert(header::ETAG, etag.parse().map_err(|_| INTERNAL)?);
    Ok(response)
}

pub(super) fn handle(
    db: &Db,
    h: &HeaderMap,
    query: &V,
    body: &V,
    action: &str,
) -> Result<Response> {
    let (node, config) = authenticate(db, h, query)?;
    match action {
        "config" => cached(h, config),
        "user" => {
            let users=rows(db,"SELECT u.id,u.uuid FROM users u JOIN node_plans m ON m.plan_id=u.plan_id
 WHERE m.node_id=? AND u.banned=0 AND u.expired_at>unixepoch() AND u.u+u.d<u.transfer_enable ORDER BY u.id",[node])?;
            cached(h, json!({"users":users}).to_string())
        }
        "push" => {
            push(db, node, h, body)?;
            Ok(Json(data(json!(true))).into_response())
        }
        "alive" => {
            let cfg: V = serde_json::from_str(&config).map_err(|_| INTERNAL)?;
            let ttl = (number(&cfg["base_config"], "push_interval")?.clamp(10, 3600) * 3).max(100);
            alive(db, node, body, ttl)?;
            Ok(Json(data(json!(true))).into_response())
        }
        "alivelist" => {
            let mut counts = json!({});
            for v in rows(db,"SELECT u.id,count(DISTINCT o.address) AS total FROM users u
 JOIN node_plans m ON u.plan_id=m.plan_id AND m.node_id=? JOIN online o ON u.id=o.user_id
 JOIN nodes n ON o.node_id=n.id AND n.enabled=1 JOIN node_plans a ON a.node_id=n.id AND a.plan_id=u.plan_id
 WHERE o.expires>unixepoch() AND u.banned=0 AND u.expired_at>unixepoch() AND u.u+u.d<u.transfer_enable GROUP BY u.id",[node])?.as_array().unwrap(){
 counts[v["id"].to_string()]=v["total"].clone();
 }
            Ok(Json(json!({"alive":counts})).into_response())
        }
        "status" => Ok(Json(data(json!(true))).into_response()),
        _ => Err(MISSING),
    }
}

fn user_id(s: &str) -> Result<i64> {
    s.parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == s)
        .ok_or(INVALID)
}

fn push(db: &Db, node: i64, h: &HeaderMap, body: &V) -> Result<()> {
    let entries = body.as_object().ok_or(INVALID)?;
    if let Some(key) = h.get("x-report-id") {
        let key = key.to_str().map_err(|_| INVALID)?;
        if !(8..=64).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID);
        }
        db.execute("DELETE FROM reports WHERE accepted<=unixepoch()-86400", [])?;
        let fingerprint = digest(&body.to_string());
        let prior: Option<String> = db
            .query_row(
                "SELECT fingerprint FROM reports WHERE node_id=? AND report_id=?",
                params![node, key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = prior {
            return if old == fingerprint {
                Ok(())
            } else {
                Err(Error(409, "شناسهٔ گزارش قبلاً استفاده شده است"))
            };
        }
        db.execute(
            "INSERT INTO reports(node_id,report_id,fingerprint) VALUES(?,?,?)",
            params![node, key, fingerprint],
        )?;
    }
    // All rows and the receipt share the request transaction. Reject the whole
    // report if even one counter is invalid or a user belongs to another plan.
    let mut update = db.prepare(
        "UPDATE users SET u=u+?1,d=d+?2 WHERE id=?3 AND banned=0 AND expired_at>unixepoch()
 AND plan_id IN(SELECT plan_id FROM node_plans WHERE node_id=?4)
 AND u<=9223372036854775807-d-?1-?2",
    )?;
    let mut daily=db.prepare("INSERT INTO traffic(user_id,record_at,u,d) VALUES(?,unixepoch('now','start of day'),?,?)
 ON CONFLICT(user_id,record_at) DO UPDATE SET u=u+excluded.u,d=d+excluded.d WHERE u<=9223372036854775807-d-excluded.u-excluded.d")?;
    let (mut up, mut down) = (0_i64, 0_i64);
    for (uid, counts) in entries {
        let uid = user_id(uid)?;
        let [a, b] = counts.as_array().ok_or(INVALID)?.as_slice() else {
            return Err(INVALID);
        };
        let u = a.as_i64().filter(|v| *v >= 0).ok_or(INVALID)?;
        let d = b.as_i64().filter(|v| *v >= 0).ok_or(INVALID)?;
        u.checked_add(d).ok_or(INVALID)?;
        up = up.checked_add(u).ok_or(INVALID)?;
        down = down.checked_add(d).ok_or(INVALID)?;
        if update.execute([u, d, uid, node])? != 1 {
            return Err(DENIED);
        }
        if daily.execute([uid, u, d])? != 1 {
            return Err(INVALID);
        }
    }
    if db.execute("INSERT INTO node_usage(node_id,record_at,u,d) VALUES(?,unixepoch('now','start of day'),?,?)
 ON CONFLICT(node_id,record_at) DO UPDATE SET u=u+excluded.u,d=d+excluded.d
 WHERE u<=9223372036854775807-excluded.u AND d<=9223372036854775807-excluded.d",[node,up,down])?!=1{return Err(INVALID)}
    Ok(())
}

pub(super) fn addresses(db: &Db, uid: i64) -> Result<Vec<String>> {
    let mut q = db.prepare(
        "SELECT DISTINCT o.address FROM online o JOIN nodes n ON o.node_id=n.id AND n.enabled=1
 JOIN users u ON u.id=o.user_id JOIN node_plans m ON m.node_id=n.id AND m.plan_id=u.plan_id
 WHERE o.user_id=? AND o.expires>unixepoch() ORDER BY o.address",
    )?;
    Ok(q.query_map([uid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn alive(db: &Db, node: i64, body: &V, ttl: i64) -> Result<()> {
    db.execute("DELETE FROM online WHERE expires<=unixepoch()", [])?;
    for (uid, addresses_list) in body.as_object().ok_or(INVALID)? {
        let uid = user_id(uid)?;
        let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM users u JOIN node_plans m ON u.plan_id=m.plan_id WHERE u.id=? AND m.node_id=? AND u.banned=0 AND u.expired_at>unixepoch())",[uid,node],|r|r.get(0))?;
        if !valid {
            return Err(DENIED);
        }
        db.execute(
            "DELETE FROM online WHERE node_id=? AND user_id=?",
            [node, uid],
        )?;
        for ip in addresses_list.as_array().ok_or(INVALID)? {
            let ip = ip
                .as_str()
                .ok_or(INVALID)?
                .parse::<std::net::IpAddr>()
                .map_err(|_| INVALID)?
                .to_canonical();
            db.execute("INSERT OR IGNORE INTO online(node_id,user_id,address,expires) VALUES(?,?,?,unixepoch()+?)",params![node,uid,ip.to_string(),ttl])?;
        }
        let count = addresses(db, uid)?.len() as i64;
        db.execute("INSERT INTO device_stats(user_id,record_at,peak,total,samples) VALUES(?1,unixepoch('now','start of day'),?2,?2,1)
 ON CONFLICT(user_id,record_at) DO UPDATE SET peak=max(peak,excluded.peak),total=total+excluded.total,samples=samples+1",[uid,count])?;
    }
    Ok(())
}
