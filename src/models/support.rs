use laravel::{model::model, time::Timestamp};

#[model]
pub struct Ticket {
    pub id: u64,
    pub user_id: u64,
    pub subject: String,
    pub level: i32,
    pub closed: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct TicketMessage {
    pub id: u64,
    pub user_id: u64,
    pub ticket_id: u64,
    pub message: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[model]
pub struct Administrator {
    pub id: u64,
    pub user_id: u64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Administrator {
    pub async fn check(id: u64) -> laravel::Result<bool> {
        Ok(Self::first_where(Self::user_id.eq(id)).await?.is_some())
    }
}
