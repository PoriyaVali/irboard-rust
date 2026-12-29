use super::*;
use std::collections::BTreeMap;

fn link(p: &V, key: &str) -> Result<String> {
    let url = field(p, key)?.trim();
    let uri = url.parse::<axum::http::Uri>().map_err(|_| INVALID)?;
    if uri.scheme_str() != Some("https")
        || uri.host().is_none()
        || uri.authority().is_some_and(|a| a.as_str().contains('@'))
    {
        return Err(INVALID);
    }
    Ok(url.to_owned())
}
fn save(db: &Db, p: &V, kind: &str) -> Result<V> {
    let mut item = json!({});
    let text = if kind == "app" { "name" } else { "title" };
    item[text] = json!(field(p, text)?.trim());
    if kind == "app" {
        let category = field(p, "category")?.trim();
        if category.len() > 64
            || !category
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(INVALID);
        }
        item["category"] = json!(category);
        item["downloadUrl"] = json!(link(p, "downloadUrl")?);
    } else {
        item["image"] = json!(link(p, "image")?);
    }
    for k in ["link", "icon"] {
        if !p[k].is_null() && p[k] != "" {
            item[k] = json!(link(p, k)?)
        }
    }
    for k in ["description", "version", "size", "badge"] {
        if let Some(s) = p[k].as_str().filter(|s| !s.is_empty()) {
            item[k] = json!(s)
        }
    }
    if item.to_string().len() > 8192 {
        return Err(INVALID);
    }
    let sort = number(p, "order").unwrap_or(99);
    let enabled = if p.get("enabled").is_none() {
        true
    } else {
        p["enabled"] == true || number(p, "enabled").ok() == Some(1)
    };
    let id = if p.get("id").is_some() {
        let id = number(p, "id")?;
        if db.execute(
            "UPDATE catalog SET content=?,sort=?,enabled=? WHERE id=? AND kind=?",
            params![item.to_string(), sort, enabled, id, kind],
        )? != 1
        {
            return Err(MISSING);
        }
        id
    } else {
        db.execute(
            "INSERT INTO catalog(kind,content,sort,enabled) VALUES(?,?,?,?)",
            params![kind, item.to_string(), sort, enabled],
        )?;
        db.last_insert_rowid()
    };
    db.execute("INSERT OR REPLACE INTO catalog_settings VALUES(1,1)", [])?;
    Ok(data(json!({"id":id})))
}

pub(super) fn handle(db: &Db, route: &str, p: &V) -> Result<V> {
    match route {
        "appstore/list" => Ok(data(list(db, true, false)?)),
        "appstore/save-app" => save(db, p, "app"),
        "appstore/save-banner" => save(db, p, "banner"),
        "appstore/delete-app" | "appstore/delete-banner" => {
            let kind = if route.ends_with("-app") {
                "app"
            } else {
                "banner"
            };
            if db.execute(
                "DELETE FROM catalog WHERE id=? AND kind=?",
                params![number(p, "id")?, kind],
            )? != 1
            {
                return Err(MISSING);
            }
            Ok(data(json!(true)))
        }
        _ => Err(MISSING),
    }
}

pub(super) fn list(db: &Db, admin: bool, mobile: bool) -> Result<V> {
    let mut groups = BTreeMap::<String, Vec<V>>::new();
    let mut apps = vec![];
    let mut banners = vec![];
    let records = rows(
        db,
        "SELECT * FROM catalog WHERE enabled=1 OR ? ORDER BY sort,id",
        [admin],
    )?;
    for row in records.as_array().unwrap() {
        let mut item: V = serde_json::from_str(field(row, "content")?).map_err(|_| INTERNAL)?;
        item["id"] = row["id"].clone();
        if admin {
            item["enabled"] = row["enabled"].clone()
        }
        if row["kind"] == "banner" {
            banners.push(item);
            continue;
        }
        let category = field(&item, "category")?.to_owned();
        item["order"] = row["sort"].clone();
        if mobile {
            item["url"] = item["downloadUrl"].clone();
            item["platforms"] = json!([category]);
            apps.push(item)
        } else {
            groups.entry(category).or_default().push(item)
        }
    }
    if mobile {
        return Ok(crate::config::store(
            &json!({"banners":banners,"apps":apps}),
        ));
    }
    let categories: Vec<_> = groups
        .into_iter()
        .map(|(k, apps)| json!({"id":k,"title":k,"icon":"📦","apps":apps}))
        .collect();
    Ok(json!({"categories":categories,"banners":banners}))
}
pub(super) async fn mobile(State(store): State<Store>) -> Response {
    let path = env::var("IRBOARD_MOBILE")
        .unwrap_or_else(|_| "legacy/resources/rules/default.dm-app.json".into());
    let Ok(bytes) = tokio::fs::read(path).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some(mut v) = crate::config::mobile(&bytes) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"app config is not valid json"})),
        )
            .into_response();
    };
    let result = tokio::task::spawn_blocking(move || -> Result<_> {
        let db = store.db.lock().map_err(|_| INTERNAL)?;
        let configured: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM catalog_settings WHERE customized=1)",
            [],
            |r| r.get(0),
        )?;
        if configured {
            let catalog = list(&db, false, true)?;
            if catalog == json!({}) {
                v.as_object_mut().ok_or(INTERNAL)?.remove("store");
            } else {
                v["store"] = catalog
            }
        }
        Ok(v)
    })
    .await;
    match result {
        Ok(Ok(v)) => ([(header::CACHE_CONTROL, "public, max-age=300")], Json(v)).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
