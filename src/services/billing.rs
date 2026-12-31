use crate::models::Posting;

/// What is in a customer's wallet: the sum of everything that went in and out.
pub async fn balance(uid: u64) -> laravel::Result<i64> {
    Ok(Posting::query()
        .filter(Posting::user_id.eq(uid))
        .sum(Posting::amount)
        .await?
        .unwrap_or(0))
}
