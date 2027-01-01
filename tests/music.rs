//! The music page of the app, as the app, the relay in Iran and the admin page ask for it.

use app::{
    models::{MusicSection, MusicSectionTrack, MusicTrack, Plan, Subscription, User},
    services::{auth_api, music::usage, settings},
};
use axum::http::HeaderMap;
use laravel::{
    model::{create, update},
    storage,
    testing::{TestResponse, prelude::*},
    time::{Timestamp, ToSpan},
};
use serde_json::Value;

/// 18:30 on 10 March 2026 in Tehran, 15:00 UTC.
const EVENING: i64 = 1_773_154_800;

async fn account() -> laravel::Result<(u64, String)> {
    let user = User::factory().create().await?;
    Ok((user.id, auth_api::issue_session(&user, &HeaderMap::new()).await?.0))
}

/// A song called [title]; its file is one letter, sixty-four times.
async fn song(title: &str, letter: char) -> laravel::Result<MusicTrack> {
    let hash = letter.to_string().repeat(64);
    let name = format!("t/{hash}.mp3");
    storage::put(&format!("music/{name}"), b"0123456789".to_vec()).await?;
    create!(MusicTrack {
        title,
        artist: "گروه آوا",
        album: "",
        hash,
        format: "mp3",
        size: 10_i64,
        duration: 184_500_i32,
        bitrate: 128_i32,
        show: true,
        play_count: 0_i64,
        like_count: 0_i64,
        download_count: 0_i64,
    })
    .await
}

async fn section(name: &str, sort: i32, show: bool, songs: &[u64]) -> laravel::Result<u64> {
    let section = create!(MusicSection {
        name,
        icon: if show { "mic" } else { "" },
        show,
        sort,
    })
    .await?;
    for (sort, track_id) in songs.iter().enumerate() {
        create!(MusicSectionTrack {
            section_id: section.id,
            track_id: *track_id,
            sort: sort as i32,
        })
        .await?;
    }
    Ok(section.id)
}

async fn get(app: &Application, token: &str, path: &str) -> TestResponse {
    app.get(format!("/api/v1/user/music/{path}"))
        .header("Authorization", token)
        .await
}

async fn post(app: &Application, token: &str, path: &str, body: Value) -> TestResponse {
    app.post(format!("/api/v1/user/music/{path}"))
        .header("Authorization", token)
        .json(&body)
        .await
}

