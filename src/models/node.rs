use laravel::{model::model, time::Timestamp};

#[model]
pub struct Node {
    pub id: u64,
    pub plan_id: u64,
    pub name: String,
    pub protocol: String,
    pub host: String,
    pub port: i32,
    #[serde(skip)]
    pub secret_hash: String,
    pub enabled: bool,
    pub seen: i64,
    /// The number this node had among those of its kind in PHP Irboard, and still has in the configuration of V2bX.
    pub number: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AccessKey {
    pub id: u64,
    pub user_id: u64,
    #[serde(skip)]
    pub token: String,
    #[serde(skip)]
    pub uuid: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct TrafficReport {
    pub id: u64,
    pub node_id: u64,
    pub receipt: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What an account used over a node in a day: the bytes as the node counted them, and what each of them
/// counted for (`2.00`: twice).
#[model]
pub struct TrafficLog {
    pub id: u64,
    pub node_id: u64,
    pub user_id: u64,
    #[default]
    pub rate: String,
    pub uploaded: i64,
    pub downloaded: i64,
    pub day: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
