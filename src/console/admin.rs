use crate::models::{Administrator, User};
use laravel::console::{Console, command};
use laravel::model::create;

/// Grant or revoke dashboard administration for an existing user.
#[command("admin:access")]
async fn access(email: String, #[arg(long)] revoke: bool, console: &mut Console) -> laravel::Result<()> {
    let user = User::query()
        .filter(User::email.eq(email.trim().to_lowercase()))
        .first_or_fail()
        .await?;
    if revoke {
        Administrator::query()
            .filter(Administrator::user_id.eq(user.id))
            .delete()
            .await?;
    } else if !Administrator::check(user.id).await? {
        create!(Administrator { user_id: user.id }).await?;
    }
    console.success(format!("User {}: admin = {}", user.id, !revoke));
    Ok(())
}
