use laravel::{model::model, time::Timestamp};

#[model]
pub struct ServerGroup {
    pub id: u64,
    pub name: String,
    pub addon_enabled: bool,
    pub price_per_gb: i64,
    pub addon_note: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ServerRoute {
    pub id: u64,
    pub remarks: String,
    pub match_rules: String,
    pub action: String,
    pub action_value: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct UserGroup {
    pub id: u64,
    pub user_id: u64,
    pub group_id: u64,
    pub is_paid: bool,
    pub unbilled_bytes: i64,
    pub expired_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct UserGroupUsage {
    pub id: u64,
    pub user_id: u64,
    pub group_id: u64,
    pub day: i64,
    pub bytes: i64,
    pub charged: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct NodeExtra {
    pub id: u64,
    pub node_id: u64,
    pub group_ids: String,
    pub route_ids: String,
    pub parent_id: Option<i64>,
    pub rate: String,
    pub tags: String,
    pub server_port: i32,
    pub network: String,
    pub network_settings: String,
    pub tls: i32,
    pub tls_settings: String,
    pub encryption: String,
    pub encryption_settings: String,
    pub flow: String,
    pub cipher: String,
    pub protocol_settings: String,
    pub sort: i32,
    pub show: bool,
    pub online_count: i32,
    pub load_status: String,
    pub last_push_at: i64,
    pub reporter_ip: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct NodeAliveUser {
    pub id: u64,
    pub node_id: u64,
    pub user_id: u64,
    pub ips_json: String,
    pub alive_count: i32,
    pub updated_at_ts: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct StatUserDevice {
    pub id: u64,
    pub user_id: u64,
    pub day: i64,
    pub peak: i32,
    pub samples: i32,
    pub total_count: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct StatServer {
    pub id: u64,
    pub node_id: u64,
    pub protocol: String,
    pub day: i64,
    pub uploaded: i64,
    pub downloaded: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct TunnelMap {
    pub id: u64,
    pub node_id: u64,
    pub direct_host: String,
    pub tunnel_ip: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
