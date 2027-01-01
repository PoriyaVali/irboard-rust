use crate::models::Posting;
use laravel::db;
use std::collections::BTreeMap;

/// What is in a customer's wallet: the sum of everything that went in and out.
pub async fn balance(uid: u64) -> laravel::Result<i64> {
    Ok(Posting::query()
        .filter(Posting::user_id.eq(uid))
        .sum(Posting::amount)
        .await?
        .unwrap_or(0))
}

/// The same for every account that ever had anything in it.
pub async fn balances() -> laravel::Result<BTreeMap<u64, i64>> {
    let sums = db::query!("SELECT user_id, sum(amount) FROM postings GROUP BY user_id")
        .select_as::<(u64, i64)>()
        .await?;
    Ok(sums.into_iter().collect())
}
