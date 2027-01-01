//! Who is signed in to the website.

use crate::models::{User, UserProfile};
use laravel::{
    auth::{RememberToken, UserProvider},
    container::singleton,
    db,
    hash::PasswordHash,
    model::update,
};

/// The website's users. One that is blocked is signed out on its next request, on every device, as
/// the sessions of the app's API are.
pub struct WebsiteUsers;

#[singleton]
async fn website_users() -> laravel::Result<WebsiteUsers> {
    Ok(WebsiteUsers)
}

impl UserProvider for WebsiteUsers {
    type User = User;

    async fn find(&self, id: &u64) -> laravel::Result<Option<User>> {
        User::query()
            .filter(User::id.eq(*id) & !is_blocked())
            .use_write_connection()
            .first()
            .await
    }

    async fn find_for_login(&self, login: &str) -> laravel::Result<Option<User>> {
        User::first_where(User::email.eq(login)).await
    }

    async fn update_password(&self, user: &User, password: &PasswordHash) -> laravel::Result<()> {
        update!(User::query().filter(User::id.eq(user.id)) { password }).await?;
        Ok(())
    }

    async fn update_remember_token(&self, user: &User, token: &str) -> laravel::Result<()> {
        // A token somebody has replaced in the meantime stays.
        let (id, held) = (user.id, user.remember_token.as_ref().map(RememberToken::as_str));
        db::query!("UPDATE users SET remember_token = {token} WHERE id = {id} AND remember_token IS {held}")
            .update()
            .await?;
        Ok(())
    }
}

fn is_blocked() -> db::Condition {
    db::raw!("EXISTS (SELECT 1 FROM user_profiles WHERE user_profiles.user_id = users.id AND banned = 1)").into()
}

/// Whether an account is blocked, for the sign-in page to say so.
pub async fn blocked(user_id: u64) -> laravel::Result<bool> {
    UserProfile::query()
        .filter(UserProfile::user_id.eq(user_id) & UserProfile::banned.eq(true))
        .exists()
        .await
}
