use laravel::{model::model, time::Timestamp};

#[model]
pub struct Setting {
    pub id: u64,
    pub key: String,
    pub value: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ApiSession {
    pub id: u64,
    pub user_id: u64,
    pub guid: String,
    #[serde(skip)]
    pub token_hash: String,
    pub ip: String,
    pub ua: String,
    pub device: String,
    pub login_at: i64,
    pub last_used_at: i64,
    pub revoked_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct VerificationCode {
    pub id: u64,
    pub email: String,
    pub scope: String,
    #[serde(skip)]
    pub code_hash: String,
    pub attempts: i32,
    pub expires_at: i64,
    pub used_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct QuickLoginToken {
    pub id: u64,
    pub user_id: u64,
    #[serde(skip)]
    pub token_hash: String,
    pub redirect: String,
    pub expires_at: i64,
    pub used_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct UserProfile {
    pub id: u64,
    pub user_id: u64,
    pub banned: bool,
    pub is_staff: bool,
    pub discount: i32,
    pub invite_user_id: Option<i64>,
    /// Which orders of invited customers earn a commission: 0 or nothing as the panel is set,
    /// 1 every order, 2 the first one only.
    pub commission_type: Option<i32>,
    pub commission_rate: Option<i32>,
    pub commission_balance: i64,
    pub telegram_id: Option<i64>,
    pub google_id: Option<String>,
    pub remarks: String,
    pub device_limit: i32,
    pub speed_limit: i32,
    pub auto_renewal: bool,
    pub remind_expire: bool,
    pub remind_traffic: bool,
    pub loyalty_points: i64,
    pub loyalty_streak: i32,
    pub loyalty_streak_order: i64,
    pub device_ids: String,
    pub device_count: i32,
    pub group_id: Option<i64>,
    pub bot_step: Option<String>,
    pub bot_data: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct DeviceBan {
    pub id: u64,
    pub hash: String,
    pub batch_id: String,
    pub reason: String,
    pub banned_user_ids: String,
    pub prior_banned_ids: String,
    pub admin_user_id: i64,
    pub reverted_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct UserNetwork {
    pub id: u64,
    pub user_id: u64,
    pub device_hash: String,
    pub transport: String,
    pub operator: String,
    pub mnc: String,
    pub asn: String,
    pub network_name: String,
    pub seen_at: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct AuditLog {
    pub id: u64,
    pub user_id: Option<i64>,
    pub level: String,
    pub channel: String,
    pub title: String,
    pub host: String,
    pub method: String,
    pub uri: String,
    pub ip: String,
    pub status: i32,
    pub detail: String,
    pub data: String,
    pub context: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MailLog {
    pub id: u64,
    pub email: String,
    pub subject: String,
    pub template: String,
    pub error: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