#[laravel::test]
async fn the_list_comes_once_and_then_only_what_differs(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    app.travel_to(Timestamp::from_second(EVENING).unwrap());
    let (_, token) = account().await?;
    let old = song("قدیمی", 'a').await?;
    app.travel(1.minutes());
    let mut hidden = song("پنهان", 'b').await?;
    update!(hidden { show: false }).await?;
    let mut new = song("New", 'c').await?;
    update!(new {
        artist: "",
        lyrics: Some("la la"),
        cover: Some("c/0123456789abcdef0123456789abcdef01234567.jpg"),
        color: Some("#c8141e"),
        stream_url: Some("https://cdn.example.com/new.mp3"),
    })
    .await?;
    let pop = section("پاپ", 2, true, &[new.id, hidden.id, old.id]).await?;
    let first = section("تازه‌ها", 1, true, &[old.id]).await?;
    section("خالی", 3, true, &[hidden.id]).await?;
    section("بسته", 4, false, &[old.id]).await?;
    settings::set("music_rev", "0123456789ab").await?;
    settings::set(
        "music_hosts",
        "https://cdn.example.com/files/\nhttp://plain.example.com",
    )
    .await?;

    let whole = get(&app, &token, "fetch").await;
    whole.assert_ok();
    let whole = whole.json()["data"].clone();
    assert_eq!(
        whole,
        json!({
            "enabled": true,
            "rev": "0123456789ab",
            "hosts": ["https://cdn.example.com/files"],
            "quota": {
                "limit": 10, "used": 0, "left": 10, "tracks": [], "allowed": true, "reason": null,
                // Midnight in Tehran is 20:30 UTC.
                "resets_at": EVENING + 5 * 3600 + 1800,
            },
            "liked": [],
            "top": [],
            "sections": [
                {"id": first, "name": "تازه‌ها", "icon": "mic", "image": null, "color": null, "tracks": [old.id]},
                {"id": pop, "name": "پاپ", "icon": "mic", "image": null, "color": null, "tracks": [new.id, old.id]},
            ],
            "tracks": [
                {
                    "id": new.id, "title": "New", "artist": null, "album": null, "file": format!("t/{}.mp3", new.hash),
                    "size": 10, "duration": 184_500, "cover": "c/0123456789abcdef0123456789abcdef01234567.jpg",
                    "color": "#c8141e", "lyrics": true, "added": EVENING + 60,
                    "stream_url": "https://cdn.example.com/new.mp3",
                },
                {
                    "id": old.id, "title": "قدیمی", "artist": "گروه آوا", "album": null,
                    "file": format!("t/{}.mp3", old.hash), "size": 10, "duration": 184_500, "cover": null,
                    "color": null, "lyrics": false, "added": EVENING,
                },
            ],
        })
    );
    // An app that has this revision is told only what is its own account's.
    let same = get(&app, &token, "fetch?rev=0123456789ab").await.json()["data"].clone();
    assert!(same.get("tracks").is_none() && same.get("sections").is_none());
    assert_eq!(same["quota"], whole["quota"]);

    assert_eq!(
        get(&app, &token, &format!("lyrics?id={}", new.id)).await.json(),
        json!({"data": "la la"})
    );
    assert_eq!(
        get(&app, &token, &format!("lyrics?id={}", old.id)).await.json(),
        json!({"data": null})
    );
    get(&app, "", "fetch").await.assert_status(403);

    // Switched off, there is no such page.
    settings::set("music_enabled", "0").await?;
    assert_eq!(
        get(&app, &token, "fetch").await.json(),
        json!({"data": {"enabled": false}})
    );
    get(&app, &token, "lyrics?id=1")
        .await
        .assert_status(404)
        .assert_see("موزیک در دسترس نیست");
    post(&app, &token, "download", json!({"id": old.id}))
        .await
        .assert_status(404);
    Ok(())
}

#[laravel::test]
async fn an_account_has_its_downloads_of_a_day_in_iran(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    app.travel_to(Timestamp::from_second(EVENING).unwrap());
    settings::set("music_daily_limit", "2").await?;
    let (user, token) = account().await?;
    let (one, two, three) = (
        song("1", 'a').await?.id,
        song("2", 'b').await?.id,
        song("3", 'c').await?.id,
    );
    let ask = async |id: u64| post(&app, &token, "download", json!({"id": id})).await.json()["data"].clone();

    let answer = ask(one).await;
    assert_eq!(
        (&answer["granted"], &answer["left"], &answer["reason"]),
        (&json!(true), &json!(1), &json!(null))
    );
    // The same song again costs nothing.
    assert_eq!(ask(one).await["left"], 1);
    let answer = ask(two).await;
    assert_eq!(
        (&answer["granted"], &answer["tracks"], &answer["reason"]),
        (&json!(true), &json!([one, two]), &json!("limit"))
    );
    let answer = ask(three).await;
    assert_eq!(
        (&answer["granted"], &answer["allowed"], &answer["used"]),
        (&json!(false), &json!(true), &json!(2))
    );
    assert_eq!(ask(two).await["granted"], true, "what today has is still today's");
    post(&app, &token, "download", json!({"id": 999}))
        .await
        .assert_status(404)
        .assert_see("این آهنگ دیگر در دسترس نیست");
    // Every other account has its own day.
    let (_, other) = account().await?;
    assert_eq!(
        post(&app, &other, "download", json!({"id": three})).await.json()["data"]["granted"],
        true
    );

    // The day ends at midnight in Tehran, not in UTC.
    app.travel_to(Timestamp::from_second(EVENING + 5 * 3600 + 1799).unwrap());
    assert_eq!(ask(three).await["granted"], false);
    app.travel(1.seconds());
    assert_eq!(ask(three).await["tracks"], json!([three]));
    assert_eq!(MusicTrack::find_or_fail(three).await?.download_count, 2);
    assert_eq!(MusicTrack::find_or_fail(one).await?.download_count, 1);

    // Only with a plan that runs: an account without one can play, not download.
    settings::set("music_active_only", "1").await?;
    let answer = ask(one).await;
    assert_eq!(
        (&answer["granted"], &answer["left"], &answer["reason"]),
        (&json!(false), &json!(0), &json!("subscription"))
    );
    let plan = create!(Plan {
        name: "یک‌ماهه",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 100_000_i64,
        enabled: true,
    })
    .await?;
    create!(Subscription {
        user_id: user,
        plan_id: plan.id,
        expires: EVENING + 86_400 * 30,
        quota_bytes: 1_i64,
        used_bytes: 1_i64,
        uploaded: 0_i64,
    })
    .await?;
    assert_eq!(ask(one).await["granted"], true, "a plan without traffic left is a plan");
    settings::set("music_daily_limit", "0").await?;
    let answer = ask(one).await;
    assert_eq!(
        (&answer["granted"], &answer["allowed"], &answer["reason"]),
        (&json!(false), &json!(false), &json!("off"))
    );
    Ok(())
}

