use crate::models::{AccessKey, Subscription};
use base64::prelude::Engine as _;
use laravel::model::{create, update};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
pub fn hash(value: &str) -> String {
    base64::prelude::BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}

pub async fn issue(uid: u64, rotate: bool) -> laravel::Result<()> {
    let token = secret();
    let uuid = Uuid::new_v4().to_string();
    if let Some(mut key) = AccessKey::first_where(AccessKey::user_id.eq(uid)).await? {
        if rotate {
            update!(key {
                token: &token,
                uuid: &uuid
            })
            .await?;
        }
    } else {
        create!(AccessKey {
            user_id: uid,
            token: &token,
            uuid: &uuid
        })
        .await?;
    }
    Ok(())
}

pub fn active(sub: &Subscription) -> bool {
    (sub.expires == 0 || sub.expires > laravel::now().timestamp().as_second()) && sub.used_bytes < sub.quota_bytes
}
