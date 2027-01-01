use crate::{
    models::{Administrator, TicketMessage, User, UserProfile},
    services::{
        payments,
        tickets::{self, Line, Search},
    },
};
use axum::Extension;
use laravel::{
    auth::Authenticated,
    inertia::{self, Page, props},
    prelude::*,
    validation::invalid,
};
use serde_json::json;
use std::net::IpAddr;

#[laravel::input]
#[validate(anyone)]
pub struct Open {
    #[validate(required, max_length(120))]
    subject: String,
    #[validate(required, max_length(4000))]
    message: String,
    level: i32,
}

#[laravel::input]
#[validate(anyone)]
pub struct Reply {
    #[validate(required, max_length(4000))]
    message: String,
}

/// A ticket for whom it concerns: its owner, the reseller who brought them, every administrator.
async fn visible(user_id: u64, id: u64) -> laravel::Result<Line> {
    if Administrator::check(user_id).await? {
        return Search::everything().find(id).await;
    }
    let own = Search::of(user_id).find(id).await;
    if own.is_ok() {
        return own;
    }
    let reseller = UserProfile::first_where(UserProfile::user_id.eq(user_id))
        .await?
        .is_some_and(|profile| profile.is_staff);
    if reseller {
        return Search::of_customers_of(user_id).find(id).await;
    }
    own
}

pub async fn show(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Page> {
    let ticket = visible(user.id, id).await?;
    let messages = TicketMessage::query()
        .filter(TicketMessage::ticket_id.eq(id))
        .order_by(TicketMessage::id.asc())
        .get()
        .await?;
    // Whose turn it is: the customer's once support has answered, support's at any time.
    let may_write = ticket.status == 0 && ticket.reply_status == 1 || ticket.user_id != user.id;
    let ticket = json!({
        "id": ticket.id,
        "user_id": ticket.user_id,
        "subject": ticket.subject,
        "level": ticket.level,
        "closed": ticket.status != 0,
    });
    Ok(inertia::render(
        "Thread",
        props! {ticket, messages, viewer => user.id, may_write},
    ))
}

pub async fn open(
    user: Authenticated<User>,
    Extension(ip): Extension<IpAddr>,
    Valid(form): Valid<Open>,
) -> laravel::Result<Redirect> {
    if !(0..=2).contains(&form.level) {
        invalid!(level => "اولویت معتبر نیست");
    }
    let address = ip.to_string();
    match tickets::open(user.id, &form.subject, form.level, &form.message, Some(&address)).await {
        Ok(ticket) => Ok(Redirect::to(format!("/tickets/{}", ticket.id))),
        Err(error) if error.status() == 422 => invalid!(subject => payments::why(&error)),
        Err(error) => Err(error),
    }
}

pub async fn reply(
    user: Authenticated<User>,
    Extension(ip): Extension<IpAddr>,
    Params(id): Params<u64>,
    Valid(form): Valid<Reply>,
) -> laravel::Result<Redirect> {
    let ticket = visible(user.id, id).await?;
    let written = if ticket.user_id == user.id {
        let address = ip.to_string();
        tickets::reply(user.id, id, &form.message, true, Some(&address)).await
    } else {
        tickets::answer(id, user.id, &form.message).await
    };
    match written {
        Ok(_) => Ok(Redirect::to(format!("/tickets/{id}"))),
        Err(error) if error.status() == 422 => invalid!(message => payments::why(&error)),
        Err(error) => Err(error),
    }
}

pub async fn close(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    tickets::close(visible(user.id, id).await?.id).await?;
    Ok(Redirect::to("/dashboard"))
}
