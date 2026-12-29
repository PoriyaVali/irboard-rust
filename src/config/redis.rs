use laravel::config::redis::{ConnectionConfig, Redis};
use laravel::config::{self, Env};

fn url_selects_database(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if scheme.ends_with("unix") {
        return rest
            .split_once('?')
            .map(|(_, q)| q.split('&').any(|pair| pair.starts_with("db=")))
            .unwrap_or(false);
    }
    let after_authority = rest.split_once('/').map(|(_, path)| path).unwrap_or("");
    let path_only = after_authority.split(['?', '#']).next().unwrap_or("");
    !path_only.trim_matches('/').is_empty()
}

/// Dedicated Redis logical databases so cache flushes never evict user sessions or queued jobs:
/// - `default` -> `REDIS_DB` (default `0`): general Redis operations & distributed cache locks
/// - `cache`   -> `REDIS_CACHE_DB` (default `1`): `CACHE_STORE=redis`
/// - `session` -> `REDIS_SESSION_DB` (default `2`): `SESSION_DRIVER=redis`, `SESSION_CONNECTION=session`
/// - `queue`   -> `REDIS_QUEUE_DB` (default `3`): `QUEUE_CONNECTION=redis`, `REDIS_QUEUE_CONNECTION=queue`
#[config::section]
fn redis(env: &Env) -> Redis {
    let mut redis = Redis::from_env(env);
    let url: String = env
        .get("REDIS_URL")
        .unwrap_or_else(|| "redis://127.0.0.1:6379".to_owned());

    let explicit_db = url_selects_database(&url);
    let session_db = env.get::<u32>("REDIS_SESSION_DB").unwrap_or(2);
    let queue_db = env.get::<u32>("REDIS_QUEUE_DB").unwrap_or(3);

    let mut session_conn = ConnectionConfig::new(&url);
    let mut queue_conn = ConnectionConfig::new(&url);
    if !explicit_db {
        session_conn = session_conn.database(session_db);
        queue_conn = queue_conn.database(queue_db);
    }

    redis.add_connection("session", session_conn);
    redis.add_connection("queue", queue_conn);
    redis
}
