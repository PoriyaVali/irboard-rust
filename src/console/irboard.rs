use crate::models::{AccessKey, Node, Order, Plan, User, UserProfile};
use crate::services::payments::{
    money,
    recovery::{self, Recovery},
};
use crate::services::{
    access, commerce, commissions, content, delivery, exchange, loyalty, loyalty_history, nodes, payments, php_import,
    platform, renewals, settings, statistics,
};
use laravel::console::{Console, command};
use laravel::model::update;

/// Activate queued reserved plans for users whose current subscription expired or ran out of quota.
#[command("reserved:activate")]
async fn activate_reserved(console: &mut Console) -> laravel::Result<()> {
    let n = delivery::activate_due().await?;
    console.success(format!("Activated {n} reserved plan(s)."));
    Ok(())
}

/// Expire stale pending orders and card-to-card payment claims.
#[command("orders:expire")]
async fn expire_orders(console: &mut Console) -> laravel::Result<()> {
    let (orders, cards) = commerce::expire_pending_orders_and_cards().await?;
    console.success(format!("Expired {orders} order(s) and {cards} card payment(s)."));
    Ok(())
}

/// Execute due wallet auto-renewals for opted-in users.
#[command("renewal:check")]
async fn check_renewals(console: &mut Console) -> laravel::Result<()> {
    let n = renewals::run().await?;
    console.success(format!("Auto-renewed {n} subscription(s)."));
    Ok(())
}

/// Build offline subscription snapshots for the Iran mirror relay (drmobjay).
#[command("mirror:build")]
async fn build_mirror(console: &mut Console) -> laravel::Result<()> {
    let n = platform::build_mirror_snapshots().await?;
    console.success(format!("Built {n} mirror snapshot(s)."));
    Ok(())
}

/// Read the dollar rate when the last reading is a quarter of an hour old, and work the prices of the
/// plans priced in dollars out from it. `--rate` uses that number instead of the market from now on;
/// `--rate=0` goes back to the market.
#[command("exchange:sync")]
async fn sync_exchange(#[arg(long)] rate: Option<i64>, console: &mut Console) -> laravel::Result<()> {
    if let Some(rate) = rate {
        exchange::set_manual((rate != 0).then_some(rate)).await?;
    }
    let current = exchange::refresh(rate.is_some()).await?;
    let plans = exchange::sync_prices(false).await?;
    console.success(format!("Exchange rate = {current}; updated {plans} plan(s)."));
    Ok(())
}

/// Tell the admins on Telegram when the dollar rate stops updating.
#[command("exchange:watch")]
async fn watch_exchange(#[arg(long)] test: bool, console: &mut Console) -> laravel::Result<()> {
    let sent = if test {
        exchange::test_alarm().await?
    } else {
        exchange::watch().await?
    };
    console.success(format!("{sent} message(s)."));
    Ok(())
}

/// Work the toman prices of the plans priced in dollars out from the rate in use; `--force` also
/// those that already are. `--reverse` works their dollar prices out from the toman ones.
#[command("plan:sync-prices")]
async fn sync_plan_prices(
    #[arg(long)] force: bool,
    #[arg(long)] reverse: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let rate = exchange::refresh(false).await?;
    let plans = if reverse {
        exchange::sync_usd_prices().await?
    } else {
        exchange::sync_prices(force).await?
    };
    console.success(format!("Exchange rate = {rate}; updated {plans} plan(s)."));
    Ok(())
}

/// Count yesterday for the dashboard's chart, and the days before it that nobody has counted.
#[command("stats:aggregate")]
async fn aggregate_stats(console: &mut Console) -> laravel::Result<()> {
    let stat = statistics::count_days().await?;
    console.success(format!(
        "Aggregated day {}: orders={}, paid={}, users={}",
        stat.day, stat.order_count, stat.paid_count, stat.register_count
    ));
    Ok(())
}

/// Look at the sources of songs and apps whose time has come.
#[command("agent:run")]
async fn run_agents(console: &mut Console) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let sources = crate::models::AgentSource::query()
        .filter(crate::models::AgentSource::enabled.eq(true))
        .get()
        .await?;
    let mut total = 0usize;
    for source in sources {
        let next = source.last_run_at.map_or(0, |at| at + i64::from(source.every) * 60);
        if next <= now {
            total += content::agent_run_source(source.id).await.unwrap_or(0);
        }
    }
    console.success(format!("Agents added {total} new candidate item(s)."));
    Ok(())
}

