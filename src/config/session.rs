use laravel::config::session::{Driver, Session};
use laravel::config::{self, Env};

#[config::section]
fn session(env: &Env) -> Session {
    let mut session = Session::from_env(env);
    // The sample environment names the dedicated Redis connection "session".
    // When switching to database sessions, use the default DB instead.
    if session.driver == Driver::Database && session.connection.as_deref() == Some("session") {
        session.connection = None;
    }
    session
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_database_sessions_ignore_the_redis_alias() {
        for (driver, connection, expected) in [
            ("database", "session", None),
            ("database", "sqlite", Some("sqlite")),
            ("redis", "session", Some("session")),
        ] {
            let env = Env::from_iter([("SESSION_DRIVER", driver), ("SESSION_CONNECTION", connection)]);
            assert_eq!(session(&env).connection.as_deref(), expected);
        }
    }
}
