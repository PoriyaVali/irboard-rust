//! What customers read, write and download: tickets, notices, articles, the bot's texts, music and the store.

use super::{
    Known, NO_ACCOUNT,
    dump::{Dump, Row, clamp},
    report::Report,
};
use crate::{
    models::{
        AgentItem, AgentSource, AppBanner, AppCatalogItem, BotChannel, BotText, KnowledgeArticle, MusicDownload,
        MusicLike, MusicSection, MusicSectionTrack, MusicTrack, Notice, Ticket, TicketMessage,
    },
    services::settings,
};
use laravel::{db, model::row};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

pub async fn bring_tickets(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const TICKETS: &str = "v2_ticket";
    const MESSAGES: &str = "v2_ticket_message";
    let mut tickets = HashSet::new();
    copy!(dump, report, TICKETS, Ticket, |ticket| {
        let (id, user_id) = (ticket.id("id"), ticket.id("user_id"));
        if !known.users.contains(&user_id) {
            report.left(TICKETS, NO_ACCOUNT, id);
            return None;
        }
        tickets.insert(id);
        Some(row!(Ticket {
            id,
            user_id,
            subject: ticket.text("subject"),
            level: ticket.small("level"),
            closed: ticket.int("status") != 0,
            created_at: ticket.stamp("created_at"),
            updated_at: ticket.stamp("updated_at"),
        }))
    });
    copy!(dump, report, MESSAGES, TicketMessage, |message| {
        let ticket_id = message.id("ticket_id");
        if !tickets.contains(&ticket_id) {
            report.left(MESSAGES, "تیکتش نیامده است", ticket_id);
            return None;
        }
        Some(row!(TicketMessage {
            id: message.id("id"),
            user_id: message.id("user_id"),
            ticket_id,
            message: message.text("message"),
            created_at: message.stamp("created_at"),
            updated_at: message.stamp("updated_at"),
        }))
    });
    Ok(())
}

