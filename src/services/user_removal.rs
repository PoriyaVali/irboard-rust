//! Deleting accounts for good, one or thousands of them.
//!
//! What only the account itself could still read goes with it. What others read stays under its
//! number, as PHP Irboard leaves it: what an inviter has earned, the receipts nobody may show a
//! second time, what a reseller sold, what was handed out for a product, an agent's replies in the
//! tickets of customers, and the traffic and charges the panel's totals are made of. No other
//! account ever gets that number.

use crate::models::{Administrator, MusicUpload, User, UserProfile};
use laravel::{
    db::{self, col},
    model::update,
    storage,
};

/// Accounts deleted in one transaction. The nodes' reports wait for it to end.
const AT_ONCE: usize = 500;

/// The rows that go with an account, by the column that names it. A table comes after those that
/// refer to it; `orders` and `tickets` have rows of their own, which `remove` deletes first.
const OWN_ROWS: [&str; 25] = [
    "access_keys",
    "administrators",
    "api_sessions",
    "coupon_usages",
    "giftcard_usages",
    "invite_codes",
    "loyalty_logs",
    "mirror_exports",
    "music_downloads",
    "music_likes",
    "music_uploads",
    "node_alive_users",
    "orders",
    "postings",
    "quick_login_tokens",
    "reserved_plans",
    "sessions",
    "stat_user_devices",
    "subscriptions",
    "telegram_bot_states",
    "telegram_link_codes",
    "tickets",
    "user_groups",
    "user_networks",
    "user_profiles",
];

/// Delete one account. Neither the caller's own nor the last administrator's can be.
pub async fn delete_user(admin_id: u64, target: u64) -> laravel::Result<()> {
    if admin_id == target {
        return Err(laravel::abort_with(422, "نمی‌توانید حساب خودتان را حذف کنید."));
    }
    if User::find(target).await?.is_none() {
        return Err(laravel::abort_with(404, "کاربر یافت نشد."));
    }
    if Administrator::check(target).await? && Administrator::query().count().await? <= 1 {
        return Err(laravel::abort_with(422, "نمی‌توانید آخرین مدیر سیستم را حذف کنید."));
    }
    remove(&[target]).await?;
    tracing::warn!(target: "irboard::security", admin_id, target, "user permanently deleted");
    Ok(())
}

/// Delete these accounts, leaving out the caller's own and every administrator's. Returns how many
/// were deleted. They go in batches: when one fails, those before it are gone and the answer says so.
pub async fn delete_users(admin_id: u64, targets: &[u64]) -> laravel::Result<usize> {
    let kept: Vec<u64> = Administrator::query().pluck(Administrator::user_id).await?;
    let targets: Vec<u64> = targets
        .iter()
        .copied()
        .filter(|id| *id != admin_id && !kept.contains(id))
        .collect();
    let mut deleted = 0;
    for batch in targets.chunks(AT_ONCE) {
        match remove(batch).await {
            Ok(count) => deleted += count,
            Err(error) => {
                tracing::error!(target: "irboard::security", admin_id, deleted, of = targets.len(), error = %error,
                    "deleting users failed");
                return Err(laravel::abort_with(
                    500,
                    format!("حذف انبوه کامل نشد؛ {deleted} کاربر حذف شد."),
                ));
            }
        }
    }
    tracing::warn!(target: "irboard::security", admin_id, deleted, "users permanently deleted");
    Ok(deleted)
}

async fn remove(accounts: &[u64]) -> laravel::Result<usize> {
    let ids: Vec<i64> = accounts.iter().map(|id| *id as i64).collect();
    let list = serde_json::to_string(&ids)?;
    let now = laravel::now().timestamp();
    db::transaction(async |_| {
        // What waited for the payment of their orders goes back on the shelf.
        db::query!(
            "UPDATE product_items SET status = 0, order_id = NULL, reserved_at = NULL, updated_at = {now} \
             WHERE status = 1 AND order_id IN ( \
                 SELECT id FROM orders WHERE user_id IN (SELECT value FROM json_each({list})))"
        )
        .update()
        .await?;
        db::query!(
            "DELETE FROM order_extras WHERE order_id IN ( \
                 SELECT id FROM orders WHERE user_id IN (SELECT value FROM json_each({list})))"
        )
        .delete()
        .await?;
        db::query!(
            "DELETE FROM ticket_messages WHERE ticket_id IN ( \
                 SELECT id FROM tickets WHERE user_id IN (SELECT value FROM json_each({list})))"
        )
        .delete()
        .await?;
        let uploads: Vec<String> = MusicUpload::query()
            .filter(MusicUpload::user_id.is_in(accounts.to_vec()) & MusicUpload::status.ne("finished"))
            .pluck(MusicUpload::temp_path)
            .await?;
        for table in OWN_ROWS {
            db::table(table)
                .filter(col("user_id").is_in(ids.clone()))
                .delete()
                .await?;
        }
        // Whom they invited stays, invited by nobody.
        update!(UserProfile::query().filter(UserProfile::invite_user_id.is_in(ids.clone())) {
            invite_user_id: None::<i64>,
        })
        .await?;
        let deleted = User::query().filter(User::id.is_in(accounts.to_vec())).delete().await?;
        db::after_commit(move || async move {
            for path in uploads.iter().filter(|path| !path.is_empty()) {
                if let Err(error) = storage::delete(path).await {
                    tracing::warn!(target: "irboard::security", path, error = %error, "unfinished upload not deleted");
                }
            }
            Ok(())
        })
        .await?;
        Ok(deleted as usize)
    })
    .await
}
