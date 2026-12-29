use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

pub(super) fn bind(db: &Db, p: &V) -> Result<V> {
    if number(p, "plan_id")? <= 0 {
        return Err(INVALID);
    }
    let host = field(p, "host")?.trim();
    if host.len() > 253
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(INVALID);
    }
    db.execute("INSERT INTO node_plans(node_id,plan_id,host) VALUES(?,?,?) ON CONFLICT(node_id,plan_id) DO UPDATE SET host=excluded.host",params![number(p,"id")?,number(p,"plan_id")?,host])?;
    Ok(json!(true))
}

// Select only public client settings. The private node document may hold
// certificate paths, server keys and other values that must never be published.
pub(super) fn servers(db: &Db, uid: i64) -> Result<V> {
    rows(db,"SELECT n.id,n.name,m.host,json_extract(n.config,'$.protocol') AS type,
 json_extract(n.config,'$.server_port') AS port,
 coalesce(json_extract(n.config,'$.network'),'tcp') AS network,
 coalesce(json_extract(n.config,'$.tls'),0) AS tls,
 json_extract(n.config,'$.tls_settings.server_name') AS sni,
 json_extract(n.config,'$.network_settings.path') AS path,
 coalesce(n.last_seen>unixepoch()-300,0) AS is_online,1 AS rate
 FROM users u JOIN node_plans m ON m.plan_id=u.plan_id JOIN nodes n ON n.id=m.node_id
 WHERE u.id=? AND u.banned=0 AND u.expired_at>unixepoch() AND u.u+u.d<u.transfer_enable AND n.enabled=1 ORDER BY n.id",[uid])
}
pub(super) fn render(db: &Db, uid: i64, uuid: &str, raw: bool) -> Result<String> {
    let mut lines = vec![];
    for server in servers(db, uid)?.as_array().unwrap() {
        let protocol = field(server, "type")?;
        let network = field(server, "network")?;
        let tls = number(server, "tls")?;
        if !matches!(network, "tcp" | "ws") || !matches!(tls, 0 | 1) {
            continue;
        }
        let host = field(server, "host")?;
        let port = number(server, "port")?;
        let name = field(server, "name")?;
        let sni = server["sni"].as_str().unwrap_or(host);
        let path = server["path"].as_str().unwrap_or("/");
        let line = match protocol {
            "vmess" => {
                let doc = json!({"v":"2","ps":name,"add":host,"port":port.to_string(),"id":uuid,"aid":"0","net":network,"type":"none","host":host,"path":path,"tls":if tls==1{"tls"}else{""},"sni":sni});
                format!("vmess://{}", STANDARD.encode(doc.to_string()))
            }
            "vless" | "trojan" => {
                if protocol == "trojan" && tls != 1 {
                    continue;
                }
                let mut args = vec![
                    ("type", network),
                    ("security", if tls == 1 { "tls" } else { "none" }),
                ];
                if protocol == "vless" {
                    args.push(("encryption", "none"))
                }
                if tls == 1 {
                    args.push(("sni", sni))
                }
                if network == "ws" {
                    args.extend([("host", host), ("path", path)])
                }
                let query = serde_urlencoded::to_string(args).map_err(|_| INVALID)?;
                format!(
                    "{protocol}://{uuid}@{host}:{port}?{query}#{}",
                    utf8_percent_encode(name, NON_ALPHANUMERIC)
                )
            }
            _ => continue,
        };
        lines.push(line);
    }
    if lines.is_empty() {
        return Err(MISSING);
    }
    let body = lines.join("\n");
    Ok(if raw { body } else { STANDARD.encode(body) })
}
