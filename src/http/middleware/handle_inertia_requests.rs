use crate::http::middleware::secure_path;
use crate::models::{Administrator, User, UserProfile};
use crate::services::settings;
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
        let admin_base_path = if is_admin {
            format!("/{}", secure_path::active_secure_path().await)
        } else {
            "/admin".to_owned()
        };
        let currency_symbol = settings::get_or("currency_symbol", "تومان")
            .await
            .unwrap_or_else(|_| "تومان".to_owned());
        Ok(props! {
            name => laravel::config().app.name.clone(),
            status => request.session().ok().and_then(|session| session.get::<String>("status")),
            nav_admin => is_admin,
            nav_staff => is_staff,
            admin_base_path,
            currency_symbol,
        })
    }

    fn configure(&self, config: inertia::Config) -> inertia::Config {
        config.encrypt_history(true)
    }

    fn error_page(&self) -> Option<&str> {
        Some("Error")
    }
}
