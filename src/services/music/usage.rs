//! What accounts do with the songs: the daily download limit, likes, and the plays and downloads the statistics are
//! made of (PHP: `MusicUsage`).
//!
//! Playing is unlimited. Downloads are counted here and not in the app, so the limit is one for the account, however
//! many phones it is on. A day is a day in Iran: the count starts again at midnight there.

use super::Settings;
use crate::models::{Subscription, UserProfile};
use laravel::{
    cache, db,
    db::FromRow,
    time::{Timestamp, ToSpan},
};
use serde::Serialize;
use std::collections::HashMap;

pub const DAY: i64 = 86_400;

/// Iran has had one offset, +03:30, all year since 2022.
const TEHRAN: i64 = 12_600;

pub fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// The day in Iran at [time], as 20261231.
pub fn day(time: i64) -> i64 {
    Timestamp::from_second(time + TEHRAN)
        .ok()
        .and_then(|time| time.in_tz("UTC").ok())
        .map_or(0, |time| {
            i64::from(time.year()) * 10_000 + i64::from(time.month()) * 100 + i64::from(time.day())
        })
}

/// When the day in Iran ends.
fn day_ends(time: i64) -> i64 {
    let local = time + TEHRAN;
    local - local.rem_euclid(DAY) + DAY - TEHRAN
}

// ── The daily limit ────────────────────────────────────────────────────────

/// What an account may still download today. `tracks` are today's songs: one of them again costs nothing.
#[derive(Debug, Clone, Serialize)]
pub struct Quota {
    pub limit: i64,
    pub used: i64,
    pub left: i64,
    pub tracks: Vec<u64>,
    pub allowed: bool,
    pub reason: Option<&'static str>,
    pub resets_at: i64,
}

#[derive(Serialize)]
pub struct Download {
    pub granted: bool,
    #[serde(flatten)]
    pub quota: Quota,
}

pub async fn quota(user: u64, settings: &Settings) -> laravel::Result<Quota> {
    let now = now();
    let today = day(now);
    let tracks =
        db::query!("SELECT track_id FROM music_downloads WHERE user_id = {user} AND day = {today} ORDER BY id")
            .select_as::<u64>()
            .await?;
    let used = tracks.len() as i64;
    let reason = if settings.daily_limit == 0 {
        Some("off")
    } else if settings.active_only && !active(user).await? {
        Some("subscription")
    } else {
        None
    };
    let left = (settings.daily_limit - used).max(0);
    Ok(Quota {
        limit: settings.daily_limit,
        used,
        left: if reason.is_none() { left } else { 0 },
        tracks,
        allowed: reason.is_none(),
        reason: reason.or((left == 0).then_some("limit")),
        resets_at: day_ends(now),
    })
}

/// A plan that still runs, with traffic or without.
async fn active(user: u64) -> laravel::Result<bool> {
    if UserProfile::first_where(UserProfile::user_id.eq(user))
        .await?
        .is_some_and(|profile| profile.banned)
    {
        return Ok(false);
    }
    let plan = Subscription::first_where(Subscription::user_id.eq(user)).await?;
    Ok(plan.is_some_and(|plan| plan.quota_bytes > 0 && (plan.expires == 0 || plan.expires > now())))
}

/// One download of [track] for the account, if today still has one.
pub async fn download(user: u64, track: u64, settings: &Settings) -> laravel::Result<Download> {
    // Two phones of one account can ask at the same moment: one of them waits here for the other.
    db::transaction(async |_| {
        let before = quota(user, settings).await?;
        let again = before.tracks.contains(&track);
        if !before.allowed || again || before.left == 0 {
            return Ok(Download {
                granted: before.allowed && again,
                quota: before,
            });
        }
        let today = day(now());
        let at = laravel::now().timestamp();
        db::query!(
            "INSERT OR IGNORE INTO music_downloads (user_id, track_id, day, created_at, updated_at) \
             VALUES ({user}, {track}, {today}, {at}, {at})"
        )
        .statement()
        .await?;
        db::query!("UPDATE music_tracks SET download_count = download_count + 1 WHERE id = {track}")
            .update()
            .await?;
        db::query!(
            "INSERT INTO music_days (track_id, day, downloads) VALUES ({track}, {today}, 1) \
             ON CONFLICT (track_id, day) DO UPDATE SET downloads = downloads + 1"
        )
        .statement()
        .await?;
        Ok(Download {
            granted: true,
            quota: quota(user, settings).await?,
        })
    })
    .await
}

// ── Plays ──────────────────────────────────────────────────────────────────

