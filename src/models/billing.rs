use laravel::{model::model, time::Timestamp};

#[model]
pub struct Plan {
    pub id: u64,
    pub name: String,
    pub quota_gib: i64,
    pub months: i32,
    pub price: i64,
    pub enabled: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Order {
    pub id: u64,
    pub user_id: u64,
    pub plan_id: u64,
    pub name: String,
    pub amount: i64,
    pub status: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Posting {
    pub id: u64,
    pub user_id: u64,
    pub amount: i64,
    pub reference: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Subscription {
    pub id: u64,
    pub user_id: u64,
    pub plan_id: u64,
    pub expires: i64,
    pub quota_bytes: i64,
    pub used_bytes: i64,
    pub uploaded: i64,
    /// When a node last reported traffic of the account, 0 for never.
    #[default]
    pub online_at: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
