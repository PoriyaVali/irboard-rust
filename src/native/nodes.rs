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
pub(super) fn config(db: &Db, h: &HeaderMap, p: &V) -> Result<Response> {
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
