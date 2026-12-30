use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, model};

use crate::http::middleware::{ApiCompatMiddleware, AuditLogMiddleware, HandleInertiaRequests, SecurePathRewrite};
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
            let trusted = std::env::var("TRUSTED_PROXIES").unwrap_or_else(|_| "127.0.0.1,::1".to_owned());
            let entries: Vec<&str> = trusted.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            if !entries.is_empty()
                && let Err(err) = middleware.try_trust_proxies(entries)
            {
                tracing::warn!("invalid TRUSTED_PROXIES entry ignored: {err}");
            }
            middleware.trust_forwarded_headers([
                "X-Forwarded-For",
                "X-Forwarded-Proto",
                "X-Forwarded-Host",
                "X-Forwarded-Port",
            ]);
            // Prepend inserts at index 0: ApiCompatMiddleware -> SecurePathRewrite -> AuditLogMiddleware.
            middleware.prepend(AuditLogMiddleware);
            middleware.prepend(SecurePathRewrite);
            middleware.prepend(ApiCompatMiddleware);
            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests));
            });
        })
        .with_errors(|errors, config| {
            errors.capture_backtraces(!config.app.env.is_production());
            errors.report_all(|err| {
                tracing::error!(target: "irboard::error", error = %err, "unhandled application error");
            });
        })
        .with_schedule(|schedule, _| {
            schedule
                .command("schedule:heartbeat")
                .every_minute()
                .without_overlapping();
            schedule
                .command("reserved:activate")
                .every_minute()
                .without_overlapping();
            schedule.command("orders:expire").every_minute().without_overlapping();
            schedule
                .command("payment:proxy-check")
                .every_five_minutes()
                .without_overlapping();
            schedule
                .command("payment:check-pending")
                .every_five_minutes()
                .without_overlapping();
            schedule
                .command("server:check")
                .every_five_minutes()
                .without_overlapping();
            schedule
                .command("renewal:check")
                .every_ten_minutes()
                .without_overlapping();
            schedule
                .command("exchange:sync")
                .every_fifteen_minutes()
                .without_overlapping();
            schedule.command("mirror:build").hourly().without_overlapping();
            schedule.command("check:commission").hourly().without_overlapping();
            schedule.command("remind:send").hourly().without_overlapping();
            schedule.command("ticket:check").hourly().without_overlapping();
            schedule
                .command("traffic:reset")
                .daily_at("00:05")
                .without_overlapping();
            schedule
                .command("stats:aggregate")
                .daily_at("00:10")
                .without_overlapping();
            schedule
                .command("renewal:daily-report")
                .daily_at("00:10")
                .without_overlapping();
            schedule.command("music:clean").daily_at("03:00").without_overlapping();
            schedule.command("log:prune").daily_at("03:30").without_overlapping();
            schedule
                .command("backup:send --scheduled")
                .every_minute()
                .without_overlapping();
        })
}

pub fn create() -> Application {
    configure().create()
}
