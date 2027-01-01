//! The profile each client app gets for a customer's nodes, as PHP Irboard's app/Protocols writes them.

pub mod clash;
pub mod feed;
pub mod groups;
pub mod json;
pub mod mieru;
pub mod mihomo;
pub mod outbound;
pub mod php;
pub mod registry;
pub mod servers;
pub mod ssh_keys;
pub mod sudoku;
pub mod template;
pub mod transport;
pub mod xhttp;
pub mod yaml;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use php::Row;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{LazyLock, Mutex, PoisonError},
};

/// The customer a profile is made for, and what its headers say about them.
#[derive(Debug, Clone)]
pub struct Account {
    pub id: u64,
    pub uuid: String,
    pub token: String,
    pub uploaded: i64,
    pub downloaded: i64,
    pub quota: i64,
    /// None for a package that never ends.
    pub expires: Option<i64>,
}

/// The panel a profile comes from.
#[derive(Debug, Clone)]
pub struct Site {
    pub name: String,
    pub url: String,
    /// The directory of the templates.
    pub rules: PathBuf,
}

/// What a client app is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// The client apps with a profile of their own, in the order PHP Irboard looks for their names. The Clash family is
/// last: several of its programs have "clash" in their name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Mihomo,
    ClashVerge,
    ClashNyanpasu,
    ClashMeta,
    Clash,
}

impl Client {
    /// The client a flag or a `User-Agent` stands for.
    pub fn of(flag: &str) -> Option<Self> {
        const CLIENTS: [(&str, Client); 5] = [
            ("mihomo", Client::Mihomo),
            ("verge", Client::ClashVerge),
            ("nyanpasu", Client::ClashNyanpasu),
            ("meta", Client::ClashMeta),
            ("clash", Client::Clash),
        ];
        let flag = flag.to_lowercase();
        CLIENTS
            .iter()
            .find(|(name, _)| flag.contains(name))
            .map(|(_, client)| *client)
    }
}

/// The profile a client gets for a customer's nodes, and its headers.
pub fn answer(client: Client, account: &Account, servers: &[Row], site: &Site) -> laravel::Result<Answer> {
    let flavour = match client {
        Client::Mihomo | Client::ClashMeta => clash::Flavour::Meta,
        Client::ClashVerge | Client::ClashNyanpasu => clash::Flavour::Verge,
        Client::Clash => clash::Flavour::Plain,
    };
    let mut headers = vec![
        ("subscription-userinfo", account.userinfo()),
        ("profile-update-interval", "24".to_owned()),
        (
            "content-disposition",
            format!("attachment;filename*=UTF-8''{}", raw_url_encode(&site.name)),
        ),
    ];
    if client == Client::Clash {
        headers.push(("profile-web-page-url", site.url.clone()));
    }
    Ok(Answer {
        headers,
        body: clash::profile(flavour, account, servers, site)?,
    })
}

impl Account {
    /// What clients show of the package; a package without an end has an empty one.
    fn userinfo(&self) -> String {
        let (up, down, total) = (self.uploaded, self.downloaded, self.quota);
        let expires = self.expires.map(|at| at.to_string()).unwrap_or_default();
        format!("upload={up}; download={down}; total={total}; expire={expires}")
    }
}

/// PHP's `rawurlencode`.
pub fn raw_url_encode(text: &str) -> String {
    const KEPT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    utf8_percent_encode(text, KEPT).to_string()
}

/// Says once why customers do not get a node in a client, for the administrator who looks for it there.
fn left_out(server: &Row, reason: &'static str) {
    static SAID: LazyLock<Mutex<HashSet<(String, &'static str)>>> = LazyLock::new(Mutex::default);
    let node = ["type", "id", "updated_at"]
        .map(|column| php::text_of(server, &[column]))
        .join("-");
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if said.len() > 10_000 {
        said.clear();
    }
    if said.insert((node, reason)) {
        tracing::warn!(
            target: "irboard::profiles",
            id = php::text_of(server, &["id"]), kind = php::text_of(server, &["type"]), name = php::text_of(server, &["name"]),
            reason, "a node is left out of profiles whose client would refuse them for it"
        );
    }
}