/// Reset a user's password from the local server CLI.
#[command("user:reset-password")]
async fn reset_password(email: String, password: String, console: &mut Console) -> laravel::Result<()> {
    let mut user = User::query()
        .filter(User::email.eq(email.trim().to_ascii_lowercase()))
        .first_or_fail()
        .await?;
    let pw = laravel::hash::make(&password).await?;
    update!(user { password: pw }).await?;
    crate::services::auth_api::revoke_all_sessions(user.id).await?;
    console.success(format!("Password reset and sessions revoked for user {}.", user.id));
    Ok(())
}

/// Grant or revoke reseller/staff privileges for an existing user.
#[command("staff:access")]
async fn staff_access(
    email: String,
    #[arg(long)] discount: Option<i32>,
    #[arg(long)] revoke: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let user = User::query()
        .filter(User::email.eq(email.trim().to_ascii_lowercase()))
        .first_or_fail()
        .await?;
    let mut prof = crate::services::auth_api::ensure_profile(user.id).await?;
    let next_disc = discount.unwrap_or(prof.discount).clamp(0, 100);
    update!(prof {
        is_staff: !revoke,
        discount: next_disc,
    })
    .await?;
    console.success(format!(
        "User {}: staff = {}, discount = {}%",
        user.id, !revoke, next_disc
    ));
    Ok(())
}

/// Bring a panel of PHP Irboard over, from the file scripts/export_php_irboard.py made of it.
#[command("irboard:import")]
async fn import_php(
    path: String,
    /// Do everything, tell what would happen and take it back.
    #[arg(long)]
    dry_run: bool,
    /// Empty this panel first.
    #[arg(long)]
    replace: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let options = php_import::Options { dry_run, replace };
    let report = Box::pin(php_import::run(std::path::Path::new(&path), options)).await?;
    for line in report.lines() {
        console.line(line);
    }
    if dry_run {
        console.success("این اجرا آزمایشی بود و چیزی ذخیره نشد.");
    } else {
        console.success("انتقال انجام شد.");
    }
    Ok(())
}

/// Print a summary of plans, users, and nodes in the local SQLite database.
#[command("irboard:status")]
async fn status(console: &mut Console) -> laravel::Result<()> {
    let plans = Plan::query().count().await?;
    let nodes = Node::query().count().await?;
    let keys = AccessKey::query().count().await?;
    let overview = statistics::overview().await?;
    let cfg = laravel::config();
    console.line(format!(
        "users={} plans={plans} nodes={nodes} access_keys={keys} active_subs={} open_tickets={} db={} cache={} session={:?} queue={}",
        overview.total_users,
        overview.active_subscriptions,
        overview.open_tickets,
        cfg.database.default,
        cfg.cache.default,
        cfg.session.driver,
        cfg.queue.default,
    ));
    Ok(())
}

/// Set a global Irboard setting key from the CLI (e.g. server_token, mirror_secret, telegram_bot_token).
#[command("setting:set")]
async fn set_setting(key: String, value: String, console: &mut Console) -> laravel::Result<()> {
    settings::set(key.trim(), value).await?;
    console.success(format!("Saved setting '{}'.", key.trim()));
    Ok(())
}

/// Rotate the global V2bX server_token and print it once.
#[command("server:token")]
async fn rotate_server_token(console: &mut Console) -> laravel::Result<()> {
    let tok = access::secret();
    settings::set("server_token", &tok).await?;
    console.line(format!("server_token={tok}"));
    Ok(())
}

