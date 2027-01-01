//! The music page for the signed-in account and for the server in Iran that keeps a copy, and the files both fetch
//! (PHP: `User/MusicController`, `Mirror/MusicController`, `Guest/MusicStreamController`).
//!
//! Every request here can be repeated without harm: the app may ask the panel's other address when an answer gets lost.

use super::api_staff_mirror::require_mirror_secret;
use crate::{
    http::fields::{Fields, ids},
    models::MusicTrack,
    services::{
        auth_api,
        music::{self, files, usage},
        pcre::{Pcre, re},
    },
};
use axum::{
    extract::Path as UrlPath,
    http::{HeaderMap, StatusCode},
};
use laravel::{abort, abort_with, http::File, prelude::*};
use serde_json::{Value, json};

/// A file is named after its content: whoever has it never has to ask again.
const FOR_GOOD: &str = "public, max-age=31536000, immutable";

/// The signed-in account and the music page's settings, if there is such a page.
async fn open(headers: &HeaderMap, fields: &Fields) -> laravel::Result<(u64, music::Settings)> {
    let user = account(headers, fields).await?;
    let settings = music::settings().await?;
    if !settings.enabled {
        return Err(abort_with(404, "موزیک در دسترس نیست"));
    }
    Ok((user, settings))
}

async fn account(headers: &HeaderMap, fields: &Fields) -> laravel::Result<u64> {
    let token = fields.get("auth_data").and_then(Value::as_str);
    Ok(auth_api::authenticate(headers, token).await?.user.id)
}

/// The list, or only what differs for this account when the app has revision `rev`.
pub async fn music_fetch(headers: HeaderMap, fields: Fields) -> laravel::Result<Response> {
    let user = account(&headers, &fields).await?;
    let page = music::page(user, &fields.text("rev")).await?;
    Ok(Response::new(format!(r#"{{"data":{page}}}"#)).with_header("Content-Type", "application/json"))
}

pub async fn music_lyrics(headers: HeaderMap, fields: Fields) -> laravel::Result<Json<Value>> {
    open(&headers, &fields).await?;
    Ok(Json(json!({ "data": music::lyrics(fields.id("id")).await? })))
}

/// Asks for one of today's downloads; the app fetches the file only when it is granted.
pub async fn music_download(headers: HeaderMap, fields: Fields) -> laravel::Result<Json<Value>> {
    let (user, settings) = open(&headers, &fields).await?;
    let id = fields.id("id");
    let there = MusicTrack::query()
        .filter(MusicTrack::id.eq(id) & MusicTrack::show.eq(true))
        .exists()
        .await?;
    if !there {
        return Err(abort_with(404, "این آهنگ دیگر در دسترس نیست"));
    }
    Ok(Json(json!({ "data": usage::download(user, id, &settings).await? })))
}

pub async fn music_played(headers: HeaderMap, fields: Fields) -> laravel::Result<Json<Value>> {
    let (user, _) = open(&headers, &fields).await?;
    let heard = match fields.get("ids") {
        Some(list @ (Value::Array(_) | Value::Object(_))) => ids(list),
        Some(one) => ids(&json!([one])),
        None => Vec::new(),
    };
    Ok(Json(json!({ "data": usage::played(user, &heard).await? })))
}

pub async fn music_like(headers: HeaderMap, fields: Fields) -> laravel::Result<Json<Value>> {
    let (user, _) = open(&headers, &fields).await?;
    usage::like(user, fields.id("id"), fields.yes("on")).await?;
    Ok(Json(json!({ "data": true })))
}

// ── The copy in Iran ───────────────────────────────────────────────────────

/// What the relay in Iran keeps a copy of, so that people there hear songs from a server in the country and the tunnel
/// carries each song once. Switched off for a while is no reason to fetch everything again later.
pub async fn mirror_music(headers: HeaderMap, fields: Fields) -> laravel::Result<Json<Value>> {
    require_mirror_secret(&headers).await?;
    let rev = music::settings().await?.rev;
    if fields.text("rev") == rev {
        return Ok(Json(json!({ "data": { "rev": rev } })));
    }
    Ok(Json(json!({ "data": { "rev": rev, "files": music::files().await? } })))
}

// ── Files ──────────────────────────────────────────────────────────────────

/// A song at `/music/t/<hash>.<format>`: the file, or the way to where a song without one streams from.
pub async fn music_song(UrlPath(file): UrlPath<String>) -> laravel::Result<Response> {
    let Some((hash, format)) = file
        .rsplit_once('.')
        .filter(|(hash, format)| re!(r"^[0-9a-f]{64}$").has(hash) && matches!(*format, "mp3" | "m4a"))
    else {
        return Err(abort(404));
    };
    if let Some(path) = files::find(&files::song_name(hash, format))? {
        let kind = if format == "m4a" { "audio/mp4" } else { "audio/mpeg" };
        let file = File::new(path).content_type(kind);
        return Ok(file.with_header("Cache-Control", FOR_GOOD).into_response());
    }
    let track = MusicTrack::first_where(MusicTrack::hash.eq(hash)).await?;
    let stream = track
        .and_then(|track| track.stream_url)
        .filter(|url| re!(r#"(?i)^https?://[^\s"'<>]+$"#).has(url))
        .ok_or_else(|| abort(404))?;
    Ok(Response::new("")
        .with_status(StatusCode::FOUND)
        .with_header("Location", stream)
        .with_header("Cache-Control", "public, max-age=300")
        .with_header("X-Robots-Tag", "noindex"))
}

/// A picture of a song or a section at `/music/c/<name>.jpg`.
pub async fn music_picture(UrlPath(file): UrlPath<String>) -> laravel::Result<Response> {
    if !re!(r"^[0-9a-f]{24,64}(?:-s)?\.jpg$").has(&file) {
        return Err(abort(404));
    }
    let path = files::find(&format!("c/{file}"))?.ok_or_else(|| abort(404))?;
    let file = File::new(path).content_type("image/jpeg");
    Ok(file.with_header("Cache-Control", FOR_GOOD).into_response())
}
