use crate::models::{
    AgentItem, AgentSource, AppBanner, AppCatalogItem, MusicDownload, MusicLike, MusicSection, MusicSectionTrack,
    MusicTrack, MusicUpload, Product, ProductDelivery, ProductItem, Subscription,
};
use crate::services::{access, settings};
use laravel::{
    crypt, db,
    http::client,
    model::{create, update},
    storage,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

// ── SSRF Guard for External Crawlers & Probes ──────────────────────────────

pub fn validate_public_https_url(raw: &str, allow_http: bool) -> laravel::Result<String> {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    let valid_scheme = lower.starts_with("https://") || (allow_http && lower.starts_with("http://"));
    if !valid_scheme || url.len() > 2048 || url.contains(char::is_whitespace) {
        return Err(laravel::abort_with(422, "نشانی اینترنتی معتبر نیست."));
    }
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let authority = after_scheme.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return Err(laravel::abort_with(422, "نشانی شامل اطلاعات کاربری مجاز نیست."));
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "127.0.0.1"
        || host == "::1"
        || host == "0.0.0.0"
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
        || host.starts_with("127.")
        || (host.starts_with("172.")
            && host
                .split('.')
                .nth(1)
                .and_then(|o| o.parse::<u8>().ok())
                .is_some_and(|n| (16..=31).contains(&n)))
    {
        return Err(laravel::abort_with(422, "دسترسی به نشانی داخلی یا خصوصی مجاز نیست."));
    }
    Ok(url.to_owned())
}

// ── Digital Products Store (Encrypted Inventory) ───────────────────────────

pub fn normalize_product_fields(raw: &Value) -> Vec<Value> {
    let Some(arr) = raw.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let label = obj.get("label").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if label.is_empty() {
            continue;
        }
        let mut key: String = obj
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
            .collect();
        if key.is_empty() {
            key = format!("f{}", out.len() + 1);
        }
        key.truncate(32);
        if !seen.insert(key.clone()) {
            continue;
        }
        let ftype = match obj.get("type").and_then(Value::as_str).unwrap_or("text") {
            "secret" => "secret",
            "date" => "date",
            "link" => "link",
            "note" => "note",
            _ => "text",
        };
        let secret = ftype == "secret" || obj.get("secret").and_then(Value::as_bool).unwrap_or(false);
        out.push(json!({
            "key": key,
            "label": label.chars().take(64).collect::<String>(),
            "type": ftype,
            "secret": secret,
        }));
        if out.len() >= 20 {
            break;
        }
    }
    out
}

pub fn seal_json(data: &Value) -> laravel::Result<String> {
    crypt::encrypt_string(&data.to_string()).map_err(|_| laravel::abort(500))
}

pub fn open_json(sealed: Option<&str>) -> Value {
    let Some(s) = sealed.filter(|s| !s.is_empty()) else {
        return json!({});
    };
    crypt::decrypt_string(s)
        .ok()
        .and_then(|plain| serde_json::from_str::<Value>(&plain).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn parse_product_import(fields: &[Value], text: &str) -> (Vec<Value>, Vec<usize>) {
    let keys: Vec<String> = fields
        .iter()
        .filter_map(|f| f.get("key").and_then(Value::as_str).map(ToOwned::to_owned))
        .collect();
    let mut units = Vec::new();
    let mut rejected = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut obj = Map::new();
        if line.starts_with('{') {
            if let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(line) {
                for k in &keys {
                    if let Some(v) = parsed
                        .get(k)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        obj.insert(k.clone(), Value::String(v.chars().take(2000).collect()));
                    }
                }
            }
        } else {
            let parts: Vec<&str> = line.split(['\t', '|']).collect();
            for (i, k) in keys.iter().enumerate() {
                if let Some(&val) = parts.get(i) {
                    let v = if i + 1 == keys.len() && parts.len() > keys.len() {
                        parts[i..].join("|")
                    } else {
                        val.to_owned()
                    };
                    let trimmed = v.trim();
                    if !trimmed.is_empty() {
                        obj.insert(k.clone(), Value::String(trimmed.chars().take(2000).collect()));
                    }
                }
            }
        }
        if obj.is_empty() {
            rejected.push(idx + 1);
        } else {
            units.push(Value::Object(obj));
        }
    }
    (units, rejected)
}

