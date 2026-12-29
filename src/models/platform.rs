use laravel::{model::model, time::Timestamp};

#[model]
pub struct TelegramLinkCode {
    pub id: u64,
    pub user_id: u64,
    #[serde(skip)]
    pub code_hash: String,
    pub expires_at: i64,
    pub used_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct BotChannel {
    pub id: u64,
    pub chat_id: String,
    pub title: String,
    pub invite_link: String,
    pub enabled: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct BotText {
    pub id: u64,
    pub platform: String,
    pub title: String,
    pub body: String,
    pub image_url: Option<String>,
    pub file_id: Option<String>,
    pub download_url: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ResellerLog {
    pub id: u64,
    pub staff_id: u64,
    pub user_id: u64,
    pub plan_id: i64,
    pub period: String,
    pub original_price: i64,
    pub paid_price: i64,
    pub discount_percent: i32,
    pub action: String,
    pub note: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct MirrorExport {
    pub id: u64,
    pub user_id: u64,
    pub token_sha256: String,
    pub payload_json: String,
    pub built_at: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct DailyStat {
    pub id: u64,
    pub day: i64,
    pub order_count: i64,
    pub order_total: i64,
    pub commission_count: i64,
    pub commission_total: i64,
    pub paid_count: i64,
    pub paid_total: i64,
    pub register_count: i64,
    pub invite_count: i64,
    pub transfer_used_total: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct TelegramBotState {
    pub id: u64,
    pub telegram_id: i64,
    pub user_id: Option<i64>,
    pub step: String,
    pub data_json: String,
    pub test_count: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