pub async fn bring_texts(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    copy!(dump, report, "v2_notice", Notice, |notice| {
        Some(row!(Notice {
            id: notice.id("id"),
            title: notice.text("title"),
            content: notice.text("content"),
            img_url: notice.maybe_text("img_url"),
            tags: notice.list("tags"),
            show: notice.flag("show"),
            target_email: notice.maybe_text("target_email"),
            created_at: notice.stamp("created_at"),
            updated_at: notice.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_knowledge", KnowledgeArticle, |article| {
        Some(row!(KnowledgeArticle {
            id: article.id("id"),
            language: article.text("language"),
            category: article.text("category"),
            title: article.text("title"),
            body: article.text("body"),
            sort: article.small("sort"),
            show: article.flag("show"),
            created_at: article.stamp("created_at"),
            updated_at: article.stamp("updated_at"),
        }))
    });
    Ok(())
}

pub async fn bring_bot(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const CHANNELS: &str = "v2_bot_channels";
    let mut channels = HashSet::new();
    copy!(dump, report, CHANNELS, BotChannel, |channel| {
        let chat_id = channel.text("channel_id");
        if !channels.insert(chat_id.clone()) {
            report.left(CHANNELS, "تکراری است", &chat_id);
            return None;
        }
        Some(row!(BotChannel {
            chat_id,
            title: channel.text("title"),
            invite_link: channel.text("invite_link"),
            enabled: channel.flag("status"),
            created_at: channel.stamp("created_at"),
            updated_at: channel.stamp("updated_at"),
        }))
    });
    bring_bot_texts(dump, report).await
}

/// The guides of the bot: PHP has the parts of each platform's as texts of their own.
async fn bring_bot_texts(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const TEXTS: &str = "v2_bot_texts";
    const PLATFORMS: [(&str, &str); 3] = [
        ("android", "📱 اندروید"),
        ("ios", "🍎 آیفون و آیپد"),
        ("windows", "💻 ویندوز"),
    ];
    let mut texts: BTreeMap<String, Row> = BTreeMap::new();
    for text in dump.rows(TEXTS)? {
        let text = text?;
        texts.insert(text.text("key"), text);
    }
    if texts.is_empty() {
        return Ok(());
    }
    let mut take = |key: &str| {
        let text = texts.remove(key)?;
        report.came(TEXTS, 1);
        Some(text)
    };
    if let Some(text) = take("text_help") {
        settings::set("smartbot_text_help", &text.text("value")).await?;
    }
    let mut sends_credentials = false;
    for (platform, title) in PLATFORMS {
        let parts = ["text", "image", "links", "send_credentials"].map(|part| take(&format!("help_{platform}_{part}")));
        let Some(newest) = parts.iter().flatten().max_by_key(|part| part.time("updated_at")) else {
            continue;
        };
        let (created_at, updated_at) = (newest.stamp("created_at"), newest.stamp("updated_at"));
        let [text, image, links, credentials] = parts.map(Option::unwrap_or_default);
        sends_credentials |= credentials.flag("value");
        let mut body = text.text("value");
        // There is one button here; further addresses stand in the text.
        let mut addresses = links
            .json("value")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(address)
            .collect::<Vec<_>>()
            .into_iter();
        let download_url = addresses.next().map(|(_, url)| url);
        for (label, url) in addresses {
            body.push_str(&format!("\n\n{label}\n{url}"));
        }
        let guide = row!(BotText {
            platform,
            title,
            body: body.trim(),
            image_url: image.maybe_text("value"),
            file_id: None::<String>,
            download_url,
            created_at,
            updated_at,
        });
        BotText::insert([guide]).await?;
    }
    settings::set("smartbot_send_credentials", if sends_credentials { "1" } else { "0" }).await
}

/// The label and the address of a link in a guide, when it has one Telegram can open.
fn address(link: &Value) -> Option<(String, String)> {
    let url = link["url"].as_str()?.trim();
    let opens = url.starts_with("https://") || url.starts_with("http://");
    opens.then(|| (link["label"].as_str().unwrap_or("دانلود").to_owned(), url.to_owned()))
}

pub async fn bring_music(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const PLACES: &str = "v2_music_section_track";
    const DOWNLOADS: &str = "v2_music_download";
    const LIKES: &str = "v2_music_like";
    const DAYS: &str = "v2_music_day";
    let streams = dump.head("streams");
    let mut likes: HashMap<u64, i64> = HashMap::new();
    for like in dump.rows(LIKES)? {
        let like = like?;
        if known.users.contains(&like.id("user_id")) {
            *likes.entry(like.id("track_id")).or_default() += 1;
        }
    }
    let (mut sections, mut tracks) = (HashSet::new(), HashSet::new());
    copy!(dump, report, "v2_music_section", MusicSection, |section| {
        sections.insert(section.id("id"));
        Some(row!(MusicSection {
            id: section.id("id"),
            name: section.text("name"),
            icon: section.text("icon"),
            image: section.maybe_text("image"),
            color: section.maybe_text("color"),
            show: section.flag("show"),
            sort: section.small("sort"),
            created_at: section.stamp("created_at"),
            updated_at: section.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_music_track", MusicTrack, |track| {
        tracks.insert(track.id("id"));
        Some(row!(MusicTrack {
            id: track.id("id"),
            title: track.text("title"),
            artist: track.text("artist"),
            album: track.text("album"),
            hash: track.text("hash"),
            format: track.text("format"),
            size: track.int("size"),
            duration: track.small("duration"),
            bitrate: track.small("bitrate"),
            cover: track.maybe_text("cover"),
            color: track.maybe_text("color"),
            lyrics: track.maybe_text("lyrics"),
            stream_url: streams[track.text("hash")].as_str().map(ToOwned::to_owned),
            show: track.flag("show"),
            play_count: track.int("plays"),
            like_count: likes.get(&track.id("id")).copied().unwrap_or(0),
            download_count: track.int("downloads"),
            created_at: track.stamp("created_at"),
            updated_at: track.stamp("updated_at"),
        }))
    });
    copy!(dump, report, PLACES, MusicSectionTrack, |place| {
        let (section_id, track_id) = (place.id("section_id"), place.id("track_id"));
        if !sections.contains(&section_id) || !tracks.contains(&track_id) {
            report.left(PLACES, NO_TRACK, track_id);
            return None;
        }
        Some(row!(MusicSectionTrack {
            section_id,
            track_id,
            sort: place.small("sort"),
        }))
    });
    copy!(dump, report, DOWNLOADS, MusicDownload, |download| {
        if !known.users.contains(&download.id("user_id")) || !tracks.contains(&download.id("track_id")) {
            report.left(DOWNLOADS, NO_TRACK, "");
            return None;
        }
        Some(row!(MusicDownload {
            user_id: download.id("user_id"),
            track_id: download.id("track_id"),
            day: download.int("day"),
            created_at: download.stamp("created_at"),
            updated_at: download.stamp("created_at"),
        }))
    });
    copy!(dump, report, LIKES, MusicLike, |like| {
        if !known.users.contains(&like.id("user_id")) || !tracks.contains(&like.id("track_id")) {
            report.left(LIKES, NO_TRACK, "");
            return None;
        }
        Some(row!(MusicLike {
            user_id: like.id("user_id"),
            track_id: like.id("track_id"),
            created_at: like.stamp("created_at"),
            updated_at: like.stamp("created_at"),
        }))
    });
    let mut rows = dump.rows(DAYS)?;
    while let Some(batch) = rows.batch()? {
        let mut days = Vec::with_capacity(batch.len());
        for row in &batch {
            let song = row.id("track_id");
            if !tracks.contains(&song) {
                report.left(DAYS, NO_TRACK, song);
                continue;
            }
            days.push(SongDay {
                song,
                day: row.int("day"),
                plays: row.int("plays"),
                downloads: row.int("downloads"),
            });
        }
        report.came(DAYS, days.len());
        if !days.is_empty() {
            db::query!(
                "INSERT INTO music_days (track_id, day, plays, downloads) VALUES {...days(song, day, plays, downloads)}"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

/// How often a song was played and downloaded in a day.
struct SongDay {
    song: u64,
    day: i64,
    plays: i64,
    downloads: i64,
}

const NO_TRACK: &str = "آهنگ، بخش یا حسابش حذف شده است";

/// The agents that look for songs and apps: where they look, and what they have found, so that it is not found again.
pub async fn bring_agents(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const ITEMS: &str = "v2_agent_item";
    let kind = |row: &Row| if row.text("kind") == "app" { "apps" } else { "music" };
    let mut sources = HashSet::new();
    copy!(dump, report, "v2_agent_source", AgentSource, |source| {
        sources.insert(source.id("id"));
        Some(row!(AgentSource {
            id: source.id("id"),
            kind: kind(source),
            name: source.text("name"),
            address: source.text("address"),
            wanted: source.text("wanted"),
            enabled: source.flag("enabled"),
            auto: source.flag("auto"),
            every: source.small("every"),
            per_day: source.small("per_day"),
            options_json: source.maybe_text("options").unwrap_or_else(|| "{}".into()),
            last_run_at: None::<i64>,
            last_error: None::<String>,
            created_at: source.stamp("created_at"),
            updated_at: source.stamp("updated_at"),
        }))
    });
    copy!(dump, report, ITEMS, AgentItem, |item| {
        let source_id = item.id("source_id");
        if !sources.contains(&source_id) {
            report.left(ITEMS, "منبعش حذف شده است", source_id);
            return None;
        }
        let mut seen = item.json("data");
        if !seen.is_object() {
            seen = json!({});
        }
        for (key, value) in [("mark", json!(item.text("mark"))), ("tries", json!(item.int("tries")))] {
            seen[key] = value;
        }
        let published_ref = match (item.maybe_id("track_id"), item.maybe_text("app_id")) {
            (Some(track), _) => Some(format!("track:{track}")),
            (None, Some(app)) => Some(format!("app:{app}")),
            (None, None) => None,
        };
        let (artist, version) = (seen["artist"].as_str(), seen["version"].as_str());
        Some(row!(AgentItem {
            source_id,
            kind: kind(item),
            url: item.text("url"),
            name: item.text("name"),
            artist_or_pkg: artist.or_else(|| seen["package"].as_str()).unwrap_or("").to_owned(),
            version: version.unwrap_or("").to_owned(),
            state: match item.text("state").as_str() {
                "added" => "accepted".to_owned(),
                "rejected" => "refused".to_owned(),
                "waiting" | "offered" => "waiting".to_owned(),
                other => other.to_owned(),
            },
            score: clamp(seen["score"].as_f64().unwrap_or(0.0) as i64),
            note: item.text("note"),
            meta_json: seen.to_string(),
            published_ref,
            created_at: item.stamp("created_at"),
            updated_at: item.stamp("updated_at"),
        }))
    });
    Ok(())
}

/// Apps and banners of the store, which PHP has in a file.
pub async fn bring_store(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const STORE: &str = "store";
    const PLATFORMS: [&str; 5] = ["android", "windows", "ios", "macos", "linux"];
    let text = |of: &Value, key: &str| match &of[key] {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    };
    let store = dump.head(STORE);
    let mut slugs = HashSet::new();
    for category in store["categories"].as_array().into_iter().flatten() {
        let id = text(category, "id");
        let mut apps = Vec::new();
        for app in category["apps"].as_array().into_iter().flatten() {
            let name = text(app, "name");
            let url = Some(text(app, "downloadUrl")).filter(|url| !url.is_empty());
            let base = Some(text(app, "id"))
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| id.clone());
            let slug = (1..)
                .map(|number| {
                    if number == 1 {
                        base.clone()
                    } else {
                        format!("{base}-{number}")
                    }
                })
                .find(|slug| slugs.insert(slug.clone()))
                .unwrap_or_default();
            apps.push(row!(AppCatalogItem {
                slug,
                category: &id,
                category_title: Some(text(category, "title"))
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| id.clone()),
                name,
                description: text(app, "description"),
                icon: Some(text(app, "icon")).filter(|icon| !icon.is_empty()),
                download_url: url.unwrap_or_else(|| text(app, "url")),
                urls_json: if app["urls"].is_object() {
                    app["urls"].to_string()
                } else {
                    "{}".into()
                },
                version: text(app, "version"),
                size: text(app, "size"),
                platforms_json: if PLATFORMS.contains(&id.to_lowercase().as_str()) {
                    json!([id.to_lowercase()]).to_string()
                } else {
                    "[]".into()
                },
                external: app["external"].as_bool().unwrap_or(false),
                show: true,
                sort: clamp(app["order"].as_i64().unwrap_or(99)),
            }));
        }
        report.came(STORE, apps.len());
        AppCatalogItem::insert(apps).await?;
    }
    let mut banners = Vec::new();
    for (place, banner) in (1_i32..).zip(store["banners"].as_array().into_iter().flatten()) {
        let lost = ["description", "badge"]
            .iter()
            .any(|part| !text(banner, part).is_empty());
        if lost {
            report.changed(
                STORE,
                "بنر بود و توضیح یا برچسبش در نسخهٔ تازه جایی ندارد",
                text(banner, "title"),
            );
        }
        banners.push(row!(AppBanner {
            title: text(banner, "title"),
            image_url: text(banner, "image"),
            link_url: Some(text(banner, "link")).filter(|link| !link.is_empty()),
            show: banner["enabled"].as_bool().unwrap_or(false),
            sort: place,
        }));
    }
    report.came(STORE, banners.len());
    AppBanner::insert(banners).await?;
    Ok(())
}