pub async fn product_stock_counts() -> laravel::Result<BTreeMap<u64, usize>> {
    let items = ProductItem::query().filter(ProductItem::status.eq(0_i32)).get().await?;
    let mut counts = BTreeMap::new();
    for item in items {
        *counts.entry(item.product_id).or_insert(0) += 1;
    }
    Ok(counts)
}

pub async fn product_list_for_user() -> laravel::Result<Vec<Value>> {
    let products = Product::query()
        .filter(Product::show.eq(true))
        .order_by(Product::sort.asc())
        .order_by(Product::id.asc())
        .get()
        .await?;
    let stocks = product_stock_counts().await?;
    Ok(products
        .into_iter()
        .map(|p| {
            let stock = if p.delivery_mode == "stock" {
                Some(*stocks.get(&p.id).unwrap_or(&0))
            } else {
                None
            };
            let in_stock = p.delivery_mode != "stock" || stock.unwrap_or(0) > 0;
            json!({
                "id": p.id,
                "name": p.name,
                "category": p.category,
                "description": p.description,
                "icon": p.icon,
                "price": p.price,
                "delivery_mode": p.delivery_mode,
                "fields": serde_json::from_str::<Value>(&p.fields_json).unwrap_or_else(|_| json!([])),
                "stock": stock,
                "in_stock": in_stock,
            })
        })
        .collect())
}

pub async fn delivery_view_for_order(order_id: u64, user_id: Option<u64>) -> laravel::Result<Option<Value>> {
    let Some(del) = ProductDelivery::first_where(ProductDelivery::order_id.eq(order_id as i64)).await? else {
        return Ok(None);
    };
    if let Some(uid) = user_id
        && del.user_id != uid
    {
        return Err(laravel::abort_with(403, "دسترسی غیرمجاز"));
    }
    let prod = Product::find(del.product_id).await?;
    let fields: Value = prod
        .as_ref()
        .and_then(|p| serde_json::from_str(&p.fields_json).ok())
        .unwrap_or_else(|| json!([]));
    Ok(Some(json!({
        "id": del.id,
        "order_id": del.order_id,
        "product_id": del.product_id,
        "product_name": prod.map(|p| p.name).unwrap_or_default(),
        "status": del.status,
        "delivered_at": del.delivered_at,
        "fields": fields,
        "data": open_json(del.sealed_data.as_deref()),
    })))
}

// ── Managed App Store & Banners ────────────────────────────────────────────

