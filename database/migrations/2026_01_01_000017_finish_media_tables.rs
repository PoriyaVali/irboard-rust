use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("music_tracks", |t| {
            t.integer("bitrate").default(0);
        })
        .await?;
    for sql in [
        // How long a song lasts was kept in seconds; the apps read milliseconds.
        "UPDATE music_tracks SET duration = duration * 1000 WHERE duration > 0 AND duration < 10000",
        // A day was the second it began in Tehran; it is a number such as 20261231, the same song once in it.
        "UPDATE music_downloads SET day = CAST(strftime('%Y%m%d', day, 'unixepoch') AS INTEGER) WHERE day > 100000000",
        "DELETE FROM music_downloads WHERE id NOT IN (SELECT min(id) FROM music_downloads GROUP BY user_id, day, track_id)",
        "DROP INDEX IF EXISTS music_downloads_user_day",
        "CREATE UNIQUE INDEX music_downloads_user_day_track ON music_downloads(user_id, day, track_id)",
        // What people played and downloaded, for the statistics and the list of the month.
        "CREATE TABLE music_days (track_id INTEGER NOT NULL, day INTEGER NOT NULL, plays INTEGER NOT NULL DEFAULT 0, \
         downloads INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (track_id, day)) WITHOUT ROWID",
        "CREATE INDEX music_days_day ON music_days(day)",
    ] {
        tx.query(sql).statement().await?;
    }
    Ok(())
}
