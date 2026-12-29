use laravel::config::database::{ConnectionConfig, Database, SqliteJournalMode, SqliteOptions, SqliteSynchronous};
use laravel::config::{self, Env};
use laravel::time::ToSpan;

/// Production-tuned SQLite configuration (WAL mode, NORMAL sync, 15s busy timeout,
/// foreign keys enforced, in-memory temp store, and 32 MiB page cache) paired with
/// Redis for cache, sessions, and queues so SQLite only handles durable business writes.
#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);

    let sqlite = SqliteOptions::new()
        .filename("database/irboard.sqlite")
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(15.seconds())
        .foreign_keys(true)
        .statement_cache_capacity(256);

    let connection = ConnectionConfig::sqlite(sqlite)
        .initialize("PRAGMA journal_mode = WAL")
        .initialize("PRAGMA synchronous = NORMAL")
        .initialize("PRAGMA busy_timeout = 15000")
        .initialize("PRAGMA foreign_keys = ON")
        .initialize("PRAGMA temp_store = MEMORY")
        .initialize("PRAGMA cache_size = -32000");

    database.add_connection("sqlite", connection).apply_env(env);

    database
}