pub fn validate_banner_link(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with("https://")
        || s.starts_with("#/")
        || (s.starts_with("product:") && s[8..].bytes().all(|b| b.is_ascii_digit()))
        || (s.starts_with("category:")
            && !s[9..].is_empty()
            && s[9..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    {
        Some(s.to_owned())
    } else {
        None
    }
}

pub async fn appstore_catalog_json(include_hidden: bool) -> laravel::Result<Value> {
    let mut bq = AppBanner::query();
    let mut aq = AppCatalogItem::query();
    if !include_hidden {
        bq = bq.filter(AppBanner::show.eq(true));
        aq = aq.filter(AppCatalogItem::show.eq(true));
    }
    let banners = bq
        .order_by(AppBanner::sort.asc())
        .order_by(AppBanner::id.asc())
        .get()
        .await?;
    let apps = aq
        .order_by(AppCatalogItem::sort.asc())
        .order_by(AppCatalogItem::id.asc())
        .get()
        .await?;

    let mut categories: BTreeMap<String, (String, Vec<Value>)> = BTreeMap::new();
    let mut apps_json = Vec::new();
    for a in &apps {
        let item = json!({
            "id": a.id,
            "slug": a.slug,
            "category": a.category,
            "category_title": a.category_title,
            "name": a.name,
            "description": a.description,
            "icon": a.icon,
            "download_url": a.download_url,
            "downloadUrl": a.download_url,
            "urls": serde_json::from_str::<Value>(&a.urls_json).unwrap_or_else(|_| json!({})),
            "version": a.version,
            "size": a.size,
            "platforms": serde_json::from_str::<Value>(&a.platforms_json).unwrap_or_else(|_| json!([])),
            "external": a.external,
            "show": a.show,
            "enabled": a.show,
            "sort": a.sort,
            "order": a.sort,
        });
        apps_json.push(item.clone());
        let entry = categories
            .entry(a.category.clone())
            .or_insert_with(|| (a.category_title.clone(), Vec::new()));
        entry.1.push(item);
    }
    let banners_json: Vec<Value> = banners
        .iter()
        .map(|b| {
            json!({
                "id": b.id,
                "title": b.title,
                "description": "",
                "badge": "",
                "color": "",
                "image_url": b.image_url,
                "image": b.image_url,
                "link_url": b.link_url,
                "link": b.link_url.clone().unwrap_or_default(),
                "show": b.show,
                "enabled": b.show,
                "sort": b.sort,
                "order": b.sort,
            })
        })
        .collect();
    let cat_list: Vec<Value> = categories
        .into_iter()
        .map(|(id, (title, items))| json!({ "id": id, "title": title, "apps": items }))
        .collect();
    Ok(json!({
        "banners": banners_json,
        "categories": cat_list,
        "apps": apps_json,
    }))
}

pub async fn probe_external_url(raw_url: &str) -> laravel::Result<Value> {
    let url = validate_public_https_url(raw_url, true)?;
    let resp = client::head(&url)
        .await
        .map_err(|_| laravel::abort_with(502, "بررسی نشانی ممکن نشد."))?;
    let status = resp.status().as_u16();
    let content_type = resp.header("content-type").unwrap_or("").to_owned();
    let size = resp
        .header("content-length")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let filename = url
        .split('?')
        .next()
        .unwrap_or(&url)
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_owned();
    let version = extract_version_hint(&filename);
    Ok(json!({
        "url": url,
        "status": status,
        "reachable": (200..400).contains(&status),
        "content_type": content_type,
        "size": size,
        "filename": filename,
        "version": version,
        "ephemeral": url.contains("download.php"),
    }))
}

pub fn extract_version_hint(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut dots = 0;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            if dots >= 1 {
                let candidate = text[start..i].trim_matches('.');
                if candidate.contains('.') && candidate.len() <= 24 {
                    return candidate.to_owned();
                }
            }
        } else {
            i += 1;
        }
    }
    String::new()
}

// ── Music Library & Zero-Disk Streaming ────────────────────────────────────

pub async fn music_settings() -> laravel::Result<Value> {
    let enabled = settings::get_bool("music_enabled", true).await?;
    let daily_limit = settings::get_i64("music_daily_limit", 10).await?.clamp(0, 1000);
    let active_only = settings::get_bool("music_active_only", false).await?;
    let hosts_raw = settings::get_or("music_hosts", "").await?;
    let hosts: Vec<String> = hosts_raw
        .split(|c: char| c.is_whitespace() || c == ',' || c == '،')
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
        .map(|s| s.trim_end_matches('/').to_owned())
        .take(5)
        .collect();
    let rev = settings::get_or("music_rev", "1").await?;
    Ok(json!({
        "enabled": enabled,
        "daily_limit": daily_limit,
        "active_only": active_only,
        "hosts": hosts,
        "rev": rev,
    }))
}

pub async fn bump_music_rev() -> laravel::Result<String> {
    let rev = Uuid::new_v4().simple().to_string()[..12].to_owned();
    settings::set("music_rev", &rev).await?;
    Ok(rev)
}

