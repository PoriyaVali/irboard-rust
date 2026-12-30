use crate::models::{Administrator, Ticket, User, UserProfile};
use laravel::auth::Authenticated;
use laravel::inertia::{self, Page, props};

#[laravel::auth::page(home)]
pub async fn show(user: Authenticated<User>) -> laravel::Result<Page> {
    let admin = Administrator::check(user.id).await?;
    let mut query = Ticket::query();
    if !admin {
        let is_staff = UserProfile::first_where(UserProfile::user_id.eq(user.id))
            .await?
            .is_some_and(|p| p.is_staff);
        if is_staff {
            let mut ids: Vec<u64> = UserProfile::query()
                .filter(UserProfile::invite_user_id.eq(Some(user.id as i64)))
                .get()
                .await?
                .into_iter()
                .filter(|p| !p.is_staff)
                .map(|p| p.user_id)
                .collect();
            ids.push(user.id);
            query = query.filter(Ticket::user_id.is_in(ids));
        } else {
            query = query.filter(Ticket::user_id.eq(user.id));
        }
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
