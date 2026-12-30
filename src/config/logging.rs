use laravel::config::logging::{LogChannel, Logging};
use laravel::config::{self, Env};

/// Production-ready logging configuration.
/// In `production`, when `LOG_CHANNEL` is unset, writes to both `stderr` (for systemd/Docker)
/// and `daily` (`storage/logs/laravel.YYYY-MM-DD.log`, retained for `LOG_DAILY_DAYS`, default 14).
#[config::section]
fn logging(env: &Env) -> Logging {
    let mut logging = Logging::from_env(env);
    let is_prod = env
        .get::<String>("APP_ENV")
        .is_some_and(|e| e.eq_ignore_ascii_case("production"));
    if is_prod && env.get::<String>("LOG_CHANNEL").is_none() {
        logging.channels = vec![LogChannel::stderr(), LogChannel::daily()];
    }
    if logging.days == 0 && env.get::<usize>("LOG_DAILY_DAYS").is_none() {
        logging.days = 14;
    }
    logging
}
