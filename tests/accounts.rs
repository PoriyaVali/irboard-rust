use app::models::{Administrator, Ticket, TicketMessage, User};
use laravel::{model::create, testing::prelude::*};

#[laravel::test]
async fn session_lifecycle(app: Application) -> laravel::Result<()> {
    app.get("/dashboard").await.assert_redirect_to("/");
    let signup = app
        .post("/register")
        .form([
            ("name", "کاربر"),
            ("email", "Person@example.org"),
            ("password", "Example-Secure-2026"),
            ("password_confirmation", "Example-Secure-2026"),
        ])
        .await;
    signup.assert_redirect_to("/dashboard").assert_authenticated();
    let user = User::first_where(User::email.eq("person@example.org")).await?.unwrap();
    app.get("/dashboard").with_cookies_from(&signup).await.assert_ok();
    app.post("/logout").with_cookies_from(&signup).await.assert_guest();
    app.get("/dashboard").with_cookies_from(&signup).await.assert_redirect();
    app.post("/login")
        .form([("email", "person@example.org"), ("password", "wrong")])
        .await
        .assert_guest();
    app.post("/login")
        .form([("email", "PERSON@example.org"), ("password", "Example-Secure-2026")])
        .await
        .assert_authenticated_as(&user);
    Ok(())
}

#[laravel::test]
async fn support_is_private_and_closed_threads_are_immutable(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let staff = User::factory().create().await?;
    create!(Administrator { user_id: staff.id }).await?;
    let form = json!({"subject":"اتصال","message":"پیام","level":1});
    app.post("/tickets")
        .acting_as(&owner)
        .json(form.clone())
        .await
        .assert_redirect();
    let ticket = Ticket::first_where(Ticket::user_id.eq(owner.id)).await?.unwrap();
    let url = format!("/tickets/{}", ticket.id);
    app.post("/tickets")
        .acting_as(&owner)
        .json(form)
        .await
        .assert_status(422);
    app.get(&url).acting_as(&other).await.assert_not_found();
    let reply = format!("{url}/reply");
    let close = format!("{url}/close");
    let message = json!({"message":"پاسخ"});
    app.post(&reply)
        .acting_as(&other)
        .json(message.clone())
        .await
        .assert_not_found();
    app.post(&close).acting_as(&other).await.assert_not_found();
    app.post(&reply)
        .acting_as(&staff)
        .json(message.clone())
        .await
        .assert_redirect();
    app.post(&close).acting_as(&owner).await.assert_redirect();
    app.post(&reply)
        .acting_as(&owner)
        .json(message)
        .await
        .assert_status(422);
    assert_eq!(TicketMessage::query().get().await?.len(), 2);
    Ok(())
}
