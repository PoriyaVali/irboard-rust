use crate::models::{Administrator, Ticket, TicketMessage, User, UserProfile};
use laravel::{
    auth::Authenticated,
    db,
    inertia::{self, Page, props},
    model::{create, update},
    prelude::*,
    validation::invalid,
};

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

async fn visible(user_id: u64, id: u64) -> laravel::Result<Ticket> {
    if Administrator::check(user_id).await? {
        return Ticket::find_or_fail(id).await;
    }
    let ticket = Ticket::find_or_fail(id).await?;
    if ticket.user_id == user_id {
        return Ok(ticket);
    }
    let viewer_is_staff = UserProfile::first_where(UserProfile::user_id.eq(user_id))
        .await?
        .is_some_and(|p| p.is_staff);
    if viewer_is_staff {
        let owner_invited_by_staff = UserProfile::first_where(UserProfile::user_id.eq(ticket.user_id))
            .await?
            .is_some_and(|p| p.invite_user_id == Some(user_id as i64) && !p.is_staff);
        if owner_invited_by_staff && !Administrator::check(ticket.user_id).await? {
            return Ok(ticket);
        }
    }
    Err(laravel::abort(404))
}

pub async fn show(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Page> {
    let ticket = visible(user.id, id).await?;
    let messages = TicketMessage::query()
        .filter(TicketMessage::ticket_id.eq(id))
        .order_by(TicketMessage::id.asc())
        .get()
        .await?;
    Ok(inertia::render("Thread", props! {ticket,messages,viewer => user.id}))
}

pub async fn open(user: Authenticated<User>, Valid(form): Valid<Open>) -> laravel::Result<Redirect> {
    if !(0..=2).contains(&form.level) {
        invalid!(level => "اولویت معتبر نیست");
    }
    let uid = user.id;
    let id = db::transaction(async |_| {
        if Ticket::query()
            .filter(Ticket::user_id.eq(uid) & Ticket::closed.eq(false))
            .first()
            .await?
            .is_some()
        {
            invalid!(subject => "ابتدا درخواست باز قبلی را ببندید.");
        }
        let ticket = create!(Ticket {
            user_id: uid,
            subject: &form.subject,
            level: form.level,
            closed: false
        })
        .await?;
        create!(TicketMessage {
            ticket_id: ticket.id,
            user_id: uid,
            message: &form.message
        })
        .await?;
        Ok(ticket.id)
    })
    .await?;
    Ok(Redirect::to(format!("/tickets/{id}")))
}

pub async fn reply(
    user: Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<Reply>,
) -> laravel::Result<Redirect> {
    db::transaction(async |_| {
        if visible(user.id, id).await?.closed {
            invalid!(message => "درخواست بسته شده است.");
        }
        create!(TicketMessage {
            ticket_id: id,
            user_id: user.id,
            message: &form.message
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(format!("/tickets/{id}")))
}

pub async fn close(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let mut ticket = visible(user.id, id).await?;
    update!(ticket { closed: true }).await?;
    Ok(Redirect::to("/dashboard"))
}
