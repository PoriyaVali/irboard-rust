//! The music page of the app: sections the admin makes, the songs in them, and its few settings (PHP: `MusicLibrary`;
//! see `docs/music.md` there).
//!
//! The app keeps the whole list and asks for it with the revision it has. Any change an admin makes gives the list a
//! new revision, so a new song is there the next time the app looks, and an app that is up to date costs a few hundred
//! bytes.

pub mod files;
pub mod tags;
pub mod usage;

use crate::{
    models::MusicTrack,
    services::{
        pcre::{Pcre, filled, re},
        settings,
    },
};
use laravel::{cache, db, db::FromRow, time::ToSpan};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

pub const MAX_LIMIT: i64 = 1000;

const TOP_DAYS: i64 = 30;
const TOP_SONGS: i64 = 50;

/// What the admin set.
#[derive(Debug, Clone)]
pub struct Settings {
    pub enabled: bool,
    /// Songs one account may download in a day; 0 turns downloading off.
    pub daily_limit: i64,
    /// Downloading needs a live subscription; playing never does.
    pub active_only: bool,
    /// Other addresses that serve the same files, asked before the panel's own: the songs can move without a new
    /// version of the app.
    pub hosts: Vec<String>,
    pub rev: String,
}

pub async fn settings() -> laravel::Result<Settings> {
    Ok(Settings {
        enabled: settings::get_bool("music_enabled", true).await?,
        daily_limit: settings::get_i64("music_daily_limit", 10).await?.clamp(0, MAX_LIMIT),
        active_only: settings::get_bool("music_active_only", false).await?,
        hosts: hosts(&settings::get_or("music_hosts", "").await?),
        rev: settings::get_or("music_rev", "0").await?,
    })
}

/// The https addresses in [text], one per line or separated by commas.
pub fn hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = re!(r"[\s,،]+")
        .cut(text)
        .into_iter()
        .filter(|host| re!(r"(?i)^https://[a-z0-9.-]+(?::[0-9]{1,5})?(?:/[A-Za-z0-9/_.~-]*)?$").has(host))
        .take(5)
        .map(|host| host.trim_end_matches('/').to_owned())
        .collect();
    let mut seen = std::collections::HashSet::new();
    hosts.retain(|host| seen.insert(host.clone()));
    hosts
}

/// Something an app shows is different: the list gets a new revision.
pub async fn changed() -> laravel::Result<()> {
    settings::set("music_rev", &uuid::Uuid::new_v4().simple().to_string()[..12]).await
}

// ── What the app shows ─────────────────────────────────────────────────────