#[laravel::test]
async fn plays_and_likes_are_counted_once_and_make_the_list_of_the_month(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    app.travel_to(Timestamp::from_second(EVENING).unwrap());
    let (_, token) = account().await?;
    let (_, other) = account().await?;
    let (one, two, three) = (
        song("1", 'a').await?.id,
        song("2", 'b').await?.id,
        song("3", 'c').await?.id,
    );

    let heard = json!({"ids": [one, two, one, 999]});
    assert_eq!(
        post(&app, &token, "played", heard.clone()).await.json(),
        json!({"data": 2})
    );
    assert_eq!(
        post(&app, &token, "played", heard.clone()).await.json(),
        json!({"data": 0}),
        "the same song within half an hour"
    );
    assert_eq!(
        post(&app, &other, "played", json!({"ids": [two]})).await.json(),
        json!({"data": 1})
    );
    app.travel(31.minutes());
    assert_eq!(
        post(&app, &token, "played", json!({"ids": [two]})).await.json(),
        json!({"data": 1})
    );
    settings::set("music_rev", "1").await?;
    let page = get(&app, &token, "fetch").await.json()["data"].clone();
    assert_eq!(page["top"], json!([two, one]));
    assert_eq!(MusicTrack::find_or_fail(two).await?.play_count, 3);

    for id in [one, three, two] {
        app.travel(1.seconds());
        post(&app, &token, "like", json!({"id": id, "on": true}))
            .await
            .assert_ok()
            .assert_json(json!({"data": true}));
    }
    // Asked twice, as an app does when an answer got lost, it is still one.
    post(&app, &token, "like", json!({"id": one, "on": 1}))
        .await
        .assert_ok();
    post(&app, &token, "like", json!({"id": 999, "on": true}))
        .await
        .assert_ok();
    assert_eq!(
        get(&app, &token, "fetch?rev=1").await.json()["data"]["liked"],
        json!([two, three, one])
    );
    assert_eq!(MusicTrack::find_or_fail(one).await?.like_count, 1);
    post(&app, &token, "like", json!({"id": one, "on": false}))
        .await
        .assert_ok();
    assert_eq!(
        get(&app, &token, "fetch?rev=1").await.json()["data"]["liked"],
        json!([two, three])
    );
    assert_eq!(MusicTrack::find_or_fail(one).await?.like_count, 0);

    // The list of the month forgets; the days go after a year, the totals stay.
    post(&app, &token, "download", json!({"id": one})).await.assert_ok();
    let numbers = usage::statistics(7).await?;
    assert_eq!(
        (
            numbers.plays,
            numbers.downloads,
            numbers.downloaders,
            numbers.days.len()
        ),
        (4, 1, 1, 7)
    );
    assert_eq!((numbers.days[6].day, numbers.days[6].plays), (20_260_310, 4));
    assert_eq!((numbers.tracks[0].id, numbers.tracks[0].plays), (two, 3));
    app.travel(31.days());
    settings::set("music_rev", "2").await?;
    assert_eq!(get(&app, &token, "fetch?rev=2").await.json()["data"]["top"], json!([]));
    app.travel(400.days());
    usage::clean().await?;
    let numbers = usage::statistics(365).await?;
    assert_eq!((numbers.plays, numbers.downloaders, numbers.tracks.len()), (0, 0, 0));
    assert_eq!(MusicTrack::find_or_fail(two).await?.play_count, 3);
    Ok(())
}