pub async fn music_catalogue_for_user(user_id: u64, client_rev: Option<&str>) -> laravel::Result<Value> {
    let cfg = music_settings().await?;
    let rev = cfg["rev"].as_str().unwrap_or("1").to_owned();
    let now = laravel::now().timestamp().as_second();
    let tehran_day = (now + 12600) - (now + 12600) % 86400;
    let downloads_today = MusicDownload::query()
        .filter(MusicDownload::user_id.eq(user_id) & MusicDownload::day.eq(tehran_day))
        .get()
        .await?
        .len() as i64;
    let liked_ids: Vec<u64> = MusicLike::query()
        .filter(MusicLike::user_id.eq(user_id))
        .get()
        .await?
        .into_iter()
        .map(|l| l.track_id)
        .collect();
    let limit = cfg["daily_limit"].as_i64().unwrap_or(10);

    if client_rev == Some(rev.as_str()) {
        return Ok(json!({
            "unchanged": true,
            "rev": rev,
            "enabled": cfg["enabled"],
            "daily_limit": limit,
            "remaining_downloads": (limit - downloads_today).max(0),
            "liked": liked_ids,
            "hosts": cfg["hosts"],
        }));
    }

    let tracks = MusicTrack::query()
        .filter(MusicTrack::show.eq(true))
        .order_by(MusicTrack::id.desc())
        .get()
        .await?;
    let shown_ids: BTreeSet<u64> = tracks.iter().map(|t| t.id).collect();
    let links = MusicSectionTrack::query()
        .order_by(MusicSectionTrack::sort.asc())
        .order_by(MusicSectionTrack::track_id.asc())
        .get()
        .await?;
    let mut section_tracks: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for link in links {
        if shown_ids.contains(&link.track_id) {
            section_tracks.entry(link.section_id).or_default().push(link.track_id);
        }
    }
    let sections = MusicSection::query()
        .filter(MusicSection::show.eq(true))
        .order_by(MusicSection::sort.asc())
        .order_by(MusicSection::id.asc())
        .get()
        .await?;
    let section_rows: Vec<Value> = sections
        .into_iter()
        .filter_map(|s| {
            let list = section_tracks.remove(&s.id)?;
            Some(json!({
                "id": s.id,
                "name": s.name,
                "icon": s.icon,
                "image": s.image,
                "color": s.color,
                "tracks": list,
            }))
        })
        .collect();
    let track_rows: Vec<Value> = tracks
        .into_iter()
        .map(|t| {
            let mut row = json!({
                "id": t.id,
                "title": t.title,
                "artist": t.artist,
                "album": t.album,
                "file": format!("{}.{}", t.hash, t.format),
                "size": t.size,
                "duration": t.duration,
                "cover": t.cover,
                "color": t.color,
                "lyrics": t.lyrics.as_deref().is_some_and(|l| !l.trim().is_empty()),
                "added": t.created_at.as_second(),
            });
            if let Some(stream) = t.stream_url.filter(|s| !s.is_empty()) {
                row["stream_url"] = json!(stream);
            }
            row
        })
        .collect();

    Ok(json!({
        "unchanged": false,
        "rev": rev,
        "enabled": cfg["enabled"],
        "daily_limit": limit,
        "remaining_downloads": (limit - downloads_today).max(0),
        "liked": liked_ids,
        "hosts": cfg["hosts"],
        "sections": section_rows,
        "tracks": track_rows,
    }))
}

pub async fn record_music_download(user_id: u64, track_id: u64) -> laravel::Result<Value> {
    let cfg = music_settings().await?;
    if !cfg["enabled"].as_bool().unwrap_or(true) {
        return Err(laravel::abort_with(403, "بخش موزیک غیرفعال است."));
    }
    let limit = cfg["daily_limit"].as_i64().unwrap_or(10);
    if limit <= 0 {
        return Err(laravel::abort_with(403, "دانلود موزیک غیرفعال است."));
    }
    if cfg["active_only"].as_bool().unwrap_or(false) {
        let active = Subscription::first_where(Subscription::user_id.eq(user_id))
            .await?
            .is_some_and(|s| access::active(&s));
        if !active {
            return Err(laravel::abort_with(403, "برای دانلود باید اشتراک فعال داشته باشید."));
        }
    }
    let now = laravel::now().timestamp().as_second();
    let tehran_day = (now + 12600) - (now + 12600) % 86400;
    let count = MusicDownload::query()
        .filter(MusicDownload::user_id.eq(user_id) & MusicDownload::day.eq(tehran_day))
        .get()
        .await?
        .len() as i64;
    if count >= limit {
        return Err(laravel::abort_with(429, "سقف دانلود روزانه شما تکمیل شده است."));
    }
    let mut track = MusicTrack::find_or_fail(track_id).await?;
    create!(MusicDownload {
        user_id,
        track_id,
        day: tehran_day,
    })
    .await?;
    let dc = track.download_count + 1;
    update!(track { download_count: dc }).await?;
    Ok(json!({
        "allowed": true,
        "remaining": (limit - count - 1).max(0),
        "url": track.stream_url.unwrap_or_else(|| format!("/music/t/{}.{}", track.hash, track.format)),
    }))
}

