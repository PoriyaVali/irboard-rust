use crate::models::{Administrator, User, UserProfile};
use laravel::inertia::{self, Props, props};
use laravel::prelude::*;

pub struct HandleInertiaRequests;

impl inertia::Middleware for HandleInertiaRequests {
    async fn share(&self, request: &Request) -> laravel::Result<Props> {
        let mut is_admin = false;
        let mut is_staff = false;
        if let Some(user) = request.user::<User>().await.ok().flatten() {
            let uid = user.id;
            is_admin = Administrator::check(uid).await.unwrap_or(false);
            is_staff = UserProfile::first_where(UserProfile::user_id.eq(uid))
                .await
                .ok()
                .flatten()
                .is_some_and(|p| p.is_staff);
        }
        Ok(props! {
            name => laravel::config().app.name.clone(),
            status => request.session().ok().and_then(|session| session.get::<String>("status")),
            nav_admin => is_admin,
            nav_staff => is_staff,
        })
    }

    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}
