use laravel::config::database::{ConnectionConfig, Database, SqliteJournalMode, SqliteOptions, SqliteSynchronous};
use laravel::config::{self, Env};
use laravel::time::ToSpan;

fn sqlite_path_from_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    if trimmed.contains(":memory:") {
        return None;
    }
    let without_scheme = trimmed
        .strip_prefix("sqlite://")
        .or_else(|| trimmed.strip_prefix("sqlite:"))?;
    let path = without_scheme.split('?').next().unwrap_or("").trim();
    if path.is_empty() { None } else { Some(path) }
}

/// Production-tuned SQLite configuration (WAL mode, NORMAL sync, 15s busy timeout,
/// foreign keys enforced, statement cache 256, in-memory temp store, and 32 MiB page cache).
/// Preserves `SqliteOptions` even when `DATABASE_URL` points to a SQLite file path.
#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);
    let db_url = env.get::<String>("DATABASE_URL");
    let max_connections = env.get::<u32>("DB_MAX_CONNECTIONS");
    let time_precision = env.get("DB_TIME_PRECISION");

    let mut connection = match db_url.as_deref() {
        Some(url) if url.contains(":memory:") => ConnectionConfig::new(url.to_owned()),
        Some(url) => {
            let path = sqlite_path_from_url(url).unwrap_or("database/irboard.sqlite");
            let sqlite = SqliteOptions::new()
                .filename(path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .busy_timeout(15.seconds())
                .foreign_keys(true)
                .statement_cache_capacity(256);
            ConnectionConfig::sqlite(sqlite)
        }
        None => {
            let sqlite = SqliteOptions::new()
                .filename("database/irboard.sqlite")
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .busy_timeout(15.seconds())
                .foreign_keys(true)
                .statement_cache_capacity(256);
            ConnectionConfig::sqlite(sqlite)
        }
    };

    connection = connection
        .initialize("PRAGMA journal_mode = WAL")
        .initialize("PRAGMA synchronous = NORMAL")
        .initialize("PRAGMA busy_timeout = 15000")
        .initialize("PRAGMA foreign_keys = ON")
        .initialize("PRAGMA temp_store = MEMORY")
        .initialize("PRAGMA cache_size = -32000");

    if let Some(max) = max_connections {
        connection.max_connections = max;
    }
    if let Some(precision) = time_precision {
        connection.time_precision = precision;
    }

    database.add_connection("sqlite", connection);

    database
}