pub async fn begin_music_upload(
    user_id: u64,
    filename: &str,
    format: &str,
    total_size: i64,
) -> laravel::Result<MusicUpload> {
    let fmt = format.trim().to_ascii_lowercase();
    if !matches!(fmt.as_str(), "mp3" | "m4a") || !(1..=104_857_600).contains(&total_size) {
        return Err(laravel::abort_with(422, "فرمت (mp3/m4a) یا حجم فایل معتبر نیست."));
    }
    let upload_id = Uuid::new_v4().simple().to_string();
    let temp_path = format!("music_uploads/{upload_id}.{fmt}");
    storage::put(&temp_path, Vec::<u8>::new()).await?;
    create!(MusicUpload {
        upload_id: &upload_id,
        user_id,
        filename: &filename.chars().take(180).collect::<String>(),
        format: &fmt,
        total_size,
        received_size: 0_i64,
        status: "open",
        temp_path: &temp_path,
    })
    .await
}

pub async fn append_music_piece(upload_id: &str, bytes: &[u8]) -> laravel::Result<i64> {
    let mut up = MusicUpload::first_where(MusicUpload::upload_id.eq(upload_id))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "آپلود یافت نشد."))?;
    if up.status != "open" {
        return Err(laravel::abort_with(422, "وضعیت آپلود باز نیست."));
    }
    let mut current = storage::get(&up.temp_path)
        .await
        .map(|b| b.as_ref().to_vec())
        .unwrap_or_default();
    if current.len() + bytes.len() > 104_857_600 {
        return Err(laravel::abort_with(422, "حجم فایل از حد مجاز بیشتر است."));
    }
    current.extend_from_slice(bytes);
    let received = current.len() as i64;
    storage::put(&up.temp_path, current).await?;
    update!(up {
        received_size: received
    })
    .await?;
    Ok(received)
}

