use crate::models::{AccessKey, Node, Plan, User};
use crate::services::{access, commerce, content, platform, settings};
use laravel::console::{Console, command};
use laravel::model::update;

/// Activate queued reserved plans for users whose current subscription expired or ran out of quota.
#[command("reserved:activate")]
async fn activate_reserved(console: &mut Console) -> laravel::Result<()> {
    let n = commerce::activate_due_reserved_plans().await?;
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
    let n = commerce::run_auto_renewals().await?;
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

/// Refresh USD exchange rate and sync USD-pegged plan prices.
#[command("exchange:sync")]
async fn sync_exchange(#[arg(long)] rate: Option<i64>, console: &mut Console) -> laravel::Result<()> {
    let current = settings::refresh_exchange_rate(rate).await?;
    let plans = settings::sync_plan_usd_prices().await?;
    console.success(format!("Exchange rate = {current}; updated {plans} plan(s)."));
    Ok(())
}

/// Aggregate daily platform statistics for today (UTC).
#[command("stats:aggregate")]
async fn aggregate_stats(console: &mut Console) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let day = now - now % 86400;
    let stat = platform::aggregate_daily_stats(day).await?;
    console.success(format!(
        "Aggregated day {}: orders={}, paid={}, users={}",
        stat.day, stat.order_count, stat.paid_count, stat.register_count
    ));
    Ok(())
}

/// Run all enabled music and app AI agent sources.
#[command("agent:run")]
async fn run_agents(console: &mut Console) -> laravel::Result<()> {
    let sources = crate::models::AgentSource::query()
        .filter(crate::models::AgentSource::enabled.eq(true))
        .get()
        .await?;
    let mut total = 0usize;
    for s in sources {
        total += content::agent_run_source(s.id).await.unwrap_or(0);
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

/// Import exported legacy PHP Irboard JSON data into SQLite atomically.
#[command("irboard:import")]
async fn import_legacy(path: String, #[arg(long)] dry_run: bool, console: &mut Console) -> laravel::Result<()> {
    let raw = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| laravel::abort_with(422, format!("Cannot read {path}: {e}")))?;
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| laravel::abort_with(422, format!("Invalid JSON in {path}: {e}")))?;
    let report = platform::import_legacy_json(&parsed, dry_run).await?;
    console.line(serde_json::to_string_pretty(&report).unwrap_or_default());
    Ok(())
}

/// Print a summary of plans, users, and nodes in the local SQLite database.
#[command("irboard:status")]
async fn status(console: &mut Console) -> laravel::Result<()> {
    let users = User::query().get().await?.len();
    let plans = Plan::query().get().await?.len();
    let nodes = Node::query().get().await?.len();
    let keys = AccessKey::query().get().await?.len();
    let overview = platform::stat_overview().await?;
    console.line(format!(
        "users={users} plans={plans} nodes={nodes} access_keys={keys} active_subs={} open_tickets={}",
        overview["active_subscriptions"], overview["open_tickets"]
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