/// The music page for an account whose app has revision [rev]: the whole list, or only what differs for this account.
pub async fn page(user: u64, rev: &str) -> laravel::Result<String> {
    let settings = settings().await?;
    if !settings.enabled {
        return Ok(r#"{"enabled":false}"#.to_owned());
    }
    let mut page = json!({
        "enabled": true,
        "rev": settings.rev,
        "hosts": settings.hosts,
        "quota": usage::quota(user, &settings).await?,
        "liked": usage::liked(user).await?,
        "top": top(&settings.rev).await?,
    })
    .to_string();
    if rev != settings.rev {
        page.pop();
        page = format!("{page},{}}}", catalogue(&settings.rev).await?);
    }
    Ok(page)
}

#[derive(Serialize)]
struct Section {
    id: u64,
    name: String,
    icon: Option<String>,
    image: Option<String>,
    color: Option<String>,
    tracks: Vec<u64>,
}

#[derive(Serialize)]
struct Song {
    id: u64,
    title: String,
    artist: Option<String>,
    album: Option<String>,
    file: String,
    size: i64,
    duration: i64,
    cover: Option<String>,
    color: Option<String>,
    lyrics: bool,
    added: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_url: Option<String>,
}

#[derive(FromRow)]
struct SongRow {
    id: u64,
    title: String,
    artist: String,
    album: String,
    hash: String,
    format: String,
    size: i64,
    duration: i64,
    cover: Option<String>,
    color: Option<String>,
    sung: bool,
    stream_url: Option<String>,
    added: i64,
}

#[derive(FromRow)]
struct SectionRow {
    id: u64,
    name: String,
    icon: String,
    image: Option<String>,
    color: Option<String>,
}

/// The songs of each section, in their order.
async fn links() -> laravel::Result<Vec<(u64, u64)>> {
    db::query!("SELECT section_id, track_id FROM music_section_tracks ORDER BY sort, track_id")
        .select_as::<(u64, u64)>()
        .await
}

/// Sections and songs people may see, as the app keeps them: the fields `sections` and `tracks` of an answer.
async fn catalogue(rev: &str) -> laravel::Result<String> {
    cache::remember(&format!("music_catalogue_{rev}"), 1.hour(), async || {
        let rows = db::query!(
            "SELECT id, title, artist, album, hash, format, size, duration, cover, color, lyrics IS NOT NULL AS sung, \
             stream_url, CAST(strftime('%s', created_at) AS INTEGER) AS added \
             FROM music_tracks WHERE show ORDER BY created_at DESC, id DESC"
        )
        .select_as::<SongRow>()
        .await?;
        let shown: std::collections::HashSet<u64> = rows.iter().map(|song| song.id).collect();
        let mut inside: HashMap<u64, Vec<u64>> = HashMap::new();
        for (section, track) in links().await? {
            if shown.contains(&track) {
                inside.entry(section).or_default().push(track);
            }
        }
        let sections: Vec<Section> =
            db::query!("SELECT id, name, icon, image, color FROM music_sections WHERE show ORDER BY sort, id")
                .select_as::<SectionRow>()
                .await?
                .into_iter()
                .filter_map(|section| {
                    // One with nothing to play would open an empty page.
                    let tracks = inside.remove(&section.id)?;
                    Some(Section {
                        id: section.id,
                        name: section.name,
                        icon: filled(section.icon),
                        image: section.image,
                        color: section.color,
                        tracks,
                    })
                })
                .collect();
        let tracks: Vec<Song> = rows
            .into_iter()
            .map(|song| Song {
                file: files::song_name(&song.hash, &song.format),
                id: song.id,
                title: song.title,
                artist: filled(song.artist),
                album: filled(song.album),
                size: song.size,
                duration: song.duration,
                cover: song.cover,
                color: song.color,
                lyrics: song.sung,
                added: song.added,
                stream_url: song.stream_url.and_then(filled),
            })
            .collect();
        Ok::<_, laravel::Error>(format!(
            r#""sections":{},"tracks":{}"#,
            serde_json::to_string(&sections)?,
            serde_json::to_string(&tracks)?
        ))
    })
    .await
}

/// The songs played most in the last month, most played first.
async fn top(rev: &str) -> laravel::Result<Vec<u64>> {
    cache::remember(&format!("music_top_{rev}"), 10.minutes(), async || {
        let day = usage::day(usage::now() - TOP_DAYS * usage::DAY);
        db::query!(
            "SELECT d.track_id FROM music_days d JOIN music_tracks t ON t.id = d.track_id AND t.show \
             WHERE d.day > {day} GROUP BY d.track_id HAVING sum(d.plays) > 0 \
             ORDER BY sum(d.plays) DESC, d.track_id DESC LIMIT {TOP_SONGS}"
        )
        .select_as::<u64>()
        .await
    })
    .await
}

pub async fn lyrics(id: u64) -> laravel::Result<Option<String>> {
    let track = MusicTrack::query()
        .filter(MusicTrack::id.eq(id) & MusicTrack::show.eq(true))
        .first()
        .await?;
    Ok(track.and_then(|track| track.lyrics))
}

/// Every local file an app may ask for, with its size, for the copy kept in Iran.
pub async fn files() -> laravel::Result<BTreeMap<String, i64>> {
    let songs = db::query!("SELECT hash, format, size, coalesce(stream_url, '') != '' FROM music_tracks WHERE show")
        .select_as::<(String, String, i64, bool)>()
        .await?;
    let pictures = db::query!(
        "SELECT cover FROM music_tracks WHERE show AND cover IS NOT NULL \
         UNION SELECT image FROM music_sections WHERE show AND image IS NOT NULL"
    )
    .select_as::<String>()
    .await?;
    let mut found = BTreeMap::new();
    for (hash, format, size, streams) in songs {
        let name = files::song_name(&hash, &format);
        // A song that only streams has no file to mirror.
        if !streams || files::find(&name)?.is_some() {
            found.insert(name, size);
        }
    }
    for picture in pictures {
        for name in [files::small(&picture), picture] {
            if let Some(size) = files::size(&name)?.filter(|size| *size > 0) {
                found.insert(name, size);
            }
        }
    }
    Ok(found)
}

/// Whether [value] is a number PHP would take for a count of songs a day.
pub fn limit(value: &Value) -> Option<i64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    (number.fract() == 0.0 && (0.0..=MAX_LIMIT as f64).contains(&number)).then_some(number as i64)
}