pub async fn finish_music_upload(
    upload_id: &str,
    title: &str,
    artist: &str,
    album: &str,
) -> laravel::Result<MusicTrack> {
    let mut up = MusicUpload::first_where(MusicUpload::upload_id.eq(upload_id))
        .await?
        .ok_or_else(|| laravel::abort_with(404, "آپلود یافت نشد."))?;
    let bytes = storage::get(&up.temp_path)
        .await
        .map(|b| b.as_ref().to_vec())
        .unwrap_or_default();
    let parsed_tags = crate::services::media_meta::parse_audio_bytes(&bytes, title);
    let final_title = if title.trim().is_empty() {
        parsed_tags.title.unwrap_or_else(|| "قطعه بدون نام".into())
    } else {
        title.trim().to_owned()
    };
    let final_artist = if artist.trim().is_empty() {
        parsed_tags.artist.unwrap_or_default()
    } else {
        artist.trim().to_owned()
    };
    let final_album = if album.trim().is_empty() {
        parsed_tags.album.unwrap_or_default()
    } else {
        album.trim().to_owned()
    };
    let hash_hex = hex_sha256(&bytes);
    let final_path = format!("music/t/{hash_hex}.{}", up.format);
    storage::put(&final_path, bytes.clone()).await?;
    let _ = storage::delete(&up.temp_path).await;
    update!(up { status: "finished" }).await?;
    let track = if let Some(existing) = MusicTrack::first_where(MusicTrack::hash.eq(&hash_hex)).await? {
        existing
    } else {
        create!(MusicTrack {
            title: &final_title,
            artist: &final_artist,
            album: &final_album,
            hash: &hash_hex,
            format: &up.format,
            size: bytes.len() as i64,
            duration: parsed_tags.duration,
            cover: None::<String>,
            color: None::<String>,
            lyrics: parsed_tags.lyrics.as_deref(),
            stream_url: None::<String>,
            show: true,
            play_count: 0_i64,
            like_count: 0_i64,
            download_count: 0_i64,
        })
        .await?
    };
    bump_music_rev().await?;
    Ok(track)
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

// ── Music & App AI Agents (AgentBrain + Local LLM + Binary Inspection) ─────

pub async fn agent_load_brain(kind: &str) -> laravel::Result<Value> {
    let key = if kind == "apps" || kind == "app" {
        "agent_brain_app"
    } else {
        "agent_brain_music"
    };
    let raw = settings::get_or(key, r#"{"v":2,"yes":0,"no":0,"f":{}}"#).await?;
    Ok(serde_json::from_str(&raw).unwrap_or_else(|_| json!({ "v": 2, "yes": 0, "no": 0, "f": {} })))
}

pub async fn agent_learn(kind: &str, title: &str, url: &str, approved: bool) -> laravel::Result<()> {
    let key = if kind == "apps" || kind == "app" {
        "agent_brain_app"
    } else {
        "agent_brain_music"
    };
    let brain = agent_load_brain(kind).await?;
    let next = crate::services::media_meta::update_brain_model(brain, title, url, approved);
    settings::set(key, next.to_string()).await
}

pub async fn agent_model_status() -> laravel::Result<Value> {
    let state = settings::get_or("agent_model_state", "disabled").await?;
    let model = settings::get_or("agent_model_choice", "auto").await?;
    let endpoint = settings::get_or("agent_model_endpoint", "").await?;
    let resources = crate::services::media_meta::host_resources_json();
    let brain_music = agent_load_brain("music").await?;
    let brain_app = agent_load_brain("apps").await?;
    Ok(json!({
        "state": state,
        "model": model,
        "endpoint": endpoint,
        "supported_models": ["auto", "qwen3-0.6b", "qwen3-1.7b", "qwen3-4b", "0.6B", "1.7B", "4B", "8B"],
        "ready": matches!(state.as_str(), "installed" | "ready"),
        "resources": resources,
        "brain": {
            "music": { "yes": brain_music["yes"], "no": brain_music["no"] },
            "apps": { "yes": brain_app["yes"], "no": brain_app["no"] },
        }
    }))
}

pub async fn agent_model_update(action: &str, model: &str, endpoint: Option<&str>) -> laravel::Result<Value> {
    if !matches!(action, "install" | "disable" | "remove" | "ready" | "configure") {
        return Err(laravel::abort_with(422, "عملیات مدل معتبر نیست."));
    }
    if !matches!(
        model,
        "auto" | "qwen3-0.6b" | "qwen3-1.7b" | "qwen3-4b" | "0.6B" | "1.7B" | "4B" | "8B"
    ) {
        return Err(laravel::abort_with(422, "مدل انتخابی معتبر نیست."));
    }
    let next_state = match action {
        "install" => "pending",
        "ready" => "ready",
        "configure" => {
            if endpoint.map(|s| !s.trim().is_empty()).unwrap_or(false) {
                "ready"
            } else {
                "disabled"
            }
        }
        "disable" => "disabled",
        _ => "removed",
    };
    settings::set("agent_model_state", next_state).await?;
    settings::set("agent_model_choice", model).await?;
    if let Some(ep) = endpoint {
        settings::set("agent_model_endpoint", ep.trim()).await?;
    }
    agent_model_status().await
}

async fn llm_enrich_candidate(kind: &str, url: &str, raw_name: &str, context_snippet: &str) -> Option<Value> {
    let state = settings::get_or("agent_model_state", "disabled").await.ok()?;
    if !matches!(state.as_str(), "ready" | "installed") {
        return None;
    }
    let endpoint = settings::get_or("agent_model_endpoint", "").await.ok()?;
    let trimmed = endpoint.trim();
    if trimmed.is_empty() || !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return None;
    }
    let model = settings::get_or("agent_model_choice", "qwen3-1.7b").await.ok()?;
    let prompt = format!(
        "Extract clean JSON metadata for this {kind} link.\nURL: {url}\nRawName: {raw_name}\nContext: {}\nReturn strictly JSON object with keys: title, artist_or_pkg, version, description.",
        context_snippet.chars().take(600).collect::<String>()
    );
    let resp = client::post(trimmed)
        .json(json!({
            "model": model,
            "temperature": 0.1,
            "messages": [
                { "role": "system", "content": "You output only compact JSON without markdown fences." },
                { "role": "user", "content": prompt }
            ]
        }))
        .accept_json()
        .await
        .ok()?;
    if !resp.successful() {
        return None;
    }
    let body: Value = resp.json().ok()?;
    let content = body.pointer("/choices/0/message/content").and_then(Value::as_str)?;
    let start = content.find('{')?;
    let end = content.rfind('}')?;
    serde_json::from_str::<Value>(&content[start..=end]).ok()
}

pub async fn agent_test_source(kind: &str, address: &str) -> laravel::Result<Value> {
    let url = validate_public_https_url(address, true)?;
    let resp = client::get(&url)
        .await
        .map_err(|_| laravel::abort_with(502, "دریافت صفحه منبع ممکن نشد."))?;
    let status = resp.status().as_u16();
    let body = resp.text();
    let links = extract_candidate_links(&body, kind);
    Ok(json!({
        "url": url,
        "status": status,
        "ok": (200..400).contains(&status),
        "found": links.len(),
        "samples": links.into_iter().take(10).collect::<Vec<_>>(),
    }))
}

fn extract_candidate_links(html: &str, kind: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    for part in html.split("http") {
        let candidate_raw = format!("http{part}");
        let end = candidate_raw
            .find(['"', '\'', '<', '>', ' ', '\n', '\r', ')'])
            .unwrap_or(candidate_raw.len());
        let url = &candidate_raw[..end];
        let lower = url.to_ascii_lowercase();
        let is_match = if kind == "apps" {
            lower.ends_with(".apk") || lower.ends_with(".exe") || lower.ends_with(".msi")
        } else {
            lower.ends_with(".mp3") || lower.ends_with(".m4a")
        };
        if is_match && seen.insert(url.to_owned()) {
            found.push(url.to_owned());
            if found.len() >= 50 {
                break;
            }
        }
    }
    found
}

pub async fn agent_run_source(source_id: u64) -> laravel::Result<usize> {
    let mut src = AgentSource::find_or_fail(source_id).await?;
    let now = laravel::now().timestamp().as_second();
    let url = validate_public_https_url(&src.address, true)?;
    let resp = client::get(&url).await;
    let body = match resp {
        Ok(r) if r.successful() => r.text().into_owned(),
        Ok(r) => {
            let msg = format!("HTTP {}", r.status().as_u16());
            update!(src {
                last_run_at: Some(now),
                last_error: Some(msg),
            })
            .await?;
            return Ok(0);
        }
        Err(e) => {
            let msg = e.to_string();
            update!(src {
                last_run_at: Some(now),
                last_error: Some(msg),
            })
            .await?;
            return Ok(0);
        }
    };
    let links = extract_candidate_links(&body, &src.kind);
    let brain = agent_load_brain(&src.kind).await?;
    let min_score = settings::get_i64("agent_min_score", 65).await? as i32;
    let mut added = 0;
    for link in links.into_iter().take(src.per_day.max(1) as usize) {
        if AgentItem::first_where(AgentItem::url.eq(&link)).await?.is_some() {
            continue;
        }
        let filename = link.rsplit('/').next().unwrap_or("item");
        let (mut name, mut artist_or_pkg) = if src.kind == "apps" {
            let clean = filename
                .trim_end_matches(".apk")
                .trim_end_matches(".exe")
                .trim_end_matches(".msi")
                .replace(['-', '_'], " ");
            (clean, String::new())
        } else {
            let (t, a) = crate::services::media_meta::parse_audio_filename(filename);
            (t.unwrap_or_else(|| filename.to_owned()), a.unwrap_or_default())
        };
        let mut version = extract_version_hint(filename);
        let mut meta = json!({});

        if let Some(llm) = llm_enrich_candidate(&src.kind, &link, &name, &body).await {
            if let Some(t) = llm
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                name = t.trim().to_owned();
            }
            if let Some(a) = llm
                .get("artist_or_pkg")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                artist_or_pkg = a.trim().to_owned();
            }
            if let Some(v) = llm
                .get("version")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                version = v.trim().to_owned();
            }
            meta["llm"] = llm;
        }

        let norm_kind = if src.kind == "apps" { "app" } else { "music" };
        let blocked = crate::services::media_meta::check_mod_block(norm_kind, &format!("{name} {link}"));
        let (score, reasons) =
            crate::services::media_meta::score_with_brain(norm_kind, &brain, &name, &link, !artist_or_pkg.is_empty());
        meta["reasons"] = json!(reasons);

        let should_auto = src.auto && blocked.is_none() && score >= min_score;
        let state = if blocked.is_some() {
            "refused"
        } else if should_auto {
            "accepted"
        } else {
            "waiting"
        };
        let note = blocked.unwrap_or("");
        let item = create!(AgentItem {
            source_id: src.id,
            kind: &src.kind,
            url: &link,
            name: &name.chars().take(120).collect::<String>(),
            artist_or_pkg: &artist_or_pkg.chars().take(120).collect::<String>(),
            version: &version,
            state,
            score,
            note,
            meta_json: &meta.to_string(),
            published_ref: None::<String>,
        })
        .await?;
        if should_auto {
            let _ = publish_agent_item(item.id, None).await;
        }
        added += 1;
    }
    update!(src {
        last_run_at: Some(now),
        last_error: None::<String>,
    })
    .await?;
    Ok(added)
}

