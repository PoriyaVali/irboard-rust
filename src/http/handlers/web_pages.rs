use crate::http::middleware::secure_path;
use crate::models::{
    Administrator, AgentItem, AgentSource, ApiSession, AppBanner, AppCatalogItem, BotChannel, BotText, CardPayment,
    CommissionLog, Coupon, DeviceBan, Giftcard, InviteCode, KnowledgeArticle, MusicSection, MusicSectionTrack,
    MusicTrack, Node, NodeExtra, Notice, Order, OrderExtra, Payment, Plan, PlanExtra, Posting, ResellerLog,
    ReservedPlan, ServerGroup, ServerRoute, Subscription, Ticket, TicketMessage, TunnelMap, User, UserGroupUsage,
    UserNetwork, UserProfile,
};
use crate::services::payments::{
    self, cards, methods, proxy, receipts,
    recovery::{self, Recovery},
};
use crate::services::{
    addons, articles, auth_api, billing,
    calendar::{self, DAY},
    codes, commerce, commissions, content,
    custom_plan_pricing::{self, Draft},
    custom_plans::{self, Purchase, Wish},
    delivery::{self, Lasts},
    device, exchange, giftcards, logging, loyalty, music, old_passwords, platform, products, protocols,
    refusal::Refusal,
    settings, statistics, tickets,
};
use axum::extract::Query as UrlQuery;
use axum::http::header;
use axum::response::{IntoResponse, Response as AxumResponse};
use laravel::{
    auth::Authenticated,
    cache, hash,
    inertia::{self, Page, props},
    model::{create, update},
    prelude::*,
    validation::invalid,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

async fn require_web_admin(uid: u64) -> laravel::Result<()> {
    laravel::abort_unless(Administrator::check(uid).await?, 403)
}

async fn require_web_staff(uid: u64) -> laravel::Result<()> {
    let prof = auth_api::ensure_profile(uid).await?;
    laravel::abort_unless(prof.is_staff || Administrator::check(uid).await?, 403)
}

async fn admin_redirect(tab: &str) -> Redirect {
    let base = secure_path::active_secure_path().await;
    if tab.is_empty() || tab == "overview" {
        Redirect::to(format!("/{base}"))
    } else {
        Redirect::to(format!("/{base}?tab={tab}"))
    }
}

fn flash(session: &Session, msg: impl Into<String>) {
    session.put("status", msg.into());
}

/// Keep the reason of a refusal for the next page; any other error stays one.
fn say_why(session: &Session, error: laravel::Error) -> laravel::Result<()> {
    if !error.is::<Refusal>() && !error.status().is_client_error() {
        return Err(error);
    }
    flash(session, error.to_string());
    Ok(())
}

/// Say why something was refused on the page it was asked for.
fn refused_on_page(session: &Session, error: laravel::Error, page: &str) -> laravel::Result<Redirect> {
    say_why(session, error)?;
    Ok(Redirect::to(page))
}

/// The same on a tab of the admin page.
async fn refused_on_tab(session: &Session, error: laravel::Error, tab: &str) -> laravel::Result<Redirect> {
    say_why(session, error)?;
    Ok(admin_redirect(tab).await)
}

// ── Storefront, App Store & Music Page (/store) ────────────────────────────

pub async fn store_show(
    user: Authenticated<User>,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Page> {
    let uid = user.id;
    let admin = Administrator::check(uid).await?;
    let balance = billing::balance(uid).await?;
    let products = products::on_sale().await?;
    let purchases = products::purchases(uid).await?;
    let opened = match q.get("order") {
        Some(trade_no) => opened_purchase(uid, trade_no).await?,
        None => None,
    };
    let appstore = content::appstore_catalog_json(false).await?;
    let music: Value = serde_json::from_str(&music::page(uid, "").await?)?;
    Ok(inertia::render(
        "Store",
        props! { admin, balance, products, purchases, opened, appstore, music },
    ))
}

/// What one of a customer's own purchases holds, once they ask to see it.
async fn opened_purchase(user: u64, trade_no: &str) -> laravel::Result<Option<Value>> {
    let Some(extra) = OrderExtra::first_where(OrderExtra::trade_no.eq(trade_no)).await? else {
        return Ok(None);
    };
    let own = Order::query()
        .filter(Order::id.eq(extra.order_id) & Order::user_id.eq(user))
        .exists()
        .await?;
    if !own {
        return Ok(None);
    }
    let delivery = products::delivery(extra.order_id).await?;
    Ok(Some(json!({ "trade_no": trade_no, "delivery": delivery })))
}

pub async fn store_buy_product(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    let options = commerce::OrderOptions {
        source: "web",
        use_wallet: true,
    };
    let (order, extra) = match products::order(user.id, id, options).await {
        Ok(placed) => placed,
        Err(error) => return refused_on_page(&session, error, "/store"),
    };
    if order.amount == 0 {
        commerce::open_order(order.id, Some("wallet"), false).await?;
        return Ok(Redirect::to(format!("/store?order={}", extra.trade_no)));
    }
    Ok(Redirect::to("/shop"))
}

// ── Invites, Loyalty & Giftcards Page (/invites) ───────────────────────────

pub async fn invites_show(user: Authenticated<User>) -> laravel::Result<Page> {
    let uid = user.id;
    let admin = Administrator::check(uid).await?;
    let prof = auth_api::ensure_profile(uid).await?;
    let codes = InviteCode::query()
        .filter(InviteCode::user_id.eq(uid))
        .order_by(InviteCode::id.desc())
        .get()
        .await?;
    let commissions = CommissionLog::query()
        .filter(CommissionLog::invite_user_id.eq(uid) & CommissionLog::get_amount.gt(0))
        .order_by(CommissionLog::id.desc())
        .limit(30)
        .get()
        .await?;
    let loyalty = loyalty::info(uid).await?;
    let loyalty_logs = loyalty::history(uid, 1, None).await?["data"].take();
    let addons = addons::list(uid).await?["items"].take();
    let custom_plan = custom_plans::catalogue().await?;
    Ok(inertia::render(
        "Invites",
        props! {
            admin,
            commission_balance => prof.commission_balance,
            codes,
            commissions,
            loyalty,
            loyalty_logs,
            addons,
            custom_plan,
        },
    ))
}

/// Back to the page of invitations, with what was refused if something was.
fn back_to_invites<T>(session: &Session, done: laravel::Result<T>) -> laravel::Result<Redirect> {
    match done {
        Ok(_) => Ok(Redirect::to("/invites")),
        Err(error) => refused_on_page(session, error, "/invites"),
    }
}

pub async fn invites_generate(user: Authenticated<User>, session: Session) -> laravel::Result<Redirect> {
    back_to_invites(&session, commissions::new_invitation(user.id).await)
}

#[laravel::input]
#[validate(anyone)]
pub struct TransferInput {
    amount: i64,
}

pub async fn invites_transfer(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<TransferInput>,
) -> laravel::Result<Redirect> {
    back_to_invites(&session, commissions::transfer_to_wallet(user.id, form.amount).await)
}

#[laravel::input]
#[validate(anyone)]
pub struct RedeemInput {
    #[validate(required, max_length(80))]
    code: String,
}

pub async fn redeem_code(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<RedeemInput>,
) -> laravel::Result<Redirect> {
    let redeemed = giftcards::redeem(user.id, &form.code).await;
    if let Ok(redeemed) = &redeemed {
        flash(&session, redeemed.text.as_str());
    }
    back_to_invites(&session, redeemed)
}

#[laravel::input]
#[validate(anyone)]
pub struct LoyaltyRedeemInput {
    #[validate(required, max_length(16))]
    r#type: String,
    size: i64,
}

pub async fn loyalty_redeem_web(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<LoyaltyRedeemInput>,
) -> laravel::Result<Redirect> {
    back_to_invites(&session, loyalty::redeem(user.id, &form.r#type, form.size).await)
}

pub async fn addon_enable_web(
    user: Authenticated<User>,
    session: Session,
    Params(gid): Params<u64>,
) -> laravel::Result<Redirect> {
    back_to_invites(&session, addons::enable(user.id, gid).await)
}

pub async fn addon_disable_web(
    user: Authenticated<User>,
    session: Session,
    Params(gid): Params<u64>,
) -> laravel::Result<Redirect> {
    back_to_invites(&session, addons::disable(user.id, gid).await)
}

#[laravel::input]
#[validate(anyone)]
pub struct CustomOrderInput {
    volume_gb: i64,
    duration_days: i64,
    #[validate(required, max_length(64))]
    pricing_revision: String,
}

pub async fn invites_custom_order_web(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<CustomOrderInput>,
) -> laravel::Result<Redirect> {
    let wish = Wish {
        volume_gb: form.volume_gb,
        duration_days: form.duration_days,
        pricing_revision: &form.pricing_revision,
        coupon_code: "",
        is_gift: false,
    };
    let quote = match custom_plans::quote(user.id, wish).await {
        Ok(quote) => quote,
        Err(error) => return refused_on_page(&session, error, "/invites"),
    };
    let purchase = Purchase {
        quote_token: quote["quote_token"].as_str().unwrap_or_default(),
        coupon_code: "",
        is_gift: false,
        use_wallet: true,
        source: "web",
    };
    let order = match custom_plans::save(user.id, purchase).await {
        Ok((order, _)) => order,
        Err(error) => return refused_on_page(&session, error, "/invites"),
    };
    if order.status == "paid" {
        flash(&session, "اشتراک سفارشی خریداری و فعال شد.");
    } else if billing::balance(user.id).await? >= order.amount {
        commerce::open_order(order.id, Some("wallet"), order.amount > 0).await?;
        flash(&session, "اشتراک سفارشی خریداری و فعال شد.");
    } else {
        flash(
            &session,
            "سفارش اشتراک سفارشی ثبت شد؛ لطفاً از صفحه اشتراک پرداخت را تکمیل کنید.",
        );
    }
    Ok(Redirect::to("/shop"))
}

// ── Account, Security, Telegram, Notices & Knowledge Page (/account) ───────

pub async fn account_show(user: Authenticated<User>) -> laravel::Result<Page> {
    let uid = user.id;
    let admin = Administrator::check(uid).await?;
    let prof = auth_api::ensure_profile(uid).await?;
    let sessions = ApiSession::query()
        .filter(ApiSession::user_id.eq(uid) & ApiSession::revoked_at.is_null())
        .order_by(ApiSession::id.desc())
        .get()
        .await?;
    let reserved = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(uid))
        .order_by(ReservedPlan::id.desc())
        .get()
        .await?;
    let (notices, _) = articles::notices(&user, 1, 20).await?;
    let reader = articles::Reader::of(uid).await?;
    let articles: Vec<Value> = articles::shown("", "")
        .await?
        .iter()
        .map(|article| reader.article(article))
        .collect();
    let telegram_username = settings::get_or("telegram_bot_username", "").await?;
    Ok(inertia::render(
        "Account",
        props! {
            admin,
            account => json!({
                "id": user.id,
                "name": user.name,
                "email": user.email,
                "verified": user.email_verified_at.is_some(),
                "telegram_id": prof.telegram_id,
                "auto_renewal": prof.auto_renewal,
                "remind_expire": prof.remind_expire,
                "remind_traffic": prof.remind_traffic,
                "is_staff": prof.is_staff,
            }),
            sessions,
            reserved,
            notices,
            articles,
            telegram_username,
        },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct ChangePasswordInput {
    #[validate(required)]
    old_password: String,
    #[validate(required, min_length(8))]
    new_password: String,
}

pub async fn account_change_password(
    user: Authenticated<User>,
    Valid(form): Valid<ChangePasswordInput>,
) -> laravel::Result<Redirect> {
    if !old_passwords::check(&form.old_password, &user.password).await {
        invalid!(old_password => "رمز عبور فعلی اشتباه است.");
    }
    let mut u = User::find_or_fail(user.id).await?;
    let next = hash::make(&form.new_password).await?;
    update!(u { password: next }).await?;
    auth_api::revoke_all_sessions(user.id).await?;
    Ok(Redirect::to("/account"))
}

pub async fn account_toggle_auto_renewal(user: Authenticated<User>) -> laravel::Result<Redirect> {
    let mut prof = auth_api::ensure_profile(user.id).await?;
    let next = !prof.auto_renewal;
    update!(prof { auto_renewal: next }).await?;
    Ok(Redirect::to("/account"))
}

pub async fn account_telegram_code(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    let code = platform::issue_telegram_link_code(user.id).await?;
    if let Ok(session) = request.session() {
        session.put("status", format!("کد اتصال تلگرام (۱۰ دقیقه معتبر): {code}"));
    }
    Ok(Redirect::to("/account"))
}

pub async fn account_revoke_session(
    user: Authenticated<User>,
    Params(guid): Params<String>,
) -> laravel::Result<Redirect> {
    auth_api::revoke_session(user.id, &guid).await?;
    Ok(Redirect::to("/account"))
}

// ── Reseller Panel (/reseller) ─────────────────────────────────────────────

pub async fn reseller_show(user: Authenticated<User>) -> laravel::Result<Page> {
    require_web_staff(user.id).await?;
    let admin = Administrator::check(user.id).await?;
    let summary = platform::reseller_dashboard(user.id).await?;
    let sub_profiles = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(user.id as i64)))
        .order_by(UserProfile::id.desc())
        .get()
        .await?;
    let mut users = Vec::new();
    for p in sub_profiles {
        if let Some(u) = User::find(p.user_id).await? {
            let sub = Subscription::first_where(Subscription::user_id.eq(u.id)).await?;
            users.push(json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "banned": p.banned,
                "plan_id": sub.as_ref().map(|s| s.plan_id),
                "expires": sub.as_ref().map(|s| s.expires),
            }));
        }
    }
    let plans = Plan::query().filter(Plan::enabled.eq(true)).get().await?;
    let logs = ResellerLog::query()
        .filter(ResellerLog::staff_id.eq(user.id))
        .order_by(ResellerLog::id.desc())
        .limit(50)
        .get()
        .await?;
    Ok(inertia::render(
        "Reseller",
        props! { admin, summary, users, plans, logs },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct ResellerCreateUserInput {
    #[validate(required, max_length(80))]
    name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(254))]
    email: String,
    #[validate(required, min_length(8))]
    password: String,
}

pub async fn reseller_create_user_web(
    user: Authenticated<User>,
    Valid(form): Valid<ResellerCreateUserInput>,
) -> laravel::Result<Redirect> {
    require_web_staff(user.id).await?;
    platform::reseller_create_user(user.id, &form.name, &form.email, &form.password).await?;
    Ok(Redirect::to("/reseller"))
}

#[laravel::input]
#[validate(anyone)]
pub struct ResellerAssignInput {
    user_id: u64,
    plan_id: u64,
}

pub async fn reseller_assign_web(
    user: Authenticated<User>,
    Valid(form): Valid<ResellerAssignInput>,
) -> laravel::Result<Redirect> {
    require_web_staff(user.id).await?;
    platform::reseller_assign_plan(user.id, form.user_id, form.plan_id, "month_price").await?;
    Ok(Redirect::to("/reseller"))
}

// ── Comprehensive Admin Panel (/admin) ─────────────────────────────────────

pub async fn admin_show(
    user: Authenticated<User>,
    UrlQuery(q): UrlQuery<BTreeMap<String, String>>,
) -> laravel::Result<Page> {
    render_admin_page(user.id, q).await
}

pub async fn render_admin_page(user_id: u64, q: BTreeMap<String, String>) -> laravel::Result<Page> {
    require_web_admin(user_id).await?;
    let active_tab = q.get("tab").cloned().unwrap_or_else(|| "overview".to_owned());
    let overview = statistics::overview().await?;
    let system_status = logging::queue_and_system_metrics().await?;
    let balances = crate::services::billing::balances().await?;
    let admins: BTreeSet<u64> = Administrator::query()
        .get()
        .await?
        .into_iter()
        .map(|a| a.user_id)
        .collect();
    let subs_map: BTreeMap<u64, Subscription> = Subscription::query()
        .get()
        .await?
        .into_iter()
        .map(|s| (s.user_id, s))
        .collect();
    let all_users = User::query().order_by(User::id.desc()).get().await?;
    let user_emails: BTreeMap<u64, String> = all_users.iter().map(|u| (u.id, u.email.clone())).collect();
    let profiles_all = UserProfile::query().get().await?;
    let profiles: BTreeMap<u64, &UserProfile> = profiles_all.iter().map(|p| (p.user_id, p)).collect();

    let mut users = Vec::new();
    for u in all_users.iter().take(200) {
        let p = profiles.get(&u.id);
        let s = subs_map.get(&u.id);
        users.push(json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": *balances.get(&u.id).unwrap_or(&0),
            "commission_balance": p.map(|x| x.commission_balance).unwrap_or(0),
            "banned": p.map(|x| x.banned).unwrap_or(false),
            "is_staff": p.map(|x| x.is_staff).unwrap_or(false),
            "is_admin": admins.contains(&u.id),
            "discount": p.map(|x| x.discount).unwrap_or(0),
            "device_limit": p.map(|x| x.device_limit).unwrap_or(0),
            "speed_limit": p.map(|x| x.speed_limit).unwrap_or(0),
            "remarks": p.map(|x| x.remarks.as_str()).unwrap_or(""),
            "loyalty_points": p.map(|x| x.loyalty_points).unwrap_or(0),
            "device_count": p.map(|x| x.device_count).unwrap_or(0),
            "plan_id": s.map(|x| x.plan_id),
            "quota_bytes": s.map(|x| x.quota_bytes).unwrap_or(0),
            "used_bytes": s.map(|x| x.used_bytes).unwrap_or(0),
            "expired_at": s.map(|x| x.expires),
            "created_at": u.created_at.as_second(),
        }));
    }

    let staff_tree: Vec<Value> = profiles_all
        .iter()
        .filter(|p| p.is_staff || admins.contains(&p.user_id))
        .filter_map(|p| {
            let u = all_users.iter().find(|x| x.id == p.user_id)?;
            let sub_count = profiles_all
                .iter()
                .filter(|x| x.invite_user_id == Some(u.id as i64))
                .count();
            Some(json!({
                "id": u.id,
                "name": u.name,
                "email": u.email,
                "is_admin": admins.contains(&u.id),
                "is_staff": p.is_staff,
                "discount": p.discount,
                "sub_users": sub_count,
                "balance": *balances.get(&u.id).unwrap_or(&0),
            }))
        })
        .collect();

    let plans_raw = Plan::query().order_by(Plan::id.asc()).get().await?;
    let plan_extras: BTreeMap<u64, PlanExtra> = PlanExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.plan_id, e))
        .collect();
    let mut plans = Vec::new();
    for p in &plans_raw {
        let mut v = commerce::plan_to_api_json(p, plan_extras.get(&p.id)).await;
        let active_count = subs_map.values().filter(|s| s.plan_id == p.id).count();
        v["subscriber_count"] = json!(active_count);
        plans.push(v);
    }
    let custom_plan = custom_plan_pricing::fetch().await?;
    let custom_plan_reasons = BTreeMap::from(custom_plan_pricing::REASONS);

    let nodes: Vec<Value> = protocols::load_full_nodes()
        .await?
        .iter()
        .map(protocols::FullNode::to_admin_json)
        .collect();
    let groups = ServerGroup::query().order_by(ServerGroup::id.asc()).get().await?;
    let group_names: BTreeMap<u64, String> = groups.iter().map(|g| (g.id, g.name.clone())).collect();
    let group_usage_raw = UserGroupUsage::query()
        .order_by(UserGroupUsage::id.desc())
        .limit(50)
        .get()
        .await?;
    let group_usage: Vec<Value> = group_usage_raw
        .into_iter()
        .map(|u| {
            json!({
                "id": u.id,
                "user_id": u.user_id,
                "email": user_emails.get(&u.user_id).cloned().unwrap_or_default(),
                "group_name": group_names.get(&u.group_id).cloned().unwrap_or_default(),
                "bytes": u.bytes,
                "charged": u.charged,
                "day": u.day,
            })
        })
        .collect();
    let routes = ServerRoute::query().order_by(ServerRoute::id.asc()).get().await?;
    let tunnels = protocols::tunnel_status(q.get("probe").is_some_and(|v| v == "1")).await?;

    let card_stats = cards::stats().await?;
    // Attempts that came to nothing would only hide the claims an admin has to look at.
    let card_payments: Vec<Value> = CardPayment::query()
        .filter(CardPayment::status.is_not_in(["expired", "cancelled"]))
        .order_by(CardPayment::id.desc())
        .limit(50)
        .get()
        .await?
        .iter()
        .map(|card| {
            let mut row = cards::admin_json(card);
            row["email"] = json!(user_emails.get(&card.user_id).cloned().unwrap_or_default());
            row
        })
        .collect();

    let coupons = Coupon::query().order_by(Coupon::id.desc()).limit(100).get().await?;
    let giftcards = Giftcard::query().order_by(Giftcard::id.desc()).limit(100).get().await?;
    let products = products::all().await?;
    let (deliveries, _) = products::deliveries(Some(products::WAITING), None, 1, 50).await?;
    let apps = AppCatalogItem::query()
        .order_by(AppCatalogItem::id.desc())
        .get()
        .await?;
    let banners = AppBanner::query().order_by(AppBanner::id.desc()).get().await?;
    let music_sections = MusicSection::query().order_by(MusicSection::sort.asc()).get().await?;
    let music_tracks = MusicTrack::query()
        .order_by(MusicTrack::id.desc())
        .limit(100)
        .get()
        .await?;
    let music_section_links = MusicSectionTrack::query().get().await?;
    let music_settings = content::music_settings().await?;
    let agent_sources = AgentSource::query().order_by(AgentSource::id.desc()).get().await?;
    let agent_items = AgentItem::query()
        .order_by(AgentItem::id.desc())
        .limit(100)
        .get()
        .await?;
    let notices = Notice::query().order_by(Notice::id.desc()).limit(100).get().await?;
    let articles = KnowledgeArticle::query()
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.desc())
        .limit(100)
        .get()
        .await?;

    let app_url = settings::get_or("app_url", &laravel::config().app.url).await?;
    let base_url = app_url.trim_end_matches('/');
    let payments: Vec<Value> = Payment::query()
        .order_by(Payment::sort.asc())
        .get()
        .await?
        .into_iter()
        .map(|p| {
            let domain = p
                .notify_domain
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(base_url)
                .trim_end_matches('/');
            json!({
                "id": p.id,
                "uuid": p.uuid,
                "payment": p.payment,
                "name": p.name,
                "enable": p.enable,
                "handling_fee_fixed": p.handling_fee_fixed,
                "handling_fee_percent": p.handling_fee_percent,
                "notify_domain": p.notify_domain,
                "notify_url": format!("{domain}/api/v1/guest/payment/notify/{}/{}", p.payment, p.uuid),
                "form": methods::form(&p.payment, Some(&p)).ok(),
            })
        })
        .collect();
    let payment_forms: Map<String, Value> = methods::NAMES
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), methods::form(name, None).ok()?)))
        .collect();

    let shared_devices = device::shared_devices().await?;
    let device_bans = DeviceBan::query()
        .order_by(DeviceBan::id.desc())
        .limit(50)
        .get()
        .await?;
    let user_networks = UserNetwork::query()
        .order_by(UserNetwork::seen_at.desc())
        .limit(50)
        .get()
        .await?;
    let bot_channels = BotChannel::query().order_by(BotChannel::id.asc()).get().await?;
    let smartbot = json!({
        "send_credentials": settings::get_bool("smartbot_send_credentials", true).await?,
        "notify_all_admins": settings::get_bool("notify_all_admins", false).await?,
        "backup_all_admins": settings::get_bool("backup_all_admins", false).await?,
        "texts": BotText::query().order_by(BotText::platform.asc()).get().await?,
    });
    let agent_model = content::agent_model_status().await?;
    let payment_health = recovery::local_health().await?;
    let payment_proxy = json!({
        "enabled": settings::get_bool("payment_proxy_enable", false).await?,
        "url": settings::get_or("payment_proxy_url", "").await?,
        "has_secret": !settings::get_or("mirror_secret", "").await?.trim().is_empty()
            || !settings::get_or("payment_proxy_secret", "").await?.trim().is_empty(),
    });
    let today = calendar::today();
    let server_rank = statistics::nodes_by_traffic(today, today + DAY).await?;
    let server_last_rank = statistics::nodes_by_traffic(today - DAY, today).await?;
    let user_rank = statistics::users_by_traffic(today, today + DAY).await?;
    let active_secure_path = secure_path::active_secure_path().await;

    let order_extras: BTreeMap<u64, OrderExtra> = OrderExtra::query()
        .get()
        .await?
        .into_iter()
        .map(|e| (e.order_id, e))
        .collect();
    let orders: Vec<Value> = Order::query()
        .order_by(Order::id.desc())
        .limit(100)
        .get()
        .await?
        .into_iter()
        .map(|o| {
            let ex = order_extras.get(&o.id);
            json!({
                "id": o.id,
                "user_id": o.user_id,
                "email": user_emails.get(&o.user_id).cloned().unwrap_or_default(),
                "plan_id": o.plan_id,
                "name": o.name,
                "trade_no": ex.map(|e| e.trade_no.clone()).unwrap_or_else(|| format!("ORD{}", o.id)),
                "period": ex.map(|e| e.period.clone()).unwrap_or_else(|| "month_price".into()),
                "amount": o.amount,
                "status": o.status,
                "created_at": o.created_at.as_second(),
            })
        })
        .collect();

    let all_msgs = TicketMessage::query().get().await?;
    let tickets: Vec<Value> = Ticket::query()
        .order_by(Ticket::closed.asc())
        .order_by(Ticket::id.desc())
        .limit(100)
        .get()
        .await?
        .into_iter()
        .map(|t| {
            let msgs: Vec<&TicketMessage> = all_msgs.iter().filter(|m| m.ticket_id == t.id).collect();
            json!({
                "id": t.id,
                "user_id": t.user_id,
                "email": user_emails.get(&t.user_id).cloned().unwrap_or_default(),
                "subject": t.subject,
                "level": t.level,
                "closed": t.closed,
                "message_count": msgs.len(),
                "last_message": msgs.last().map(|m| m.message.as_str()).unwrap_or(""),
                "created_at": t.created_at.as_second(),
            })
        })
        .collect();

    let mut log_q = BTreeMap::new();
    for key in ["log_level", "log_channel", "log_search", "mail_status", "mail_search"] {
        if let Some(v) = q.get(key) {
            let mapped = match key {
                "log_level" => "level",
                "log_channel" => "channel",
                "log_search" => "search",
                other => other,
            };
            log_q.insert(mapped.to_owned(), v.clone());
        }
    }
    log_q.insert("page_size".to_owned(), "50".to_owned());
    let system_logs = logging::query_system_logs(&log_q).await?;
    let mail_logs = logging::query_mail_logs(&log_q).await?;
    let log_files = logging::tail_log_files(q.get("log_file").map(String::as_str), 120).await?;
    let log_filters = json!({
        "level": q.get("log_level").cloned().unwrap_or_else(|| "ALL".to_owned()),
        "channel": q.get("log_channel").cloned().unwrap_or_else(|| "all".to_owned()),
        "search": q.get("log_search").cloned().unwrap_or_default(),
        "mail_status": q.get("mail_status").cloned().unwrap_or_else(|| "all".to_owned()),
        "mail_search": q.get("mail_search").cloned().unwrap_or_default(),
        "log_file": q.get("log_file").cloned().unwrap_or_default(),
    });

    let config = settings::admin_config(None).await?;
    let exchange_rate = exchange::current().await?;
    let protocol_list = protocols::protocol_catalog();

    Ok(inertia::render(
        "Admin",
        props! {
            active_tab,
            overview,
            system_status,
            users,
            staff_tree,
            plans,
            custom_plan,
            custom_plan_reasons,
            nodes,
            groups,
            group_usage,
            routes,
            tunnels,
            card_payments,
            card_stats,
            coupons,
            giftcards,
            products,
            deliveries,
            apps,
            banners,
            music_settings,
            music_sections,
            music_section_links,
            music_tracks,
            agent_sources,
            agent_items,
            agent_model,
            notices,
            articles,
            payments,
            payment_forms,
            payment_health,
            payment_proxy,
            bot_channels,
            smartbot,
            shared_devices,
            device_bans,
            user_networks,
            server_rank,
            server_last_rank,
            user_rank,
            secure_path => active_secure_path,
            orders,
            tickets,
            system_logs,
            mail_logs,
            log_files,
            log_filters,
            config,
            exchange_rate,
            protocol_list,
        },
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminNoticeInput {
    #[validate(required, max_length(120))]
    title: String,
    #[validate(required, max_length(4000))]
    content: String,
}

pub async fn admin_notice_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminNoticeInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    create!(Notice {
        title: &form.title,
        content: &form.content,
        img_url: None::<String>,
        tags: "[]",
        show: true,
        target_email: None::<String>,
    })
    .await?;
    Ok(admin_redirect("content").await)
}

pub async fn admin_notice_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Notice::query().filter(Notice::id.eq(id)).delete().await?;
    Ok(admin_redirect("content").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminKnowledgeInput {
    #[validate(required, max_length(80))]
    category: String,
    #[validate(required, max_length(120))]
    title: String,
    #[validate(required, max_length(8000))]
    body: String,
}

pub async fn admin_knowledge_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminKnowledgeInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    create!(KnowledgeArticle {
        language: "fa-IR",
        category: &form.category,
        title: &form.title,
        body: &form.body,
        sort: 0_i32,
        show: true,
    })
    .await?;
    Ok(admin_redirect("content").await)
}

pub async fn admin_knowledge_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    KnowledgeArticle::query()
        .filter(KnowledgeArticle::id.eq(id))
        .delete()
        .await?;
    Ok(admin_redirect("content").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminGroupInput {
    #[validate(required, max_length(80))]
    name: String,
    price_per_gb: i64,
}

pub async fn admin_group_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminGroupInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    create!(ServerGroup {
        name: &form.name,
        addon_enabled: form.price_per_gb > 0,
        price_per_gb: form.price_per_gb.max(0),
        addon_note: "",
    })
    .await?;
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_group_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    protocols::drop_server_group(id).await?;
    Ok(admin_redirect("nodes").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminRouteInput {
    #[validate(required, max_length(120))]
    remarks: String,
    #[validate(required, max_length(2000))]
    match_rules: String,
    #[validate(required, max_length(32))]
    action: String,
    #[validate(max_length(255))]
    action_value: Option<String>,
}

pub async fn admin_route_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminRouteInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let trimmed = form.match_rules.trim();
    let rules_json = if trimmed.starts_with('[') {
        trimmed.to_owned()
    } else {
        let list: Vec<&str> = trimmed
            .lines()
            .flat_map(|l| l.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        json!(list).to_string()
    };
    let action_val = form.action_value.as_deref().unwrap_or("").trim();
    create!(ServerRoute {
        remarks: form.remarks.trim(),
        match_rules: &rules_json,
        action: form.action.trim(),
        action_value: (!action_val.is_empty()).then_some(action_val),
    })
    .await?;
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_route_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    ServerRoute::query().filter(ServerRoute::id.eq(id)).delete().await?;
    Ok(admin_redirect("nodes").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminTunnelInput {
    node_id: u64,
    #[validate(required, max_length(253))]
    direct_host: String,
    #[validate(required, max_length(253))]
    tunnel_ip: String,
}

pub async fn admin_tunnel_register(
    user: Authenticated<User>,
    Valid(form): Valid<AdminTunnelInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    protocols::register_tunnel(form.node_id, &form.direct_host, &form.tunnel_ip).await?;
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_tunnel_toggle(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    protocols::toggle_tunnel(id, None).await?;
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_tunnel_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await?;
    Ok(admin_redirect("nodes").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminCouponInput {
    #[validate(required, max_length(80))]
    name: String,
    #[validate(required, max_length(40))]
    code: String,
    value: i64,
}

pub async fn admin_coupon_create(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminCouponInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let now = laravel::now().timestamp().as_second();
    let draft = codes::CouponDraft {
        code: form.code.trim().to_owned(),
        name: form.name.trim().to_owned(),
        kind: 2,
        value: form.value.clamp(1, 100),
        limit_use: Some(100),
        limit_use_with_user: Some(1),
        plans: Vec::new(),
        periods: Vec::new(),
        started_at: now - 60,
        ended_at: now + 90 * DAY,
    };
    match codes::add_coupon(&draft, true).await {
        Ok(coupon) => flash(&session, format!("کد تخفیف {} ساخته شد.", coupon.code)),
        Err(error) => return refused_on_tab(&session, error, "finance").await,
    }
    Ok(admin_redirect("finance").await)
}

pub async fn admin_coupon_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::drop_coupon(id).await?;
    Ok(admin_redirect("finance").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminGiftcardInput {
    #[validate(required, max_length(80))]
    name: String,
    card_type: i32,
    value: i64,
    /// For a card that gives a plan.
    plan_id: Option<u64>,
}

pub async fn admin_giftcard_create(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminGiftcardInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let now = laravel::now().timestamp().as_second();
    let draft = codes::CardDraft {
        code: String::new(),
        name: form.name.trim().to_owned(),
        kind: form.card_type,
        value: form.value.max(0),
        plan_id: form.plan_id,
        limit_use: Some(1),
        started_at: now - 60,
        ended_at: now + 90 * DAY,
    };
    match codes::add_card(&draft).await {
        Ok(card) => flash(&session, format!("کارت هدیه ساخته شد: {}", card.code)),
        Err(error) => return refused_on_tab(&session, error, "finance").await,
    }
    Ok(admin_redirect("finance").await)
}

pub async fn admin_giftcard_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::drop_giftcard(id).await?;
    Ok(admin_redirect("finance").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminPaymentInput {
    /// The method to change; a new one without it.
    id: Option<u64>,
    #[validate(max_length(80))]
    name: Option<String>,
    #[validate(max_length(40))]
    payment: Option<String>,
    /// The fields of the method's form as JSON.
    #[validate(max_length(8000))]
    config_json: Option<String>,
    #[validate(max_length(253))]
    notify_domain: Option<String>,
    #[validate(max_length(20))]
    handling_fee_fixed: Option<String>,
    #[validate(max_length(20))]
    handling_fee_percent: Option<String>,
}

pub async fn admin_payment_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminPaymentInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let typed = |field: Option<String>| Some(field.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty()));
    let saved = methods::save(
        form.id,
        methods::Changes {
            name: form.name,
            payment: form.payment,
            config: form
                .config_json
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok()),
            notify_domain: typed(form.notify_domain),
            handling_fee_fixed: typed(form.handling_fee_fixed),
            handling_fee_percent: typed(form.handling_fee_percent),
            ..methods::Changes::default()
        },
    )
    .await;
    flash(
        &session,
        match saved {
            Ok(method) if method.enable => format!("درگاه «{}» ذخیره شد.", method.name),
            Ok(method) => format!(
                "درگاه «{}» ذخیره شد و خاموش است؛ برای استفاده آن را فعال کنید.",
                method.name
            ),
            Err(error) if error.status().is_client_error() => format!("❌ {error}"),
            Err(error) => return Err(error),
        },
    );
    Ok(admin_redirect("finance").await)
}

pub async fn admin_payment_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Payment::query().filter(Payment::id.eq(id)).delete().await?;
    Ok(admin_redirect("finance").await)
}

pub async fn admin_payment_proxy_check(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let report = proxy::check().await?;
    if let Ok(session) = request.session() {
        flash(session, proxy::describe(&report));
    }
    Ok(admin_redirect("finance").await)
}

pub async fn admin_payment_check_pending(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let res = recovery::check_pending(Recovery::default()).await?;
    if let Ok(session) = request.session() {
        let checked = res.get("checked").and_then(Value::as_i64).unwrap_or(0);
        let settled = res.get("settled").and_then(Value::as_i64).unwrap_or(0);
        flash(
            session,
            format!("بررسی معلق‌ها انجام شد: {checked} مورد بررسی، {settled} تسویه شد."),
        );
    }
    Ok(admin_redirect("finance").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminProductInput {
    #[validate(required, max_length(255))]
    name: String,
    #[validate(max_length(100))]
    category: Option<String>,
    price: i64,
    #[validate(required, max_length(20))]
    delivery: String,
    #[validate(max_length(1000))]
    description: Option<String>,
    /// What every buyer gets, of a product without a stock.
    #[validate(max_length(2000))]
    content: Option<String>,
    per_user_limit: Option<i64>,
}

/// A product with the two fields nearly all have. The API takes any.
pub async fn admin_product_create(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminProductInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let draft = products::Draft {
        name: &form.name,
        category: form.category.as_deref().unwrap_or_default(),
        description: form.description.as_deref().unwrap_or_default(),
        image: "",
        price: Some(form.price),
        delivery: &form.delivery,
        fields: &json!([
            { "key": "account", "label": "مشخصات", "type": "text" },
            { "key": "secret", "label": "رمز", "type": "secret" },
        ]),
        content: &json!({ "account": form.content }),
        per_user_limit: form.per_user_limit,
        low_stock: 3,
        show: true,
        sort: 0,
    };
    match products::save(None, draft).await {
        Ok(id) => flash(&session, format!("محصول #{id} ثبت شد.")),
        Err(error) => return refused_on_tab(&session, error, "store").await,
    }
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminProductStockInput {
    product_id: u64,
    #[validate(required, max_length(1000000))]
    text: String,
}

pub async fn admin_product_stock_import(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminProductStockInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    match products::stock_up(form.product_id, &form.text).await {
        Ok((added, rejected)) => flash(
            &session,
            format!("ورود انبار انجام شد: {added} مورد ثبت و {} خط رد شد.", rejected.len()),
        ),
        Err(error) => return refused_on_tab(&session, error, "store").await,
    }
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminManualDeliverInput {
    /// What the buyer gets, by the keys of the product's fields.
    data: BTreeMap<String, String>,
    #[validate(max_length(2000))]
    note: Option<String>,
}

pub async fn admin_product_deliver(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminManualDeliverInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    match products::deliver(id, &json!(form.data), form.note.as_deref().unwrap_or_default()).await {
        Ok(()) => flash(&session, "سفارش تحویل داده شد."),
        Err(error) => return refused_on_tab(&session, error, "store").await,
    }
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminAppInput {
    #[validate(required, max_length(80))]
    name: String,
    #[validate(required, max_length(40))]
    category: String,
    #[validate(required, max_length(1000))]
    download_url: String,
    #[validate(max_length(40))]
    version: Option<String>,
    #[validate(max_length(1000))]
    description: Option<String>,
}

pub async fn admin_app_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminAppInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let url = content::validate_public_https_url(&form.download_url, true)?;
    let slug_base: String = form
        .name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = format!(
        "{}-{}",
        slug_base.trim_matches('-'),
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let cat = form.category.trim();
    let cat_title = match cat {
        "windows" => "ویندوز",
        "ios" => "آیفون",
        "macos" => "مک",
        _ => "اندروید",
    };
    create!(AppCatalogItem {
        slug: &slug,
        category: cat,
        category_title: cat_title,
        name: form.name.trim(),
        description: form.description.as_deref().unwrap_or("").trim(),
        icon: None::<String>,
        download_url: &url,
        urls_json: "{}",
        version: form.version.as_deref().unwrap_or("").trim(),
        size: "",
        platforms_json: &json!([cat]).to_string(),
        external: true,
        show: true,
        sort: 0_i32,
    })
    .await?;
    Ok(admin_redirect("store").await)
}

pub async fn admin_app_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    AppCatalogItem::query()
        .filter(AppCatalogItem::id.eq(id))
        .delete()
        .await?;
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminBannerInput {
    #[validate(required, max_length(120))]
    title: String,
    #[validate(required, max_length(1000))]
    image_url: String,
    #[validate(max_length(1000))]
    link_url: Option<String>,
}

pub async fn admin_banner_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminBannerInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let image_url = content::validate_public_https_url(&form.image_url, false)?;
    let link = content::validate_banner_link(form.link_url.as_deref());
    create!(AppBanner {
        title: form.title.trim(),
        image_url: &image_url,
        link_url: link,
        show: true,
        sort: 0_i32,
    })
    .await?;
    Ok(admin_redirect("store").await)
}

pub async fn admin_banner_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    AppBanner::query().filter(AppBanner::id.eq(id)).delete().await?;
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminMusicSectionInput {
    #[validate(required, max_length(80))]
    name: String,
    #[validate(max_length(32))]
    icon: Option<String>,
}

pub async fn admin_music_section_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminMusicSectionInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    create!(MusicSection {
        name: form.name.trim(),
        icon: form.icon.as_deref().unwrap_or("").trim(),
        image: None::<String>,
        color: None::<String>,
        show: true,
        sort: 0_i32,
    })
    .await?;
    content::bump_music_rev().await?;
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminMusicStreamInput {
    #[validate(required, max_length(120))]
    title: String,
    #[validate(max_length(120))]
    artist: Option<String>,
    #[validate(required, max_length(1000))]
    stream_url: String,
}

pub async fn admin_music_stream_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminMusicStreamInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let url = content::validate_public_https_url(&form.stream_url, true)?;
    let hash = content::hex_sha256(url.as_bytes());
    let format = if url.to_ascii_lowercase().ends_with(".m4a") {
        "m4a"
    } else {
        "mp3"
    };
    if MusicTrack::first_where(MusicTrack::hash.eq(&hash)).await?.is_none() {
        create!(MusicTrack {
            title: form.title.trim(),
            artist: form.artist.as_deref().unwrap_or("").trim(),
            album: "",
            hash: &hash,
            format,
            size: 0_i64,
            duration: 0_i32,
            bitrate: 0_i32,
            cover: None::<String>,
            color: None::<String>,
            lyrics: None::<String>,
            stream_url: Some(url),
            show: true,
            play_count: 0_i64,
            like_count: 0_i64,
            download_count: 0_i64,
        })
        .await?;
        content::bump_music_rev().await?;
    }
    Ok(admin_redirect("store").await)
}

pub async fn admin_music_track_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    content::drop_music_track(id).await?;
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminAgentModelInput {
    #[validate(required, max_length(24))]
    action: String,
    #[validate(required, max_length(32))]
    model: String,
    #[validate(max_length(500))]
    endpoint: Option<String>,
}

pub async fn admin_agent_model_update(
    user: Authenticated<User>,
    Valid(form): Valid<AdminAgentModelInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let ep = form.endpoint.as_deref().unwrap_or("").trim();
    content::agent_model_update(form.action.trim(), form.model.trim(), Some(ep)).await?;
    Ok(admin_redirect("agents").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminAgentSourceInput {
    #[validate(required, max_length(16))]
    kind: String,
    #[validate(required, max_length(120))]
    name: String,
    #[validate(required, max_length(1000))]
    address: String,
    #[validate(max_length(255))]
    wanted: Option<String>,
}

pub async fn admin_agent_source_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminAgentSourceInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let kind = if form.kind.trim() == "apps" { "apps" } else { "music" };
    let url = content::validate_public_https_url(&form.address, true)?;
    create!(AgentSource {
        kind,
        name: form.name.trim(),
        address: &url,
        wanted: form.wanted.as_deref().unwrap_or("").trim(),
        enabled: true,
        auto: false,
        every: 360_i32,
        per_day: 20_i32,
        options_json: "{}",
        last_run_at: None::<i64>,
        last_error: None::<String>,
    })
    .await?;
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_source_run(
    user: Authenticated<User>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let added = content::agent_run_source(id).await?;
    if let Ok(session) = request.session() {
        flash(
            session,
            format!("اسکن منبع #{id} پایان یافت: {added} مورد جدید کشف شد."),
        );
    }
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_item_accept(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    content::publish_agent_item(id, None).await?;
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_item_refuse(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if let Some(mut item) = AgentItem::find(id).await? {
        let kind = item.kind.clone();
        let name = item.name.clone();
        let url = item.url.clone();
        update!(item { state: "refused" }).await?;
        let _ = content::agent_learn(&kind, &name, &url, false).await;
    }
    Ok(admin_redirect("agents").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminBotChannelInput {
    #[validate(required, max_length(80))]
    chat_id: String,
    #[validate(required, max_length(120))]
    title: String,
    #[validate(max_length(500))]
    invite_link: Option<String>,
}

pub async fn admin_bot_channel_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminBotChannelInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    create!(BotChannel {
        chat_id: form.chat_id.trim(),
        title: form.title.trim(),
        invite_link: form.invite_link.as_deref().unwrap_or("").trim(),
        enabled: true,
    })
    .await?;
    Ok(admin_redirect("settings").await)
}

pub async fn admin_bot_channel_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    BotChannel::query().filter(BotChannel::id.eq(id)).delete().await?;
    Ok(admin_redirect("settings").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminDeviceBanInput {
    #[validate(required, max_length(128))]
    hash: String,
    #[validate(max_length(255))]
    reason: Option<String>,
}

pub async fn admin_device_ban(
    user: Authenticated<User>,
    Valid(form): Valid<AdminDeviceBanInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let lookup = device::lookup_hash(form.hash.trim()).await?;
    let uids: Vec<u64> = lookup
        .iter()
        .filter_map(|a| a.get("user_id").and_then(Value::as_u64))
        .collect();
    device::ban_device(
        user.id,
        form.hash.trim(),
        &uids,
        form.reason.as_deref().unwrap_or("").trim(),
    )
    .await?;
    Ok(admin_redirect("settings").await)
}

pub async fn admin_device_revert(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    device::revert_ban(id).await?;
    Ok(admin_redirect("settings").await)
}

pub async fn admin_backup_now(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let res = platform::send_scheduled_backup().await?;
    if let Ok(session) = request.session() {
        let path = res.get("path").and_then(Value::as_str).unwrap_or("backups/");
        flash(session, format!("نسخهٔ پشتیبان ذخیره شد: {path}"));
    }
    Ok(admin_redirect("overview").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminNodeInput {
    #[validate(required, max_length(32))]
    protocol: String,
    #[validate(required, max_length(120))]
    name: String,
    #[validate(required, max_length(253))]
    host: String,
    port: i32,
    plan_id: u64,
    #[validate(max_length(32))]
    network: Option<String>,
    #[validate(max_length(8))]
    tls: Option<String>,
    #[validate(max_length(253))]
    sni: Option<String>,
    #[validate(max_length(255))]
    public_key: Option<String>,
    #[validate(max_length(64))]
    short_id: Option<String>,
    #[validate(max_length(64))]
    flow: Option<String>,
    #[validate(max_length(32))]
    rate: Option<String>,
    #[validate(max_length(200))]
    group_ids: Option<String>,
    #[validate(max_length(4000))]
    protocol_settings: Option<String>,
}

pub async fn admin_node_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminNodeInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let tls_mode = form.tls.as_deref().unwrap_or("").trim().parse::<i64>().unwrap_or(1);
    let mut tls_settings = json!({});
    let sni = form.sni.as_deref().unwrap_or("").trim();
    if !sni.is_empty() {
        tls_settings["server_name"] = json!(sni);
    }
    let pk = form.public_key.as_deref().unwrap_or("").trim();
    if !pk.is_empty() {
        tls_settings["public_key"] = json!(pk);
    }
    let sid = form.short_id.as_deref().unwrap_or("").trim();
    if !sid.is_empty() {
        tls_settings["short_id"] = json!(sid);
    }
    let group_ids: Vec<u64> = form
        .group_ids
        .as_deref()
        .unwrap_or("")
        .split([',', ' '])
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect();
    let ps_raw = form.protocol_settings.as_deref().unwrap_or("").trim();
    let proto_settings: Value = if ps_raw.is_empty() {
        json!({})
    } else {
        serde_json::from_str(ps_raw).unwrap_or_else(|_| json!({}))
    };
    let net_raw = form.network.as_deref().unwrap_or("").trim();
    let network = if net_raw.is_empty() { "tcp" } else { net_raw };
    let rate_raw = form.rate.as_deref().unwrap_or("").trim();
    let rate = if rate_raw.is_empty() { "1" } else { rate_raw };
    let payload = json!({
        "name": form.name,
        "host": form.host,
        "port": form.port,
        "plan_id": form.plan_id,
        "network": network,
        "tls": tls_mode,
        "tls_settings": tls_settings,
        "flow": form.flow.as_deref().unwrap_or("").trim(),
        "rate": rate,
        "group_ids": group_ids,
        "protocol_settings": proto_settings,
        "show": true,
    });
    protocols::save_node(&form.protocol, &payload).await?;
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_node_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    protocols::drop_node(id).await?;
    Ok(admin_redirect("nodes").await)
}

/// Back to the payments with what a decision led to, or why it was refused.
async fn card_decided(session: &Session, decided: laravel::Result<String>) -> laravel::Result<Redirect> {
    flash(
        session,
        match decided {
            Ok(outcome) => format!("✅ {outcome}"),
            Err(error) if error.status().is_client_error() => format!("❌ {error}"),
            Err(error) => return Err(error),
        },
    );
    Ok(admin_redirect("finance").await)
}

pub async fn admin_card_approve(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    card_decided(&session, cards::verify_full(user.id, id).await).await
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminCardRejectInput {
    #[validate(max_length(255))]
    reason: Option<String>,
}

pub async fn admin_card_reject_web(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminCardRejectInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let reason = form.reason.unwrap_or_default();
    card_decided(&session, cards::reject(user.id, id, &reason).await).await
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminSettingInput {
    #[validate(required, max_length(80))]
    key: String,
    #[validate(max_length(500))]
    value: Option<String>,
}

pub async fn admin_setting_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminSettingInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let key = form.key.trim();
    let val = form.value.as_deref().unwrap_or("").trim();
    settings::set(key, val).await?;
    flash(&session, format!("تنظیم {key} ذخیره شد."));
    Ok(admin_redirect("settings").await)
}

pub async fn admin_user_toggle_ban(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if uid == user.id {
        flash(&session, "مسدود کردن حساب مدیر جاری مجاز نیست.");
        return Ok(admin_redirect("users").await);
    }
    let _target = User::find_or_fail(uid).await?;
    let mut prof = auth_api::ensure_profile(uid).await?;
    let next = !prof.banned;
    update!(prof { banned: next }).await?;
    if next {
        auth_api::revoke_all_sessions(uid).await?;
    }
    flash(
        &session,
        if next {
            format!("کاربر #{uid} مسدود شد.")
        } else {
            format!("مسدودیت کاربر #{uid} برداشته شد.")
        },
    );
    Ok(admin_redirect("users").await)
}

pub async fn admin_user_toggle_staff(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let _target = User::find_or_fail(uid).await?;
    let mut prof = auth_api::ensure_profile(uid).await?;
    let next = !prof.is_staff;
    update!(prof { is_staff: next }).await?;
    if !next {
        auth_api::revoke_all_sessions(uid).await?;
    }
    flash(
        &session,
        if next {
            format!("کاربر #{uid} به نماینده ارتقا یافت.")
        } else {
            format!("دسترسی نمایندگی کاربر #{uid} لغو شد.")
        },
    );
    Ok(admin_redirect("users").await)
}

// ── System, Logs & Bulk Settings ───────────────────────────────────────────

pub async fn admin_cache_clear(user: Authenticated<User>, session: Session) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    cache::flush().await?;
    let _ = cache::forget(secure_path::SECURE_PATH_CACHE_KEY).await;
    flash(&session, "کش سیستم (Redis) با موفقیت پاک شد.");
    Ok(admin_redirect("overview").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminLogsClearInput {
    #[validate(max_length(16))]
    target: Option<String>,
    older_than_days: Option<i64>,
}

pub async fn admin_logs_clear(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminLogsClearInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let target = form.target.as_deref().unwrap_or("system").trim();
    let normalized = match target {
        "mail" => "mail",
        "all" => "all",
        _ => "system",
    };
    let removed = logging::clear_logs(normalized, form.older_than_days).await?;
    flash(&session, format!("{removed} رکورد لاگ پاک شد."));
    Ok(admin_redirect("logs").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminLogsPruneInput {
    log_days: Option<i64>,
    stat_days: Option<i64>,
}

pub async fn admin_logs_prune(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminLogsPruneInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let log_days = form.log_days.unwrap_or(30).max(1);
    let stat_days = form.stat_days.unwrap_or(60).max(1);
    let res = logging::prune_old_logs(log_days, stat_days).await?;
    let a = res["audit_logs_deleted"].as_u64().unwrap_or(0);
    let m = res["mail_logs_deleted"].as_u64().unwrap_or(0);
    let t = res["traffic_logs_deleted"].as_u64().unwrap_or(0);
    let s = res["stat_servers_deleted"].as_u64().unwrap_or(0);
    flash(
        &session,
        format!("پاکسازی لاگ‌های قدیمی انجام شد: ممیزی={a}، ایمیل={m}، ترافیک={t}، سرور={s}."),
    );
    Ok(admin_redirect("logs").await)
}

pub async fn admin_exchange_rate_refresh(user: Authenticated<User>, session: Session) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let rate = exchange::refresh(true).await?;
    let synced = exchange::sync_prices(false).await?;
    let state = exchange::state().await?;
    flash(
        &session,
        match state.read_at {
            _ if state.manual => format!("نرخ دستی دلار در حال استفاده است: {} تومان.", payments::money(rate)),
            Some(at) => format!(
                "نرخ دلار: {} تومان ({}). قیمت {synced} پلن به‌روز شد.",
                payments::money(rate),
                exchange::minutes_ago(at).1
            ),
            None => "هیچ منبعی نرخ دلار را نداد؛ نرخ پیش‌فرض در حال استفاده است.".to_owned(),
        },
    );
    Ok(admin_redirect("overview").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminTestMailInput {
    #[validate(max_length(180))]
    email: Option<String>,
}

pub async fn admin_config_test_mail(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminTestMailInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let target = form
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(user.email.as_str());
    match auth_api::send_plain_mail(
        target,
        "تست ایمیل ایربورد",
        "این یک ایمیل آزمایشی از پنل مدیریت ایربورد است.",
        "test",
    )
    .await
    {
        Ok(()) => flash(&session, format!("ایمیل آزمایشی به {target} ارسال شد.")),
        Err(err) => flash(&session, format!("خطا در ارسال ایمیل آزمایشی: {err}")),
    }
    Ok(admin_redirect("settings").await)
}

pub async fn admin_config_telegram_webhook(user: Authenticated<User>, session: Session) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let Some(token) = settings::get("telegram_bot_token")
        .await?
        .filter(|s| !s.trim().is_empty())
    else {
        flash(&session, "ابتدا توکن ربات تلگرام را ذخیره کنید.");
        return Ok(admin_redirect("settings").await);
    };
    match platform::setup_telegram_webhook(&token).await {
        Ok(res) if res["ok"].as_bool().unwrap_or(false) => {
            let hook = res["webhook_url"].as_str().unwrap_or("");
            let uname = res["username"].as_str().unwrap_or("");
            if uname.is_empty() {
                flash(&session, format!("وب‌هوک تلگرام با موفقیت ثبت شد: {hook}"));
            } else {
                flash(&session, format!("وب‌هوک ربات @{uname} با موفقیت ثبت شد: {hook}"));
            }
        }
        Ok(res) => flash(
            &session,
            format!(
                "ثبت وب‌هوک تلگرام ناموفق بود (HTTP {}).",
                res["status"].as_u64().unwrap_or(0)
            ),
        ),
        Err(err) => flash(&session, format!("خطای ارتباط با تلگرام: {err}")),
    }
    Ok(admin_redirect("settings").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminBulkSettingsInput {
    app_name: Option<String>,
    app_url: Option<String>,
    subscribe_url: Option<String>,
    secure_path: Option<String>,
    frontend_login_path: Option<String>,
    currency: Option<String>,
    currency_symbol: Option<String>,
    usd_pricing_enabled: Option<String>,
    exchange_rate_manual: Option<String>,
    stop_register: Option<String>,
    email_verify: Option<String>,
    email_whitelist_enable: Option<String>,
    email_whitelist_suffix: Option<String>,
    invite_force: Option<String>,
    invite_commission: Option<String>,
    commission_withdraw_limit: Option<String>,
    try_out_plan_id: Option<String>,
    try_out_hour: Option<String>,
    test_duration: Option<String>,
    test_limit: Option<String>,
    test_volume: Option<String>,
    email_host: Option<String>,
    email_port: Option<String>,
    email_username: Option<String>,
    email_password: Option<String>,
    email_encryption: Option<String>,
    email_from_address: Option<String>,
    telegram_bot_enable: Option<String>,
    bot_enabled: Option<String>,
    telegram_bot_token: Option<String>,
    telegram_bot_username: Option<String>,
    telegram_discuss_link: Option<String>,
    payment_proxy_enable: Option<String>,
    payment_proxy_url: Option<String>,
    payment_proxy_secret: Option<String>,
    mirror_secret: Option<String>,
    recaptcha_enable: Option<String>,
    recaptcha_key: Option<String>,
    recaptcha_site_key: Option<String>,
}

pub async fn admin_settings_bulk(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminBulkSettingsInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if let Some(rate) = &form.exchange_rate_manual {
        exchange::typed(rate)?;
    }
    let mut entries = Map::new();
    let plain_fields: [(&str, Option<String>); 34] = [
        ("app_name", form.app_name),
        ("app_url", form.app_url),
        ("subscribe_url", form.subscribe_url),
        ("frontend_login_path", form.frontend_login_path),
        ("currency", form.currency),
        ("currency_symbol", form.currency_symbol),
        ("usd_pricing_enabled", form.usd_pricing_enabled),
        ("exchange_rate_manual", form.exchange_rate_manual),
        ("stop_register", form.stop_register),
        ("email_verify", form.email_verify),
        ("email_whitelist_enable", form.email_whitelist_enable),
        ("email_whitelist_suffix", form.email_whitelist_suffix),
        ("invite_force", form.invite_force),
        ("invite_commission", form.invite_commission),
        ("commission_withdraw_limit", form.commission_withdraw_limit),
        ("try_out_plan_id", form.try_out_plan_id),
        ("try_out_hour", form.try_out_hour),
        ("test_duration", form.test_duration),
        ("test_limit", form.test_limit),
        ("test_volume", form.test_volume),
        ("email_host", form.email_host),
        ("email_port", form.email_port),
        ("email_username", form.email_username),
        ("email_encryption", form.email_encryption),
        ("email_from_address", form.email_from_address),
        ("telegram_bot_enable", form.telegram_bot_enable),
        ("bot_enabled", form.bot_enabled),
        ("telegram_bot_username", form.telegram_bot_username),
        ("telegram_discuss_link", form.telegram_discuss_link),
        ("payment_proxy_enable", form.payment_proxy_enable),
        ("payment_proxy_url", form.payment_proxy_url),
        ("recaptcha_enable", form.recaptcha_enable),
        ("recaptcha_site_key", form.recaptcha_site_key),
        (
            "secure_path",
            form.secure_path.map(|s| secure_path::sanitize_secure_path(&s)),
        ),
    ];
    for (k, v) in plain_fields {
        if let Some(val) = v {
            entries.insert(k.to_owned(), json!(val.trim()));
        }
    }
    // Never overwrite secret values with blank strings.
    let secret_fields: [(&str, Option<String>); 5] = [
        ("email_password", form.email_password),
        ("telegram_bot_token", form.telegram_bot_token),
        ("payment_proxy_secret", form.payment_proxy_secret),
        ("mirror_secret", form.mirror_secret),
        ("recaptcha_key", form.recaptcha_key),
    ];
    for (k, v) in secret_fields {
        if let Some(val) = v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
            entries.insert(k.to_owned(), json!(val));
        }
    }
    settings::save_bulk(&entries).await?;
    if entries.contains_key(exchange::MANUAL) {
        exchange::sync_prices(false).await?;
    }
    flash(&session, format!("{} تنظیم با موفقیت ذخیره شد.", entries.len()));
    Ok(admin_redirect("settings").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminSmartbotInput {
    send_credentials: Option<String>,
    notify_all_admins: Option<String>,
    backup_all_admins: Option<String>,
    #[validate(max_length(32))]
    platform: Option<String>,
    #[validate(max_length(120))]
    title: Option<String>,
    #[validate(max_length(4000))]
    body: Option<String>,
    #[validate(max_length(1000))]
    download_url: Option<String>,
}

pub async fn admin_smartbot_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminSmartbotInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let parse_flag = |opt: &Option<String>| match opt.as_deref().map(str::trim) {
        Some("1" | "true" | "on") => Some("1"),
        Some("0" | "false" | "off") => Some("0"),
        _ => None,
    };
    if let Some(v) = parse_flag(&form.send_credentials) {
        settings::set("smartbot_send_credentials", v).await?;
    }
    if let Some(v) = parse_flag(&form.notify_all_admins) {
        settings::set("notify_all_admins", v).await?;
    }
    if let Some(v) = parse_flag(&form.backup_all_admins) {
        settings::set("backup_all_admins", v).await?;
    }
    if let Some(plat) = form.platform.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let title = form.title.as_deref().unwrap_or("").trim();
        let body = form.body.as_deref().unwrap_or("").trim();
        let dl = form
            .download_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(mut existing) = BotText::first_where(BotText::platform.eq(plat)).await? {
            update!(existing {
                title,
                body,
                download_url: dl,
            })
            .await?;
        } else {
            create!(BotText {
                platform: plat,
                title,
                body,
                image_url: None::<String>,
                file_id: None::<String>,
                download_url: dl,
            })
            .await?;
        }
    }
    flash(&session, "تنظیمات ربات هوشمند ذخیره شد.");
    Ok(admin_redirect("settings").await)
}

// ── Plans & Custom Plan ────────────────────────────────────────────────────

#[laravel::input]
#[validate(anyone)]
pub struct AdminPlanInput {
    id: Option<u64>,
    #[validate(required, max_length(120))]
    name: String,
    quota_gib: Option<i64>,
    months: Option<i32>,
    price: Option<i64>,
    month_price: Option<i64>,
    quarter_price: Option<i64>,
    half_year_price: Option<i64>,
    year_price: Option<i64>,
    onetime_price: Option<i64>,
    reset_price: Option<i64>,
    capacity_limit: Option<i32>,
    speed_limit: Option<i32>,
    device_limit: Option<i32>,
    group_id: Option<i64>,
    #[validate(max_length(2000))]
    content: Option<String>,
    show: Option<String>,
    renew: Option<String>,
}

pub async fn admin_plan_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminPlanInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let quota_gib = form.quota_gib.unwrap_or(100).max(0);
    let months = form.months.unwrap_or(1).max(1);
    let base_price = form
        .price
        .or(form.month_price)
        .or(form.onetime_price)
        .unwrap_or(0)
        .max(0);
    let show = form.show.as_deref().is_none_or(|v| matches!(v, "1" | "true" | "on"));
    let renew = form.renew.as_deref().is_none_or(|v| matches!(v, "1" | "true" | "on"));

    let plan = if let Some(pid) = form.id.filter(|&x| x > 0) {
        let mut p = Plan::find_or_fail(pid).await?;
        update!(p {
            name: form.name.trim(),
            quota_gib,
            months,
            price: base_price,
            enabled: show,
        })
        .await?;
        p
    } else {
        create!(Plan {
            name: form.name.trim(),
            quota_gib,
            months,
            price: base_price,
            enabled: show,
        })
        .await?
    };

    let month_price = form
        .month_price
        .filter(|&v| v > 0)
        .or((base_price > 0).then_some(base_price));
    if let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await? {
        update!(ex {
            group_id: form.group_id.filter(|&g| g > 0),
            content: form.content.as_deref().unwrap_or("").trim(),
            capacity_limit: form.capacity_limit.filter(|&v| v >= 0),
            speed_limit: form.speed_limit.filter(|&v| v >= 0),
            device_limit: form.device_limit.filter(|&v| v >= 0),
            renew,
            show,
            month_price,
            quarter_price: form.quarter_price.filter(|&v| v > 0),
            half_year_price: form.half_year_price.filter(|&v| v > 0),
            year_price: form.year_price.filter(|&v| v > 0),
            onetime_price: form.onetime_price.filter(|&v| v > 0),
            reset_price: form.reset_price.filter(|&v| v > 0),
        })
        .await?;
    } else {
        create!(PlanExtra {
            plan_id: plan.id,
            group_id: form.group_id.filter(|&g| g > 0),
            content: form.content.as_deref().unwrap_or("").trim(),
            sort: 0_i32,
            capacity_limit: form.capacity_limit.filter(|&v| v >= 0),
            speed_limit: form.speed_limit.filter(|&v| v >= 0),
            device_limit: form.device_limit.filter(|&v| v >= 0),
            reset_traffic_method: None::<i32>,
            renew,
            show,
            carry_over_days: true,
            month_price,
            quarter_price: form.quarter_price.filter(|&v| v > 0),
            half_year_price: form.half_year_price.filter(|&v| v > 0),
            year_price: form.year_price.filter(|&v| v > 0),
            two_year_price: None::<i64>,
            three_year_price: None::<i64>,
            onetime_price: form.onetime_price.filter(|&v| v > 0),
            reset_price: form.reset_price.filter(|&v| v > 0),
            usd_prices_json: "{}",
            last_exchange_rate: 0_i64,
            custom_key: None::<String>,
        })
        .await?;
    }
    flash(&session, format!("پلن «{}» ذخیره شد.", plan.name));
    Ok(admin_redirect("plans").await)
}

pub async fn admin_plan_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut plan = Plan::find_or_fail(id).await?;
    let next = !plan.enabled;
    update!(plan { enabled: next }).await?;
    if let Some(mut ex) = PlanExtra::first_where(PlanExtra::plan_id.eq(id)).await? {
        update!(ex { show: next }).await?;
    }
    flash(
        &session,
        if next {
            format!("پلن #{id} فعال شد.")
        } else {
            format!("پلن #{id} غیرفعال شد.")
        },
    );
    Ok(admin_redirect("plans").await)
}

pub async fn admin_plan_drop(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let active_subs = Subscription::query()
        .filter(Subscription::plan_id.eq(id))
        .count()
        .await?;
    if active_subs > 0 {
        flash(
            &session,
            format!("حذف پلن #{id} ممکن نیست: {active_subs} اشتراک به آن متصل است."),
        );
        return Ok(admin_redirect("plans").await);
    }
    PlanExtra::query().filter(PlanExtra::plan_id.eq(id)).delete().await?;
    Plan::query().filter(Plan::id.eq(id)).delete().await?;
    flash(&session, format!("پلن #{id} حذف شد."));
    Ok(admin_redirect("plans").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminCustomPlanInput {
    configuration: Value,
    #[validate(required, max_length(64))]
    settings_revision: String,
    #[validate(required, max_length(64))]
    source_revision: String,
}

pub async fn admin_custom_plan_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminCustomPlanInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let draft = Draft {
        configuration: &form.configuration,
        settings_revision: &form.settings_revision,
        source_revision: &form.source_revision,
    };
    match custom_plan_pricing::save(draft).await {
        Ok(_) => flash(&session, "تنظیمات تعرفه دست‌دوز ذخیره شد."),
        Err(error) if error.is::<Refusal>() => flash(&session, error.to_string()),
        Err(error) => return Err(error),
    }
    Ok(admin_redirect("plans").await)
}

// ── Orders ─────────────────────────────────────────────────────────────────

pub async fn admin_order_mark_paid(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::open_order(id, Some("admin_manual"), false).await?;
    flash(&session, format!("سفارش #{id} به عنوان پرداخت‌شده ثبت و اعمال شد."));
    Ok(admin_redirect("finance").await)
}

pub async fn admin_order_cancel(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::cancel_order_by_id(user.id, id, true).await?;
    flash(&session, format!("سفارش #{id} لغو شد."));
    Ok(admin_redirect("finance").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminOrderAssignInput {
    #[validate(required, max_length(180))]
    email: String,
    plan_id: u64,
    #[validate(max_length(32))]
    period: Option<String>,
    total_amount: Option<i64>,
}

pub async fn admin_order_assign(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminOrderAssignInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let email = form.email.trim().to_ascii_lowercase();
    let Some(target) = User::first_where(User::email.eq(&email)).await? else {
        flash(&session, format!("کاربر با ایمیل {email} یافت نشد."));
        return Ok(admin_redirect("finance").await);
    };
    let period = form.period.as_deref().unwrap_or("month_price").trim();
    let amount = match form.total_amount {
        Some(amount) => amount,
        None => Plan::find_or_fail(form.plan_id).await?.price,
    };
    let (order, extra) = commerce::assign_order(target.id, form.plan_id, period, amount).await?;
    let trade_no = extra.trade_no;
    commerce::open_order(order.id, Some("admin_assign"), false).await?;
    flash(&session, format!("سفارش {trade_no} به {email} تخصیص و فعال شد."));
    Ok(admin_redirect("finance").await)
}

// ── Users & CSV Export ─────────────────────────────────────────────────────

#[laravel::input]
#[validate(anyone)]
pub struct AdminUserGenerateInput {
    #[validate(max_length(80))]
    email_prefix: Option<String>,
    #[validate(max_length(80))]
    email_suffix: Option<String>,
    #[validate(max_length(128))]
    password: Option<String>,
    generate_count: Option<usize>,
    plan_id: Option<u64>,
    days: Option<i64>,
}

pub async fn admin_user_generate(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminUserGenerateInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let count = form.generate_count.unwrap_or(1).clamp(1, 50);
    let prefix = form
        .email_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("user");
    let suffix = form
        .email_suffix
        .as_deref()
        .map(|s| s.trim().trim_start_matches('@'))
        .filter(|s| !s.is_empty())
        .unwrap_or("irboard.local");
    let raw_pw = form
        .password
        .as_deref()
        .map(str::trim)
        .filter(|s| s.len() >= 8)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Ir{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
    let pw_hash = hash::make(&raw_pw).await?;
    let expires = laravel::now().timestamp().as_second() + form.days.unwrap_or(30).max(1) * 86_400;
    let mut created = 0usize;
    let mut last_email = String::new();

    for _ in 0..count {
        let short = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let email = format!("{prefix}-{short}@{suffix}").to_ascii_lowercase();
        let u = create!(User {
            name: prefix,
            email: &email,
            password: &pw_hash,
        })
        .await?;
        auth_api::ensure_profile(u.id).await?;
        auth_api::ensure_access_key(u.id).await?;
        if let Some(pid) = form.plan_id.filter(|&p| p > 0)
            && let Some(plan) = Plan::find(pid).await?
        {
            delivery::hand_out(u.id, &plan, Lasts::Until(expires), None).await?;
        }
        last_email = email;
        created += 1;
    }
    flash(
        &session,
        if created == 1 {
            format!("کاربر {last_email} با رمز {raw_pw} ایجاد شد.")
        } else {
            format!("{created} کاربر جدید با رمز مشترک {raw_pw} ایجاد شد.")
        },
    );
    Ok(admin_redirect("users").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminUserUpdateInput {
    balance_delta: Option<i64>,
    discount: Option<i32>,
    device_limit: Option<i32>,
    speed_limit: Option<i32>,
    #[validate(max_length(500))]
    remarks: Option<String>,
    quota_gb: Option<i64>,
    expired_days: Option<i64>,
    #[validate(max_length(128))]
    new_password: Option<String>,
}

pub async fn admin_user_update(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
    Valid(form): Valid<AdminUserUpdateInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut target = User::find_or_fail(uid).await?;
    let mut prof = auth_api::ensure_profile(uid).await?;
    if let Some(delta) = form.balance_delta.filter(|&d| d != 0) {
        let reference = format!(
            "admin:{}:{}:{}",
            user.id,
            if delta > 0 { "credit" } else { "debit" },
            uuid::Uuid::new_v4().simple()
        );
        create!(Posting {
            user_id: uid,
            amount: delta,
            reference: &reference,
        })
        .await?;
    }
    let discount = form.discount.unwrap_or(prof.discount).clamp(0, 100);
    let device_limit = form.device_limit.unwrap_or(prof.device_limit).max(0);
    let speed_limit = form.speed_limit.unwrap_or(prof.speed_limit).max(0);
    let remarks = form
        .remarks
        .as_deref()
        .map(str::trim)
        .unwrap_or(prof.remarks.as_str())
        .to_owned();
    update!(prof {
        discount,
        device_limit,
        speed_limit,
        remarks,
    })
    .await?;

    if let Some(pw) = form.new_password.as_deref().map(str::trim).filter(|s| s.len() >= 8) {
        let hashed = hash::make(pw).await?;
        update!(target { password: &hashed }).await?;
        auth_api::revoke_all_sessions(uid).await?;
    }
    if form.quota_gb.is_some() || form.expired_days.is_some() {
        let now = laravel::now().timestamp().as_second();
        if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(uid)).await? {
            let quota_bytes = form
                .quota_gb
                .map(|g| g.max(0).saturating_mul(1_073_741_824))
                .unwrap_or(sub.quota_bytes);
            update!(sub { quota_bytes }).await?;
            if let Some(days) = form.expired_days {
                delivery::set_expiry(&mut sub, now + days.max(0) * 86_400).await?;
            }
        } else if let Some(first_plan) = Plan::query().order_by(Plan::id.asc()).first().await? {
            let expires = now + form.expired_days.unwrap_or(30).max(1) * 86_400;
            let quota_bytes = form.quota_gb.map(|gb| gb.max(0).saturating_mul(1_073_741_824));
            delivery::hand_out(uid, &first_plan, Lasts::Until(expires), quota_bytes).await?;
        }
    }
    flash(&session, format!("اطلاعات کاربر #{uid} به‌روزرسانی شد."));
    Ok(admin_redirect("users").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminUserLoyaltyInput {
    delta: i64,
    #[validate(max_length(200))]
    reason: Option<String>,
}

pub async fn admin_user_loyalty(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
    Valid(form): Valid<AdminUserLoyaltyInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let _target = User::find_or_fail(uid).await?;
    let note = loyalty::admin_note(user.id, form.reason.as_deref().unwrap_or(""));
    let after = loyalty::adjust(uid, form.delta, &note).await?;
    flash(&session, format!("امتیاز وفاداری کاربر #{uid}: {after}"));
    Ok(admin_redirect("users").await)
}

pub async fn admin_user_reset_secret(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let _target = User::find_or_fail(uid).await?;
    let mut key = auth_api::ensure_access_key(uid).await?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let new_uuid = uuid::Uuid::new_v4().to_string();
    update!(key {
        token: &token,
        uuid: &new_uuid
    })
    .await?;
    flash(&session, format!("لینک اشتراک و UUID کاربر #{uid} بازنشانی شد."));
    Ok(admin_redirect("users").await)
}

pub async fn admin_user_toggle_admin(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if uid == user.id {
        flash(&session, "لغو دسترسی مدیریت خودتان مجاز نیست.");
        return Ok(admin_redirect("users").await);
    }
    let _target = User::find_or_fail(uid).await?;
    if Administrator::check(uid).await? {
        Administrator::query()
            .filter(Administrator::user_id.eq(uid))
            .delete()
            .await?;
        auth_api::revoke_all_sessions(uid).await?;
        flash(&session, format!("دسترسی مدیر کل از کاربر #{uid} گرفته شد."));
    } else {
        create!(Administrator { user_id: uid }).await?;
        flash(&session, format!("کاربر #{uid} به مدیر کل ارتقا یافت."));
    }
    Ok(admin_redirect("users").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminUserMailInput {
    #[validate(required, max_length(200))]
    subject: String,
    #[validate(required, max_length(8000))]
    body: String,
}

pub async fn admin_user_send_mail(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
    Valid(form): Valid<AdminUserMailInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let target = User::find_or_fail(uid).await?;
    auth_api::queue_plain_mail(&target.email, form.subject.trim(), form.body.trim(), "admin").await?;
    flash(&session, format!("ایمیل برای {} در صف ارسال قرار گرفت.", target.email));
    Ok(admin_redirect("users").await)
}

pub async fn admin_user_drop(
    user: Authenticated<User>,
    session: Session,
    Params(uid): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if uid == user.id {
        flash(&session, "حذف حساب مدیر جاری مجاز نیست.");
        return Ok(admin_redirect("users").await);
    }
    platform::drop_user(user.id, uid).await?;
    flash(&session, format!("کاربر #{uid} و داده‌های وابسته حذف شدند."));
    Ok(admin_redirect("users").await)
}

fn csv_escape(field: &str) -> String {
    let trimmed = field.replace(['\r', '\n'], " ");
    let safe = if trimmed.starts_with(['=', '+', '-', '@', '\t']) {
        format!("'{trimmed}")
    } else {
        trimmed
    };
    format!("\"{}\"", safe.replace('"', "\"\""))
}

pub async fn admin_users_export_csv(user: Authenticated<User>) -> laravel::Result<AxumResponse> {
    require_web_admin(user.id).await?;
    let users = User::query().order_by(User::id.asc()).get().await?;
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();
    let subs: BTreeMap<u64, Subscription> = Subscription::query()
        .get()
        .await?
        .into_iter()
        .map(|s| (s.user_id, s))
        .collect();
    let postings = Posting::query().get().await?;
    let mut balances: BTreeMap<u64, i64> = BTreeMap::new();
    for p in postings {
        *balances.entry(p.user_id).or_default() += p.amount;
    }

    let mut csv = String::from("id,name,email,balance,banned,is_staff,loyalty_points,quota_bytes,used_bytes,expires\n");
    for u in users {
        let p = profiles.get(&u.id);
        let s = subs.get(&u.id);
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            u.id,
            csv_escape(&u.name),
            csv_escape(&u.email),
            balances.get(&u.id).copied().unwrap_or(0),
            p.is_some_and(|x| x.banned),
            p.is_some_and(|x| x.is_staff),
            p.map(|x| x.loyalty_points).unwrap_or(0),
            s.map(|x| x.quota_bytes).unwrap_or(0),
            s.map(|x| x.used_bytes).unwrap_or(0),
            s.map(|x| x.expires).unwrap_or(0),
        ));
    }

    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"users.csv\""),
        ],
        csv,
    )
        .into_response())
}

// ── Nodes, Groups & Tunnels ────────────────────────────────────────────────

pub async fn admin_node_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let _node = Node::find_or_fail(id).await?;
    if let Some(mut ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await? {
        let next = !ex.show;
        update!(ex { show: next }).await?;
        flash(
            &session,
            if next {
                format!("نود #{id} نمایش داده می‌شود.")
            } else {
                format!("نود #{id} مخفی شد.")
            },
        );
    }
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_node_copy(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let orig = Node::find_or_fail(id).await?;
    let copy_name = format!("{} (کپی)", orig.name);
    let cloned = create!(Node {
        plan_id: orig.plan_id,
        name: &copy_name,
        protocol: &orig.protocol,
        host: &orig.host,
        port: orig.port,
        secret_hash: &orig.secret_hash,
        enabled: orig.enabled,
        seen: 0_i64,
    })
    .await?;
    if let Some(ex) = NodeExtra::first_where(NodeExtra::node_id.eq(id)).await? {
        create!(NodeExtra {
            node_id: cloned.id,
            group_ids: &ex.group_ids,
            route_ids: &ex.route_ids,
            parent_id: ex.parent_id,
            rate: &ex.rate,
            tags: &ex.tags,
            server_port: ex.server_port,
            network: &ex.network,
            network_settings: &ex.network_settings,
            tls: ex.tls,
            tls_settings: &ex.tls_settings,
            encryption: &ex.encryption,
            encryption_settings: &ex.encryption_settings,
            flow: &ex.flow,
            cipher: &ex.cipher,
            protocol_settings: &ex.protocol_settings,
            sort: ex.sort,
            show: false,
            online_count: 0_i32,
            load_status: "",
            last_push_at: 0_i64,
            reporter_ip: "",
        })
        .await?;
    }
    flash(&session, format!("نود #{id} به #{} کپی شد.", cloned.id));
    Ok(admin_redirect("nodes").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminGroupUpdateInput {
    #[validate(required, max_length(80))]
    name: String,
    addon_enabled: Option<String>,
    price_per_gb: i64,
    #[validate(max_length(500))]
    addon_note: Option<String>,
}

pub async fn admin_group_update(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminGroupUpdateInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut g = ServerGroup::find_or_fail(id).await?;
    let addon_enabled = form
        .addon_enabled
        .as_deref()
        .map(|v| matches!(v, "1" | "true" | "on"))
        .unwrap_or(form.price_per_gb > 0);
    update!(g {
        name: form.name.trim(),
        addon_enabled,
        price_per_gb: form.price_per_gb.max(0),
        addon_note: form.addon_note.as_deref().unwrap_or("").trim(),
    })
    .await?;
    flash(&session, format!("گروه سرور #{id} به‌روزرسانی شد."));
    Ok(admin_redirect("nodes").await)
}

pub async fn admin_tunnels_probe(user: Authenticated<User>, session: Session) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let list = protocols::tunnel_status(true).await?;
    let detected = list
        .iter()
        .filter(|r| r.get("detected").and_then(Value::as_bool).unwrap_or(false))
        .count();
    flash(
        &session,
        format!("بررسی زندهٔ تانل‌ها انجام شد: {detected} تانل فعال تشخیص داده شد."),
    );
    Ok(admin_redirect("nodes").await)
}

// ── Finance ────────────────────────────────────────────────────────────────

pub async fn admin_card_receipt(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<AxumResponse> {
    require_web_admin(user.id).await?;
    let card = CardPayment::find_or_fail(id).await?;
    if !receipts::attached(&card) {
        return Err(laravel::abort_with(404, "رسیدی ثبت نشده است."));
    }
    let (bytes, mime) = receipts::read(&card)
        .await?
        .ok_or_else(|| laravel::abort_with(404, "فایل رسید پیدا نشد."))?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "private, max-age=60"),
        ],
        bytes,
    )
        .into_response())
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminCardDiffInput {
    paid_amount: i64,
}

pub async fn admin_card_verify_different(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminCardDiffInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    card_decided(&session, cards::verify_amount(user.id, id, form.paid_amount).await).await
}

pub async fn admin_payment_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut p = Payment::find_or_fail(id).await?;
    let next = !p.enable;
    update!(p { enable: next }).await?;
    flash(
        &session,
        if next {
            format!("درگاه #{id} فعال شد.")
        } else {
            format!("درگاه #{id} غیرفعال شد.")
        },
    );
    Ok(admin_redirect("finance").await)
}

pub async fn admin_coupon_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut c = Coupon::find_or_fail(id).await?;
    let next = !c.show;
    update!(c { show: next }).await?;
    flash(
        &session,
        if next {
            format!("کوپن #{id} فعال شد.")
        } else {
            format!("کوپن #{id} غیرفعال شد.")
        },
    );
    Ok(admin_redirect("finance").await)
}

// ── Store, AppStore, Music & Agents ────────────────────────────────────────

pub async fn admin_product_drop(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let gone = match products::remove(id).await {
        Ok(gone) => gone,
        Err(error) => return refused_on_tab(&session, error, "store").await,
    };
    let text = if gone {
        format!("محصول #{id} حذف شد.")
    } else {
        format!("محصول #{id} فروش داشته است؛ مخفی شد و حذف نشد.")
    };
    flash(&session, text);
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminUrlProbeInput {
    #[validate(required, max_length(1000))]
    url: String,
}

pub async fn admin_apps_probe(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminUrlProbeInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    match content::probe_external_url(form.url.trim()).await {
        Ok(res) => {
            let status = res.get("status").and_then(Value::as_i64).unwrap_or(0);
            let ver = res.get("version").and_then(Value::as_str).unwrap_or("—");
            flash(&session, format!("پروب URL موفق بود: HTTP {status} | نسخه: {ver}"));
        }
        Err(err) => flash(&session, format!("خطای پروب URL: {err}")),
    }
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminMusicSettingsInput {
    enabled: Option<String>,
    daily_limit: Option<i64>,
    active_only: Option<String>,
    #[validate(max_length(1000))]
    hosts: Option<String>,
}

pub async fn admin_music_settings_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminMusicSettingsInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if let Some(en) = form.enabled.as_deref() {
        settings::set(
            "music_enabled",
            if matches!(en, "1" | "true" | "on") { "1" } else { "0" },
        )
        .await?;
    }
    if let Some(limit) = form.daily_limit {
        settings::set("music_daily_limit", limit.clamp(0, 1000).to_string()).await?;
    }
    if let Some(act) = form.active_only.as_deref() {
        settings::set(
            "music_active_only",
            if matches!(act, "1" | "true" | "on") { "1" } else { "0" },
        )
        .await?;
    }
    if let Some(hosts) = form.hosts.as_deref() {
        settings::set("music_hosts", hosts.trim()).await?;
    }
    content::bump_music_rev().await?;
    flash(&session, "تنظیمات بخش موزیک ذخیره شد.");
    Ok(admin_redirect("store").await)
}

pub async fn admin_music_section_drop(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    MusicSectionTrack::query()
        .filter(MusicSectionTrack::section_id.eq(id))
        .delete()
        .await?;
    MusicSection::query().filter(MusicSection::id.eq(id)).delete().await?;
    content::bump_music_rev().await?;
    flash(&session, format!("بخش موزیک #{id} حذف شد."));
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminMusicSectionTrackInput {
    track_id: u64,
    #[validate(max_length(16))]
    action: Option<String>,
}

pub async fn admin_music_section_tracks(
    user: Authenticated<User>,
    session: Session,
    Params(section_id): Params<u64>,
    Valid(form): Valid<AdminMusicSectionTrackInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let action = form.action.as_deref().unwrap_or("add");
    if action == "remove" {
        MusicSectionTrack::query()
            .filter(MusicSectionTrack::section_id.eq(section_id))
            .filter(MusicSectionTrack::track_id.eq(form.track_id))
            .delete()
            .await?;
        flash(&session, "ترک از بخش جدا شد.");
    } else {
        let exists = MusicSectionTrack::query()
            .filter(MusicSectionTrack::section_id.eq(section_id))
            .filter(MusicSectionTrack::track_id.eq(form.track_id))
            .first()
            .await?;
        if exists.is_none() {
            create!(MusicSectionTrack {
                section_id,
                track_id: form.track_id,
                sort: 0_i32,
            })
            .await?;
        }
        flash(&session, "ترک به بخش اضافه شد.");
    }
    content::bump_music_rev().await?;
    Ok(admin_redirect("store").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminAgentsSettingsInput {
    auto_enabled: Option<String>,
    per_day: Option<i64>,
}

pub async fn admin_agents_settings_save(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminAgentsSettingsInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    if let Some(en) = form.auto_enabled.as_deref() {
        settings::set(
            "agent_auto_enabled",
            if matches!(en, "1" | "true" | "on") { "1" } else { "0" },
        )
        .await?;
    }
    if let Some(pd) = form.per_day {
        settings::set("agent_per_day_limit", pd.clamp(1, 500).to_string()).await?;
    }
    flash(&session, "تنظیمات ایجنت ذخیره شد.");
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_source_drop(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    AgentItem::query().filter(AgentItem::source_id.eq(id)).delete().await?;
    AgentSource::query().filter(AgentSource::id.eq(id)).delete().await?;
    flash(&session, format!("منبع #{id} و موارد کشف‌شده‌اش حذف شدند."));
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_source_test(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let src = AgentSource::find_or_fail(id).await?;
    match content::agent_test_source(&src.kind, &src.address).await {
        Ok(res) => {
            let count = res.get("count").and_then(Value::as_u64).unwrap_or(0);
            flash(&session, format!("تست منبع #{id} موفق بود: {count} مورد شناسایی شد."));
        }
        Err(err) => flash(&session, format!("تست منبع #{id} ناموفق بود: {err}")),
    }
    Ok(admin_redirect("agents").await)
}

pub async fn admin_agent_item_again(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut item = AgentItem::find_or_fail(id).await?;
    update!(item { state: "pending" }).await?;
    flash(&session, format!("مورد #{id} به صف بررسی بازگردانده شد."));
    Ok(admin_redirect("agents").await)
}

// ── Content, Tickets & Devices ─────────────────────────────────────────────

pub async fn admin_notice_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut n = Notice::find_or_fail(id).await?;
    let next = !n.show;
    update!(n { show: next }).await?;
    flash(&session, format!("اطلاعیه #{id} به‌روزرسانی شد."));
    Ok(admin_redirect("content").await)
}

pub async fn admin_knowledge_toggle(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut k = KnowledgeArticle::find_or_fail(id).await?;
    let next = !k.show;
    update!(k { show: next }).await?;
    flash(&session, format!("مقاله #{id} به‌روزرسانی شد."));
    Ok(admin_redirect("content").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminTicketReplyInput {
    #[validate(required, max_length(4000))]
    message: String,
}

pub async fn admin_ticket_reply(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminTicketReplyInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    tickets::answer(id, user.id, &form.message).await?;
    flash(&session, format!("پاسخ تیکت #{id} ارسال شد."));
    Ok(admin_redirect("content").await)
}

pub async fn admin_ticket_close(
    user: Authenticated<User>,
    session: Session,
    Params(id): Params<u64>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    tickets::close(Ticket::find_or_fail(id).await?.id).await?;
    flash(&session, format!("تیکت #{id} بسته شد."));
    Ok(admin_redirect("content").await)
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminDeviceForgetInput {
    user_id: u64,
    #[validate(required, max_length(128))]
    hash: String,
}

pub async fn admin_device_forget(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminDeviceForgetInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    device::forget_device(form.user_id, form.hash.trim()).await?;
    flash(&session, format!("دستگاه کاربر #{} حذف شد.", form.user_id));
    Ok(admin_redirect("settings").await)
}
