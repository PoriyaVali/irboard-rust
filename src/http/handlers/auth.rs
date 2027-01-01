use crate::models::User;
use crate::services::{old_passwords, website_users};
use axum::http::HeaderMap;
use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::inertia::{self, Inertia, Page, props};
use laravel::prelude::*;
use laravel::validation::invalid;

pub async fn show() -> Page {
    inertia::render("Welcome", props! { registering => false })
}

pub async fn signup() -> laravel::Result<Page> {
    let config = crate::services::settings::guest_config().await?;
    Ok(inertia::render(
        "Welcome",
        props! { registering => true, registration => config },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct Registration {
    #[validate(required, max_length(80))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(254), unique(User::email))]
    email: String,
    #[validate(required, password, confirmed)]
    password: Password,
    invite_code: Option<String>,
    email_code: Option<String>,
    recaptcha_data: Option<String>,
}

pub async fn register(
    auth: Auth<User>,
    headers: HeaderMap,
    axum::Extension(ip): axum::Extension<std::net::IpAddr>,
    Valid(form): Valid<Registration>,
) -> laravel::Result<Redirect> {
    let input = serde_json::json!({"name":form.name,"email":form.email,"password":form.password.as_str(),
        "invite_code":form.invite_code,"email_code":form.email_code,"recaptcha_data":form.recaptcha_data});
    let user = super::api_guest::register_account(&headers, ip, &input, false).await?;
    auth.login(&user).await?;
    Ok(Redirect::to("/dashboard"))
}

#[laravel::input]
#[validate(anyone)]
pub struct Login {
    #[transform(lowercase)]
    #[validate(required, email, max_length(254))]
    email: String,
    #[validate(required)]
    password: Password,
}

pub async fn login(auth: Auth<User>, form: Valid<Login>) -> laravel::Result<Redirect> {
    old_passwords::prepare(&form.email, form.password.as_str()).await?;
    let Some(user) = auth.validate(&form.email, &form.password).await? else {
        invalid!(email => "ایمیل یا رمز عبور اشتباه است");
    };
    // Only somebody who knows the password is told that the account is blocked.
    if website_users::blocked(user.id).await? {
        invalid!(email => "حساب کاربری شما مسدود شده است");
    }
    auth.login(&user).await?;
    Ok(Redirect::to("/dashboard"))
}

pub async fn logout(auth: Auth<User>, inertia: Inertia) -> laravel::Result<Redirect> {
    auth.logout().await?;
    inertia.clear_history();
    Ok(Redirect::to("/"))
}