pub async fn publish_agent_item(item_id: u64, overrides: Option<&Value>) -> laravel::Result<Value> {
    let mut item = AgentItem::find_or_fail(item_id).await?;
    let name = overrides
        .and_then(|o| o.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&item.name)
        .to_owned();
    let version = overrides
        .and_then(|o| o.get("version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&item.version)
        .to_owned();
    let desc = overrides
        .and_then(|o| o.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let published_ref = if item.kind == "apps" {
        let slug_base: String = name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slug = format!("{}-{}", slug_base.trim_matches('-'), item.id);
        let category =
            if item.url.to_ascii_lowercase().ends_with(".exe") || item.url.to_ascii_lowercase().ends_with(".msi") {
                "windows"
            } else {
                "android"
            };
        let app = create!(AppCatalogItem {
            slug: &slug,
            category,
            category_title: if category == "windows" {
                "ویندوز"
            } else {
                "اندروید"
            },
            name: &name,
            description: &desc,
            icon: None::<String>,
            download_url: &item.url,
            urls_json: "{}",
            version: &version,
            size: "",
            platforms_json: &json!([category]).to_string(),
            external: true,
            show: true,
            sort: 0_i32,
        })
        .await?;
        format!("app:{}", app.id)
    } else {
        let hash = hex_sha256(item.url.as_bytes());
        let format = if item.url.to_ascii_lowercase().ends_with(".m4a") {
            "m4a"
        } else {
            "mp3"
        };
        let track = if let Some(existing) = MusicTrack::first_where(MusicTrack::hash.eq(&hash)).await? {
            existing
        } else {
            create!(MusicTrack {
                title: &name,
                artist: &item.artist_or_pkg,
                album: "",
                hash: &hash,
                format,
                size: 0_i64,
                duration: 0_i32,
                cover: None::<String>,
                color: None::<String>,
                lyrics: None::<String>,
                stream_url: Some(item.url.clone()),
                show: true,
                play_count: 0_i64,
                like_count: 0_i64,
                download_count: 0_i64,
            })
            .await?
        };
        if let Some(secs) = overrides.and_then(|o| o.get("sections")).and_then(Value::as_array) {
            for s in secs {
                if let Some(sid) = s.as_u64()
                    && MusicSectionTrack::query()
                        .filter(MusicSectionTrack::section_id.eq(sid) & MusicSectionTrack::track_id.eq(track.id))
                        .first()
                        .await?
                        .is_none()
                {
                    let _ = create!(MusicSectionTrack {
                        section_id: sid,
                        track_id: track.id,
                        sort: 0_i32,
                    })
                    .await;
                }
            }
        }
        bump_music_rev().await?;
        format!("track:{}", track.id)
    };
    let kind_owned = item.kind.clone();
    let url_owned = item.url.clone();
    update!(item {
        name: &name,
        version: &version,
        state: "accepted",
        published_ref: Some(published_ref.clone()),
    })
    .await?;
    let _ = agent_learn(&kind_owned, &name, &url_owned, true).await;
    Ok(json!({ "id": item.id, "published_ref": published_ref }))
}

/// Foreign-key safe deletion of a music track plus its section links, downloads, likes, and local file.
pub async fn drop_music_track(id: u64) -> laravel::Result<()> {
    let track = MusicTrack::find(id).await?;
    if let Some(t) = track {
        if t.stream_url.is_none() {
            let local_path = format!("music/t/{}.{}", t.hash, t.format);
            let _ = storage::delete(&local_path).await;
        }
        db::transaction(async |_| {
            let _ = MusicSectionTrack::query()
                .filter(MusicSectionTrack::track_id.eq(id))
                .delete()
                .await;
            let _ = MusicDownload::query()
                .filter(MusicDownload::track_id.eq(id))
                .delete()
                .await;
            let _ = MusicLike::query().filter(MusicLike::track_id.eq(id)).delete().await;
            MusicTrack::query().filter(MusicTrack::id.eq(id)).delete().await?;
            Ok(())
        })
        .await?;
        bump_music_rev().await?;
    }
    Ok(())
}