#[laravel::test]
async fn the_relay_keeps_the_files_an_app_may_ask_for(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let (large, small) = (
        "c/0123456789abcdef0123456789abcdef01234567.jpg",
        "c/0123456789abcdef0123456789abcdef01234567-s.jpg",
    );
    storage::put(&format!("music/{large}"), vec![1; 50]).await?;
    storage::put(&format!("music/{small}"), vec![1; 20]).await?;
    let mut with_cover = song("1", 'a').await?;
    update!(with_cover { cover: Some(large) }).await?;
    let mut hidden = song("2", 'b').await?;
    update!(hidden { show: false }).await?;
    // One that streams has no file here; one that has both is kept.
    let mut stream = song("3", 'c').await?;
    update!(stream {
        stream_url: Some("https://cdn.example.com/3.mp3")
    })
    .await?;
    storage::delete(&format!("music/t/{}.mp3", stream.hash)).await?;
    let mut both = song("4", 'd').await?;
    update!(both {
        stream_url: Some("https://cdn.example.com/4.mp3")
    })
    .await?;
    settings::set("music_rev", "abc").await?;

    app.get("/api/v1/mirror/music").await.assert_status(403);
    settings::set("mirror_secret", "between-us").await?;
    app.get("/api/v1/mirror/music")
        .header("x-mirror-secret", "wrong")
        .await
        .assert_status(403);
    let ask = async |query: &str| {
        let path = format!("/api/v1/mirror/music{query}");
        app.get(&path).header("x-mirror-secret", "between-us").await.json()
    };
    let files = json!({
        large: 50, small: 20, format!("t/{}.mp3", with_cover.hash): 10, format!("t/{}.mp3", both.hash): 10,
    });
    assert_eq!(ask("").await, json!({"data": {"rev": "abc", "files": files}}));
    assert_eq!(ask("?rev=abc").await, json!({"data": {"rev": "abc"}}));
    Ok(())
}

#[laravel::test]
async fn a_song_comes_in_pieces_or_leads_to_where_it_streams(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let here = song("1", 'a').await?;
    let whole = app.get(format!("/music/t/{}.mp3", here.hash)).await;
    whole.assert_ok().assert_header("content-type", "audio/mpeg");
    whole.assert_header("cache-control", "public, max-age=31536000, immutable");
    assert_eq!(whole.text(), "0123456789");
    assert!(
        whole.headers().get("set-cookie").is_none(),
        "a file anybody may keep carries nobody's cookie"
    );
    let piece = app
        .get(format!("/music/t/{}.mp3", here.hash))
        .header("Range", "bytes=3-5")
        .await;
    piece.assert_status(206).assert_header("content-range", "bytes 3-5/10");
    assert_eq!(piece.text(), "345");

    let mut away = song("2", 'b').await?;
    let file = format!("/music/t/{}.mp3", away.hash);
    storage::delete(&file[1..]).await?;
    app.get(&file).await.assert_status(404);
    update!(away {
        stream_url: Some("http://cdn.example.com/2.mp3?a=1")
    })
    .await?;
    let way = app.get(&file).await;
    way.assert_status(302)
        .assert_header("location", "http://cdn.example.com/2.mp3?a=1");
    way.assert_header("cache-control", "public, max-age=300");
    way.assert_header("x-robots-tag", "noindex");

    storage::put("music/c/0123456789abcdef0123456789abcdef01234567-s.jpg", vec![1; 20]).await?;
    let picture = app.get("/music/c/0123456789abcdef0123456789abcdef01234567-s.jpg").await;
    picture.assert_ok().assert_header("content-type", "image/jpeg");
    for other in [
        "/music/c/..%2Ft%2Fx.jpg",
        "/music/t/short.mp3",
        "/music/c/0123456789abcdef0123456789abcdef01234567.jpg",
    ] {
        app.get(other).await.assert_status(404);
    }
    Ok(())
}
