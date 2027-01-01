//! What the panel does for the nodes: V2bX asks with its token for a node's settings and users, and
//! reports traffic, devices and its own health.

pub mod config;
pub mod devices;
pub mod gateway;
pub mod identity;
pub mod managed;
pub mod traffic;
pub mod users;
pub mod xhttp;

use crate::services::settings;

/// Seconds between two times a node asks for its settings and users.
pub async fn pull_interval() -> laravel::Result<i64> {
    interval("server_pull_interval", 5).await
}

/// Seconds between two reports of a node.
pub async fn push_interval() -> laravel::Result<i64> {
    interval("server_push_interval", 10).await
}

/// Nothing usable means a minute; a typo such as 1 must not turn every node into a flood.
async fn interval(key: &str, least: i64) -> laravel::Result<i64> {
    let seconds = settings::get(key)
        .await?
        .and_then(|text| text.trim().parse::<f64>().ok())
        .map_or(0, |seconds| seconds as i64);
    Ok(if seconds <= 0 { 60 } else { seconds.max(least) })
}
