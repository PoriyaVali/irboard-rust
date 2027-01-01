use laravel::foundation::ApplicationBuilder;
use laravel::{Application, inertia, prelude::*, time::ToSpan};

use crate::http::middleware::{ApiCompatMiddleware, AuditLogMiddleware, HandleInertiaRequests, SecurePathRewrite};
use crate::routes;
use crate::services::{refusal::Refusal, website_users::WebsiteUsers};

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_schema(laravel::db::schema!("database/schema"))
        .with_auth(|auth, _| {
            auth.session::<WebsiteUsers>();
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
            // The app goes by the code in the answer; a page shows the message like any other.
            errors.dont_report::<Refusal>();
            errors.render(|error: &Refusal, request, status| {
                let api = request.wants_json() || request.path().starts_with("/api/");
                api.then(|| (status, Json(error.answer())).into_response())
            });
            errors.report_all(|err| {
                tracing::error!(target: "irboard::error", error = %err, "unhandled application error");
            });
        })
        // The scheduler counts in UTC, and the panel's day begins at 16:00 of it (`calendar`). An
        // overlap lock always gets the time after which a run counts as dead: without one that is a
        // day, and a restart in the middle of a run would stop the task until then.
        .with_schedule(|schedule, _| {
            schedule.command("schedule:heartbeat").every_minute();
            for command in ["reserved:activate", "orders:expire", "ticket:check", "agent:run"] {
                schedule
                    .command(command)
                    .every_minute()
                    .without_overlapping_for(10.minutes());
            }
            schedule
                .command("backup:send --scheduled")
                .every_minute()
                .without_overlapping_for(2.hours());

            // Payments nobody came back for, and the way to the bank.
            schedule
                .command("payment:proxy-check")
                .every_five_minutes()
                .without_overlapping_for(5.minutes());
            schedule
                .command("payment:check-pending")
                .every_five_minutes()
                .without_overlapping_for(10.minutes());
            schedule
                .command("payment:check-pending --check-cancelled")
                .hourly()
                .without_overlapping_for(55.minutes());
            schedule
                .command("payment:health")
                .every_ten_minutes()
                .without_overlapping_for(10.minutes());
            for (command, at) in [
                ("payment:expire-old-tracks", "18:00"),
                ("payment:cleanup-tracks", "19:00"),
                ("payment:audit --hours=72", "01:00"),
            ] {
                schedule
                    .command(command)
                    .daily_at(at)
                    .without_overlapping_for(2.hours());
            }

            schedule
                .command("device:sample")
                .every_five_minutes()
                .without_overlapping_for(10.minutes());
            schedule
                .command("server:check")
                .every_five_minutes()
                .without_overlapping_for(10.minutes());
            schedule
                .command("renewal:check")
                .every_ten_minutes()
                .without_overlapping_for(8.minutes());
            schedule
                .command("renewal:health")
                .every_three_hours()
                .without_overlapping_for(30.minutes());
            schedule
                .command("check:commission")
                .every_fifteen_minutes()
                .without_overlapping_for(14.minutes());
            // The market is asked every quarter of an hour; the runs in between find a young reading
            // and only look at the prices.
            schedule
                .command("exchange:sync")
                .every_five_minutes()
                .without_overlapping_for(10.minutes());
            schedule
                .command("exchange:watch")
                .every_fifteen_minutes()
                .without_overlapping_for(14.minutes());
            schedule
                .command("mirror:build")
                .hourly()
                .without_overlapping_for(30.minutes());
            // Works once a day, with the first run after midnight: a panel that was off then has
            // not lost its customers' new month.
            schedule
                .command("traffic:reset")
                .hourly()
                .without_overlapping_for(55.minutes());
            for (command, at) in [
                ("stats:aggregate", "16:10"),
                ("log:prune", "16:30"),
                ("music:clean", "20:20"),
                ("renewal:daily-report", "02:00"),
                ("remind:send", "03:30"),
            ] {
                schedule
                    .command(command)
                    .daily_at(at)
                    .without_overlapping_for(2.hours());
            }
        })
}

pub fn create() -> Application {
    configure().create()
}