/// Check Iran payment proxy connectivity and alert admins on state transitions.
#[command("payment:proxy-check")]
async fn payment_proxy_check(console: &mut Console) -> laravel::Result<()> {
    let report = payments::proxy::check().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Ask Zibal what became of the payment links nobody came back from, and settle the paid ones.
#[command("payment:check-pending")]
async fn payment_check_pending(
    /// Look at cancelled orders as well, and further back.
    #[arg(long)]
    check_cancelled: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let recovery = if check_cancelled {
        Recovery::with_cancelled()
    } else {
        Recovery::default()
    };
    let report = recovery::check_pending(recovery).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Give up payment links nobody paid through.
#[command("payment:expire-old-tracks")]
async fn payment_expire_old_tracks(
    #[arg(long, default_value_t = 48)] hours: i64,
    console: &mut Console,
) -> laravel::Result<()> {
    let n = recovery::expire_old_tracks(hours).await?;
    console.success(format!("Expired {n} payment link(s)."));
    Ok(())
}

/// Forget payment links that are done with.
#[command("payment:cleanup-tracks")]
async fn payment_cleanup_tracks(
    #[arg(long, default_value_t = 48)] hours: i64,
    console: &mut Console,
) -> laravel::Result<()> {
    let n = recovery::clean_up_tracks(hours).await?;
    console.success(format!("Removed {n} payment link(s)."));
    Ok(())
}

/// Check overall payment gateway and card-to-card queue health.
#[command("payment:health")]
async fn payment_health(console: &mut Console) -> laravel::Result<()> {
    let report = recovery::health_check().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Reset monthly/anniversary/yearly traffic counters according to plan reset methods.
#[command("traffic:reset")]
async fn reset_traffic(console: &mut Console) -> laravel::Result<()> {
    let n = commerce::reset_monthly_traffic().await?;
    console.success(format!("Reset traffic for {n} subscription(s)."));
    Ok(())
}

/// Send expiry and low-traffic reminder notifications via email and Telegram.
#[command("remind:send")]
async fn send_reminds(console: &mut Console) -> laravel::Result<()> {
    let report = commerce::send_remind_notifications().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Detect offline nodes and notify admins on Telegram.
#[command("server:check")]
async fn check_servers(console: &mut Console) -> laravel::Result<()> {
    let report = platform::check_servers_health().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Auto-close stale open support tickets beyond the configured inactivity window.
#[command("ticket:check")]
async fn check_tickets(console: &mut Console) -> laravel::Result<()> {
    let n = platform::auto_close_stale_tickets().await?;
    console.success(format!("Closed {n} stale ticket(s)."));
    Ok(())
}

/// Prune unfinished music upload sessions older than 24 hours.
#[command("music:clean")]
async fn clean_music(console: &mut Console) -> laravel::Result<()> {
    let report = platform::clean_orphan_music().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Export a database backup (SQLite snapshot + JSON) and upload it to Telegram via `sendDocument`.
#[command("backup:send")]
async fn send_backup(
    #[arg(long, default_value_t = false)] scheduled: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let report = if scheduled {
        platform::run_scheduled_backup_if_due().await?
    } else {
        platform::send_scheduled_backup().await?
    };
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Update scheduler liveness heartbeat timestamp in cache (Redis DB 1 in production).
#[command("schedule:heartbeat")]
async fn schedule_heartbeat(console: &mut Console) -> laravel::Result<()> {
    use laravel::time::ToSpan;
    let now = laravel::now().timestamp().as_second();
    laravel::cache::put(crate::services::logging::SCHEDULE_HEARTBEAT_KEY, &now, 10.minutes()).await?;
    console.line(format!("heartbeat={now}"));
    Ok(())
}

/// Prune old system/audit/mail logs and historical traffic stats (PHP `reset:log` parity).
#[command("log:prune")]
async fn prune_logs(
    #[arg(long, default_value_t = 30)] log_days: i64,
    #[arg(long, default_value_t = 60)] stat_days: i64,
    console: &mut Console,
) -> laravel::Result<()> {
    let report = crate::services::logging::prune_old_logs(log_days, stat_days).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Alias for `log:prune` matching PHP Irboard's `reset:log` command.
#[command("reset:log")]
async fn reset_log_alias(console: &mut Console) -> laravel::Result<()> {
    let report = crate::services::logging::prune_old_logs(30, 60).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Settle pending affiliate commissions on paid orders (PHP `check:commission` parity).
#[command("check:commission")]
async fn check_commission(console: &mut Console) -> laravel::Result<()> {
    let report = commissions::check().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Credit loyalty points for what customers bought before the club was switched on. Only reports
/// unless `--apply` is given, and may be run again: nothing is credited twice.
#[command("loyalty:backfill")]
async fn loyalty_backfill(
    #[arg(long)] apply: bool,
    /// Do not tell the customers on Telegram.
    #[arg(long)]
    no_notify: bool,
    #[arg(long)] user: Option<u64>,
    /// How many Telegram messages to send in a second.
    #[arg(long, default_value_t = 20)]
    per_second: usize,
    console: &mut Console,
) -> laravel::Result<()> {
    let rules = loyalty::Rules::read().await?;
    if apply && !rules.enabled {
        return Err(laravel::Error::msg(
            "امتیاز وفاداری در تنظیمات خاموش است؛ ابتدا آن را روشن کنید، بعد دوباره اجرا کنید.",
        ));
    }
    let notify = !no_notify && !settings::get_or("telegram_bot_token", "").await?.trim().is_empty();
    let carrying = loyalty_history::carrying_plans().await?;
    let mut buyers = User::query().filter(
        User::id.is_in(
            Order::query()
                .filter(Order::status.is_in(["paid", "completed", "discounted", "refunded"]))
                .select_column(Order::user_id),
        ),
    );
    if let Some(user) = user {
        buyers = buyers.filter(User::id.eq(user));
    }
    let mut sum = loyalty_history::Earlier::default();
    let (mut accounts, mut skipped, mut notices) = (0, 0, 0);
    let mut top = Vec::new();
    for buyer in buyers.order_by(User::id.asc()).get().await? {
        let earlier = if apply {
            loyalty_history::credit(buyer.id, &rules, &carrying, notify).await?
        } else {
            match UserProfile::first_where(UserProfile::user_id.eq(buyer.id)).await? {
                Some(profile) => {
                    let mut earlier = loyalty_history::of(&profile, &rules, &carrying).await?;
                    earlier.notified = notify && earlier.counts() && profile.telegram_id.is_some() && !profile.banned;
                    earlier
                }
                None => continue,
            }
        };
        if earlier.orders + earlier.bonuses > 0 && earlier.total() <= 0 {
            skipped += 1;
            continue;
        }
        if !earlier.counts() {
            continue;
        }
        if earlier.notified {
            notices += 1;
            if apply && notices % per_second.max(1) == 0 {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
        accounts += 1;
        sum.orders += earlier.orders;
        sum.points += earlier.points;
        sum.bonuses += earlier.bonuses;
        sum.bonus += earlier.bonus;
        top.push((buyer.id, buyer.email, earlier));
    }

    let count = |number: usize| money(number as i64);
    console.line(if apply {
        "امتیاز خریدهای قبلی ثبت شد."
    } else {
        "گزارش (چیزی ثبت نشد):"
    });
    console.line(format!("کاربران: {}", count(accounts)));
    console.line(format!("خریدها: {} - امتیاز: {}", count(sum.orders), money(sum.points)));
    console.line(format!(
        "جایزه‌های خرید پشت‌سرهم: {} - امتیاز: {}",
        count(sum.bonuses),
        money(sum.bonus)
    ));
    let worth = match rules.point_toman {
        0 => String::new(),
        toman => format!(" (ارزش خرج‌کردن: {} تومان)", money(sum.total() * toman)),
    };
    console.line(format!("جمع امتیاز: {}{worth}", money(sum.total())));
    if skipped > 0 {
        console.line(format!(
            "کنار گذاشته شد (جمع سابقه منفی یا صفر، به‌خاطر برگشت مبلغ به کیف پول): {}",
            count(skipped)
        ));
    }
    console.line(format!("پیام تلگرام: {}", count(notices)));
    if !top.is_empty() {
        top.sort_by_key(|(id, _, earlier)| (-earlier.total(), *id));
        console.table(
            ["id", "email", "خرید", "امتیاز خرید", "جایزه", "جمع"],
            top.iter().take(10).map(|(id, email, earlier)| {
                [
                    id.to_string(),
                    email.clone(),
                    count(earlier.orders),
                    money(earlier.points),
                    money(earlier.bonus),
                    money(earlier.total()),
                ]
            }),
        );
    }
    if !apply && accounts > 0 {
        console.line("برای ثبت: irboard-rust loyalty:backfill --apply");
    }
    Ok(())
}

/// Audit recent paid orders and card-to-card claims for anomalies.
#[command("payment:audit")]
async fn payment_audit(
    #[arg(long, default_value_t = 48)] hours: i64,
    /// Settle what Zibal can still confirm.
    #[arg(long)]
    fix: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let report = payments::audit::audit(hours).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    if fix {
        let recovery = Recovery {
            hours,
            ..Recovery::with_cancelled()
        };
        let report = recovery::check_pending(recovery).await?;
        console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    }
    Ok(())
}

/// Summarize yesterday's auto-renewal count and revenue and notify admins on Telegram.
#[command("renewal:daily-report")]
async fn renewal_daily_report(console: &mut Console) -> laravel::Result<()> {
    let report = renewals::daily_report().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Find or delete non-admin users whose subscriptions expired more than `--days` ago (dry-run by default).
#[command("user:clear")]
async fn clear_users(
    #[arg(long, default_value_t = 90)] days: i64,
    #[arg(long)] apply: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let report = platform::clear_inactive_users(days, apply).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Reset a user's traffic counters and/or access token/UUID.
#[command("user:reset")]
async fn reset_user(
    email: String,
    #[arg(long)] traffic: bool,
    #[arg(long)] secret: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let do_traffic = traffic || !secret;
    let report = platform::reset_user_account(&email, do_traffic, secret).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Check auto-renewal readiness and flag opted-in users with insufficient balance.
#[command("renewal:health")]
async fn renewal_health(console: &mut Console) -> laravel::Result<()> {
    let report = renewals::health().await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Note how many devices each account has online now, for the day's peak and average.
#[command("device:sample")]
async fn sample_devices(console: &mut Console) -> laravel::Result<()> {
    let accounts = nodes::devices::sample().await?;
    console.line(format!("{accounts} account(s) online."));
    Ok(())
}
