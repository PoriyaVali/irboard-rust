use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::http::middleware::HandleInertiaRequests;
use crate::models::User;
use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .api(routes::api::routes)
                .channels(routes::channels::routes)
                .health("/up");
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests));
            });
        })
        .with_schedule(|schedule, _| {
            schedule.command("reserved:activate").every_minute();
            schedule.command("orders:expire").every_minute();
            schedule.command("renewal:check").every_ten_minutes();
            schedule.command("exchange:sync").every_fifteen_minutes();
            schedule.command("mirror:build").hourly();
            schedule.command("stats:aggregate").daily_at("00:10");
        })
}

pub fn create() -> Application {
    configure().create()
}
