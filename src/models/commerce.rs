use laravel::{model::model, time::Timestamp};

#[model]
pub struct PlanExtra {
    pub id: u64,
    pub plan_id: u64,
    pub group_id: Option<i64>,
    pub content: String,
    pub sort: i32,
    pub capacity_limit: Option<i32>,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub reset_traffic_method: Option<i32>,
    pub renew: bool,
    pub show: bool,
    pub carry_over_days: bool,
    pub month_price: Option<i64>,
    pub quarter_price: Option<i64>,
    pub half_year_price: Option<i64>,
    pub year_price: Option<i64>,
    pub two_year_price: Option<i64>,
    pub three_year_price: Option<i64>,
    pub onetime_price: Option<i64>,
    pub reset_price: Option<i64>,
    pub usd_prices_json: String,
    pub last_exchange_rate: i64,
    pub custom_key: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct OrderExtra {
    pub id: u64,
    pub order_id: u64,
    pub trade_no: String,
    pub period: String,
    pub order_type: i32,
    pub coupon_id: Option<i64>,
    pub discount_amount: i64,
    pub balance_amount: i64,
    pub surplus_amount: i64,
    pub refund_amount: i64,
    /// The orders (JSON list of ids) whose unused rest pays for `surplus_amount`: this order
    /// replaces the plan they bought instead of waiting for it to run out.
    pub surplus_order_ids: Option<String>,
    pub loyalty_points: i64,
    pub loyalty_amount: i64,
    pub payment_id: Option<i64>,
    /// The gateway fee checkout added; the bank is asked for the order's amount plus this.
    pub handling_amount: Option<i64>,
    pub callback_no: Option<String>,
    pub is_gift: bool,
    pub gift_coupon_id: Option<i64>,
    pub gift_code: Option<String>,
    pub custom_snapshot: Option<String>,
    pub product_id: Option<i64>,
    pub product_snapshot: Option<String>,
    pub exchange_rate: i64,
    pub source: String,
    pub paid_at: Option<i64>,
    pub commission_status: i32,
    pub commission_balance: i64,
    /// What the inviters have been paid for this order.
    pub actual_commission_balance: Option<i64>,
    pub invite_user_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct ReservedPlan {
    pub id: u64,
    pub user_id: u64,
    pub order_id: Option<i64>,
    pub plan_id: i64,
    pub period: String,
    pub quota_bytes: i64,
    pub duration_days: i32,
    pub custom_snapshot: Option<String>,
    pub status: i32,
    pub activated_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Payment {
    pub id: u64,
    pub uuid: String,
    pub payment: String,
    pub name: String,
    pub icon: Option<String>,
    pub config_json: String,
    pub notify_domain: Option<String>,
    pub handling_fee_fixed: Option<i64>,
    pub handling_fee_percent: Option<String>,
    pub enable: bool,
    pub sort: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct PaymentTrack {
    pub id: u64,
    pub track_id: String,
    pub order_id: i64,
    pub user_id: i64,
    pub trade_no: String,
    /// The method the link was asked from.
    pub payment_id: Option<i64>,
    pub amount: i64,
    pub method: String,
    pub is_used: bool,
    pub used_at: Option<i64>,
    pub status: String,
    pub inquiry_fails: i32,
    pub last_checked_at: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct CardPayment {
    pub id: u64,
    pub order_id: i64,
    pub user_id: u64,
    pub trade_no: String,
    pub expected_amount: i64,
    pub paid_amount: Option<i64>,
    /// What an unequal transfer put into the customer's wallet.
    pub wallet_amount: Option<i64>,
    pub card_number: String,
    pub card_holder: String,
    pub tracking_number: Option<String>,
    pub tracking_fingerprint: Option<String>,
    pub amount_fingerprint: Option<String>,
    pub receipt_path: Option<String>,
    pub receipt_file_id: Option<String>,
    pub status: String,
    pub duplicate_warning: bool,
    pub reject_reason: Option<String>,
    pub claimed_at: Option<i64>,
    pub claim_ip: Option<String>,
    pub claim_user_agent: Option<String>,
    pub verified_at: Option<i64>,
    pub verified_by: Option<i64>,
    pub expires_at: i64,
    pub telegram_message_id: Option<i64>,
    pub telegram_chat_id: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Coupon {
    pub id: u64,
    pub code: String,
    pub name: String,
    pub coupon_type: i32,
    pub value: i64,
    pub show: bool,
    pub limit_use: Option<i32>,
    pub limit_use_with_user: Option<i32>,
    pub limit_plan_ids: String,
    pub limit_period: String,
    pub owner_user_id: Option<i64>,
    pub is_gift: bool,
    pub gift_plan_id: Option<i64>,
    pub gift_period: Option<String>,
    pub gift_custom_snapshot: Option<String>,
    pub used_count: i32,
    pub started_at: i64,
    pub ended_at: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct CouponUsage {
    pub id: u64,
    pub coupon_id: u64,
    pub user_id: u64,
    pub order_id: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Giftcard {
    pub id: u64,
    pub code: String,
    pub name: String,
    pub card_type: i32,
    pub value: i64,
    pub plan_id: Option<i64>,
    pub limit_use: i32,
    pub used_count: i32,
    pub started_at: i64,
    pub ended_at: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct GiftcardUsage {
    pub id: u64,
    pub giftcard_id: u64,
    pub user_id: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct InviteCode {
    pub id: u64,
    pub user_id: u64,
    pub code: String,
    pub status: i32,
    pub pv: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct CommissionLog {
    pub id: u64,
    pub invite_user_id: u64,
    pub user_id: u64,
    pub trade_no: String,
    pub order_amount: i64,
    pub get_amount: i64,
    pub level: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct LoyaltyLog {
    pub id: u64,
    pub user_id: u64,
    pub points: i64,
    pub balance_after: i64,
    pub reason: String,
    pub reference: String,
    pub order_id: Option<i64>,
    pub meta_json: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
