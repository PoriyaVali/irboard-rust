use json_comments::StripComments;
use serde_json::{Map, Value as V, json};

fn flag(v: &V) -> u8 {
    u8::from(v == true || v.as_i64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0) != 0)
}
pub fn guest(c: &V) -> V {
    let suffix = if flag(&c["email_whitelist_enable"]) == 0 {
        json!(0)
    } else {
        match &c["email_whitelist_suffix"] {
            V::String(s) => json!(s.split(',').collect::<Vec<_>>()),
            V::Array(a) => json!(a),
            _ => json!([
                "gmail.com",
                "qq.com",
                "163.com",
                "yahoo.com",
                "sina.com",
                "126.com",
                "outlook.com",
                "yeah.net",
                "foxmail.com"
            ]),
        }
    };
    json!({"data":{
        "tos_url":c["tos_url"],"is_email_verify":flag(&c["email_verify"]),
        "is_invite_force":flag(&c["invite_force"]),"email_whitelist_suffix":suffix,
        "is_recaptcha":flag(&c["recaptcha_enable"]),"recaptcha_site_key":c["recaptcha_site_key"],
        "app_description":c["app_description"],"app_url":c["app_url"],"logo":c["logo"]
    }})
}

fn fields(v: &V) -> impl Iterator<Item = (&String, &V)> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !k.trim().is_empty() && !k.trim().starts_with('_'))
}
fn section(v: &V) -> V {
    let mut flat = Map::new();
    let nested = v["settings"].is_object();
    for (k, x) in fields(if nested { &v["settings"] } else { v }) {
        if !nested && k == "force" {
            continue;
        }
        if x.is_object() {
            flat.extend(fields(x).map(|(a, b)| (a.clone(), b.clone())))
        } else {
            flat.insert(k.clone(), x.clone());
        }
    }
    let mut out = json!({"settings":flat});
    let f = &v["force"];
    if f == true
        || f.as_array().is_some_and(|a| !a.is_empty())
        || f.as_object().is_some_and(|a| !a.is_empty())
    {
        out["force"] = f.clone();
    }
    out
}
fn label(v: &V, n: usize) -> Option<String> {
    let s = if v.is_number() {
        v.to_string()
    } else {
        v.as_str()?.trim().to_owned()
    };
    (!s.is_empty()).then(|| s.chars().take(n).collect())
}
fn url(v: &V) -> Option<String> {
    let s = v.as_str()?.trim();
    let uri = s.parse::<axum::http::Uri>().ok()?;
    (uri.scheme_str() == Some("https") && uri.host().is_some()).then(|| s.into())
}
pub(crate) fn store(v: &V) -> V {
    let mut out = json!({});
    for key in ["banners", "apps"] {
        let items:Vec<_>=v[key].as_array().into_iter().flatten().filter_map(|a|{
            let mut item=if key=="banners"{
                json!({"image":url(&a["image"])?,"link":url(&a["link"]),"title":label(&a["title"],120)})
            }else{
                let name=label(&a["name"],80)?;
                let platforms:Vec<_>=a["platforms"].as_array().into_iter().flatten().filter(|p|matches!(p.as_str(),Some("android"|"windows"))).collect();
                json!({"name":name,"id":label(&a["id"],64).unwrap_or(name),"url":url(&a["url"])?,
                "icon":url(&a["icon"]),"description":label(&a["description"],500),"size":label(&a["size"],32),
                "version":label(&a["version"],32),"platforms":(!platforms.is_empty()).then_some(platforms)})
            };
            item.as_object_mut()?.retain(|_,x|!x.is_null());
            Some(item)
        }).collect();
        if !items.is_empty() {
            out[key] = json!(items)
        }
    }
    out
}
pub fn mobile(bytes: &[u8]) -> Option<V> {
    let doc: V = serde_json::from_reader(StripComments::new(bytes)).ok()?;
    doc["settings"].as_object()?;
    let mut out = section(&doc);
    out["version"] = json!(
        doc["version"]
            .as_i64()
            .or_else(|| doc["version"].as_str()?.parse().ok())
            .unwrap_or(1)
    );
    for (k, v) in fields(&doc["operators"]) {
        let op = section(v);
        if !op["settings"].as_object()?.is_empty() {
            out["operators"][k.trim().to_ascii_lowercase()] = op
        }
    }
    for key in ["operator_codes", "operator_asns"] {
        for (k, v) in fields(&doc[key]) {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                out[key][k.trim()] = json!(s.to_ascii_lowercase())
            }
        }
    }
    let catalog = store(&doc["store"]);
    if catalog != json!({}) {
        out["store"] = catalog
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_fields_only() {
        let v = guest(
            &json!({"email_verify":"1","email_whitelist_enable":1,"email_whitelist_suffix":"a,b","secret":"private"}),
        );
        assert_eq!(v["data"]["is_email_verify"], 1);
        assert_eq!(v["data"]["email_whitelist_suffix"], json!(["a", "b"]));
        assert!(!v.to_string().contains("private"))
    }
    #[test]
    fn operator_and_store() {
        let v=mobile(br##"{ # comment
"settings":{"_note":1,"dns":{"list":[1,2]}},"operators":{" MCI ":{"force":true,"enabled":true}},
"store":{"apps":[{"url":"http://example.com","name":"bad"},{"url":"https://example.com/a#z","name":"ok"}]}}"##).unwrap();
        assert_eq!(v["settings"], json!({"list":[1,2]}));
        assert_eq!(
            v["operators"]["mci"],
            json!({"settings":{"enabled":true},"force":true})
        );
        assert_eq!(v["store"]["apps"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn invalid_document() {
        assert!(mobile(b"{}").is_none());
        assert!(mobile(b"{").is_none())
    }
}
