use laravel::queue::{Queueable, job};
use serde::{Deserialize, Serialize};

/// Background job for dispatching outbound emails via Redis queue (or sync in testing).
#[derive(Debug, Clone, Serialize, Deserialize, Queueable)]
pub struct SendMailJob {
    pub email: String,
    pub subject: String,
    pub body: String,
    pub template: String,
}

#[job(
    name = "irboard.send_mail",
    queue = "default",
    tries = 3,
    backoff = [10.seconds(), 1.minutes()],
    timeout = 30.seconds(),
)]
impl SendMailJob {
    async fn handle(self) -> laravel::Result<()> {
        crate::services::auth_api::send_plain_mail(&self.email, &self.subject, &self.body, &self.template).await
    }
}

/// One message for one Telegram chat, PHP Irboard's job of the same name.
#[derive(Debug, Clone, Serialize, Deserialize, Queueable)]
pub struct SendTelegramJob {
    pub chat: i64,
    pub text: String,
}

#[job(
    name = "irboard.send_telegram",
    queue = "default",
    tries = 3,
    backoff = [10.seconds(), 1.minutes()],
    timeout = 30.seconds(),
)]
impl SendTelegramJob {
    async fn handle(self) -> laravel::Result<()> {
        crate::services::telegram::deliver(self.chat, &self.text).await
    }
}

/// Tell the administrators about a ticket. Where the customer is may take two seconds to find out,
/// which nobody has to wait for.
#[derive(Debug, Clone, Serialize, Deserialize, Queueable)]
pub struct TicketNotice {
    pub ticket: u64,
    pub message: String,
    /// The customer goes on with a ticket; otherwise it is a new one.
    pub goes_on: bool,
    pub address: Option<String>,
}

#[job(
    name = "irboard.ticket_notice",
    queue = "default",
    tries = 3,
    backoff = [10.seconds(), 1.minutes()],
    timeout = 30.seconds(),
)]
impl TicketNotice {
    async fn handle(self) -> laravel::Result<()> {
        crate::services::tickets::notify_support(self.ticket, &self.message, self.goes_on, self.address.as_deref())
            .await
    }
}
