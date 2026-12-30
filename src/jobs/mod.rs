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