/// Songs the account listened to; returns how many of them counted. The same song counts once in half an hour.
pub async fn played(user: u64, ids: &[u64]) -> laravel::Result<usize> {
    let ids = &ids[..ids.len().min(100)];
    let known = db::query!("SELECT id FROM music_tracks WHERE show AND id IN ({...ids}) ORDER BY id")
        .select_as::<u64>()
        .await?;
    let mut new = Vec::new();
    for track in known {
        if cache::add(&format!("music_play_{user}_{track}"), 1, 30.minutes()).await? {
            new.push(track);
        }
    }
    if !new.is_empty() {
        let today = day(now());
        db::transaction(async |_| {
            db::query!("UPDATE music_tracks SET play_count = play_count + 1 WHERE id IN ({...new})")
                .update()
                .await?;
            for track in &new {
                db::query!(
                    "INSERT INTO music_days (track_id, day, plays) VALUES ({track}, {today}, 1) \
                     ON CONFLICT (track_id, day) DO UPDATE SET plays = plays + 1"
                )
                .statement()
                .await?;
            }
            Ok::<_, laravel::Error>(())
        })
        .await?;
    }
    Ok(new.len())
}

// ── Likes ──────────────────────────────────────────────────────────────────

/// The songs the account likes, newest first.
pub async fn liked(user: u64) -> laravel::Result<Vec<u64>> {
    db::query!(
        "SELECT track_id FROM music_likes WHERE user_id = {user} ORDER BY created_at DESC, track_id DESC LIMIT 5000"
    )
    .select_as::<u64>()
    .await
}

pub async fn like(user: u64, track: u64, on: bool) -> laravel::Result<()> {
    db::transaction(async |_| {
        if on {
            let at = laravel::now().timestamp();
            db::query!(
                "INSERT OR IGNORE INTO music_likes (user_id, track_id, created_at, updated_at) \
                 SELECT {user}, id, {at}, {at} FROM music_tracks WHERE id = {track}"
            )
            .statement()
            .await?;
        } else {
            db::query!("DELETE FROM music_likes WHERE user_id = {user} AND track_id = {track}")
                .delete()
                .await?;
        }
        db::query!(
            "UPDATE music_tracks SET like_count = (SELECT count(*) FROM music_likes WHERE track_id = {track}) \
             WHERE id = {track}"
        )
        .update()
        .await?;
        Ok(())
    })
    .await
}

// ── Statistics ─────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct Statistics {
    pub days: Vec<DayCounts>,
    pub plays: i64,
    pub downloads: i64,
    pub downloaders: i64,
    pub tracks: Vec<TrackCounts>,
}

#[derive(Serialize, FromRow)]
pub struct DayCounts {
    pub day: i64,
    pub plays: i64,
    pub downloads: i64,
}

#[derive(Serialize, FromRow)]
pub struct TrackCounts {
    pub id: u64,
    pub plays: i64,
    pub downloads: i64,
}

/// The last [days] days: every day, the songs that did best, and the accounts that downloaded.
pub async fn statistics(days: i64) -> laravel::Result<Statistics> {
    let days = days.clamp(1, 365);
    let now = now();
    let from = day(now - (days - 1) * DAY);
    let mut known: HashMap<i64, DayCounts> = db::query!(
        "SELECT day, sum(plays) AS plays, sum(downloads) AS downloads FROM music_days WHERE day >= {from} GROUP BY day"
    )
    .select_as::<DayCounts>()
    .await?
    .into_iter()
    .map(|counts| (counts.day, counts))
    .collect();
    let days: Vec<DayCounts> = (0..days)
        .rev()
        .map(|back| {
            let day = day(now - back * DAY);
            known.remove(&day).unwrap_or(DayCounts {
                day,
                plays: 0,
                downloads: 0,
            })
        })
        .collect();
    let tracks = db::query!(
        "SELECT track_id AS id, sum(plays) AS plays, sum(downloads) AS downloads FROM music_days WHERE day >= {from} \
         GROUP BY track_id HAVING sum(plays) + sum(downloads) > 0 \
         ORDER BY sum(plays) DESC, sum(downloads) DESC LIMIT 100"
    )
    .select_as::<TrackCounts>()
    .await?;
    Ok(Statistics {
        plays: days.iter().map(|day| day.plays).sum(),
        downloads: days.iter().map(|day| day.downloads).sum(),
        downloaders: db::query!("SELECT count(DISTINCT user_id) FROM music_downloads WHERE day >= {from}")
            .scalar::<i64>()
            .await?
            .unwrap_or(0),
        days,
        tracks,
    })
}

/// Days nobody asks about any more go; the totals stay on the songs.
pub async fn clean() -> laravel::Result<()> {
    let (downloads, days) = (day(now() - 365 * DAY), day(now() - 400 * DAY));
    db::query!("DELETE FROM music_downloads WHERE day < {downloads}")
        .delete()
        .await?;
    db::query!("DELETE FROM music_days WHERE day < {days}").delete().await?;
    Ok(())
}
