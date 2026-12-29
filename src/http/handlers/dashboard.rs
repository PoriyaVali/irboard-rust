use crate::models::{Administrator, Ticket, User};
use laravel::auth::Authenticated;
use laravel::inertia::{self, Page, props};

#[laravel::auth::page(home)]
pub async fn show(user: Authenticated<User>) -> laravel::Result<Page> {
    let admin = Administrator::check(user.id).await?;
    let mut query = Ticket::query();
    if !admin {
        query = query.filter(Ticket::user_id.eq(user.id));
    }
    let tickets = query
        .order_by(Ticket::closed.asc())
        .order_by(Ticket::id.desc())
        .paginate(20)
        .await?;
    let current = Ticket::query()
        .filter(Ticket::user_id.eq(user.id) & Ticket::closed.eq(false))
        .first()
        .await?
        .map(|ticket| ticket.id);
    Ok(inertia::render(
        "Dashboard",
        props! { account => serde_json::json!({"id":user.id,"name":user.name,"email":user.email}), tickets, admin, current },
    ))
}
