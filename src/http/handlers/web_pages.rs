use crate::models::{
    Administrator, AgentItem, AgentSource, ApiSession, AppBanner, AppCatalogItem, BotChannel, CardPayment,
    CommissionLog, Coupon, DeviceBan, Giftcard, InviteCode, KnowledgeArticle, LoyaltyLog, MusicSection, MusicTrack,
    Node, NodeExtra, Notice, Order, Payment, Plan, Product, ProductDelivery, ProductItem, ResellerLog, ReservedPlan,
    ServerGroup, ServerRoute, Subscription, Ticket, TunnelMap, User, UserProfile,
};
use crate::services::{auth_api, billing, commerce, content, device, platform, protocols, settings};
use laravel::{
    auth::Authenticated,
    hash,
    inertia::{self, Page, props},
    model::{create, update},
    prelude::*,
    validation::invalid,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

async fn require_web_admin(uid: u64) -> laravel::Result<()> {
    laravel::abort_unless(Administrator::check(uid).await?, 403)
}

async fn require_web_staff(uid: u64) -> laravel::Result<()> {
    let prof = auth_api::ensure_profile(uid).await?;
    laravel::abort_unless(prof.is_staff || Administrator::check(uid).await?, 403)
}

// ── Storefront, App Store & Music Page (/store) ────────────────────────────

pub async fn store_show(user: Authenticated<User>) -> laravel::Result<Page> {
    let uid = user.id;
    let admin = Administrator::check(uid).await?;
    let balance = billing::balance(uid).await?;
    let products = content::product_list_for_user().await?;
    let deliveries = ProductDelivery::query()
        .filter(ProductDelivery::user_id.eq(uid))
        .order_by(ProductDelivery::id.desc())
        .get()
        .await?;
    let mut purchases = Vec::new();
    for d in deliveries {
        if let Some(view) = content::delivery_view_for_order(d.order_id as u64, Some(uid)).await? {
            purchases.push(view);
        }
    }
    let appstore = content::appstore_catalog_json(false).await?;
    let music = content::music_catalogue_for_user(uid, None).await?;
    Ok(inertia::render(
        "Store",
        props! { admin, balance, products, purchases, appstore, music },
    ))
}

pub async fn store_buy_product(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let (order, _extra) = commerce::create_product_order(user.id, id, "web").await?;
    if billing::balance(user.id).await? >= order.amount {
        commerce::open_order(order.id, Some("wallet"), order.amount > 0).await?;
        return Ok(Redirect::to("/store"));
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
        .filter(CommissionLog::invite_user_id.eq(uid))
        .order_by(CommissionLog::id.desc())
        .limit(30)
        .get()
        .await?;
    let loyalty = commerce::loyalty_info(uid).await?;
    let loyalty_logs = LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(uid))
        .order_by(LoyaltyLog::id.desc())
        .limit(30)
        .get()
        .await?;
    let addons = commerce::addon_list(uid).await?;
    let custom_plan = commerce::custom_plan_catalogue().await?;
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

pub async fn invites_generate(user: Authenticated<User>) -> laravel::Result<Redirect> {
    commerce::create_invite_code(user.id).await?;
    Ok(Redirect::to("/invites"))
}

#[laravel::input]
#[validate(anyone)]
pub struct TransferInput {
    amount: i64,
}

pub async fn invites_transfer(
    user: Authenticated<User>,
    Valid(form): Valid<TransferInput>,
) -> laravel::Result<Redirect> {
    commerce::transfer_commission_to_wallet(user.id, form.amount).await?;
    Ok(Redirect::to("/invites"))
}

#[laravel::input]
#[validate(anyone)]
pub struct RedeemInput {
    #[validate(required, max_length(80))]
    code: String,
}

pub async fn redeem_code(user: Authenticated<User>, Valid(form): Valid<RedeemInput>) -> laravel::Result<Redirect> {
    commerce::redeem_giftcard(user.id, &form.code).await?;
    Ok(Redirect::to("/invites"))
}

#[laravel::input]
#[validate(anyone)]
pub struct LoyaltyRedeemInput {
    #[validate(required, max_length(16))]
    kind: String,
    pack: i64,
}

pub async fn loyalty_redeem_web(
    user: Authenticated<User>,
    Valid(form): Valid<LoyaltyRedeemInput>,
) -> laravel::Result<Redirect> {
    commerce::loyalty_redeem(user.id, &form.kind, form.pack).await?;
    Ok(Redirect::to("/invites"))
}

pub async fn addon_enable_web(user: Authenticated<User>, Params(gid): Params<u64>) -> laravel::Result<Redirect> {
    commerce::addon_enable(user.id, gid).await?;
    Ok(Redirect::to("/invites"))
}

pub async fn addon_disable_web(user: Authenticated<User>, Params(gid): Params<u64>) -> laravel::Result<Redirect> {
    commerce::addon_disable(user.id, gid).await?;
    Ok(Redirect::to("/invites"))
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
    let notices = Notice::query()
        .filter(Notice::show.eq(true))
        .order_by(Notice::id.desc())
        .limit(20)
        .get()
        .await?
        .into_iter()
        .filter(|n| {
            n.target_email
                .as_deref()
                .is_none_or(|e| e.trim().is_empty() || e.eq_ignore_ascii_case(&user.email))
        })
        .collect::<Vec<_>>();
    let articles = KnowledgeArticle::query()
        .filter(KnowledgeArticle::show.eq(true))
        .order_by(KnowledgeArticle::sort.asc())
        .get()
        .await?;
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
    if !hash::check(&form.old_password, &user.password).await {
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

pub async fn admin_show(user: Authenticated<User>) -> laravel::Result<Page> {
    require_web_admin(user.id).await?;
    let overview = platform::stat_overview().await?;
    let users_raw = User::query().order_by(User::id.desc()).limit(100).get().await?;
    let profiles: BTreeMap<u64, UserProfile> = UserProfile::query()
        .get()
        .await?
        .into_iter()
        .map(|p| (p.user_id, p))
        .collect();
    let mut users = Vec::new();
    for u in users_raw {
        let p = profiles.get(&u.id);
        users.push(json!({
            "id": u.id,
            "name": u.name,
            "email": u.email,
            "balance": billing::balance(u.id).await?,
            "banned": p.map(|x| x.banned).unwrap_or(false),
            "is_staff": p.map(|x| x.is_staff).unwrap_or(false),
            "loyalty_points": p.map(|x| x.loyalty_points).unwrap_or(0),
            "device_count": p.map(|x| x.device_count).unwrap_or(0),
        }));
    }
    let nodes: Vec<Value> = protocols::load_full_nodes()
        .await?
        .iter()
        .map(protocols::FullNode::to_admin_json)
        .collect();
    let groups = ServerGroup::query().order_by(ServerGroup::id.asc()).get().await?;
    let routes = ServerRoute::query().order_by(ServerRoute::id.asc()).get().await?;
    let tunnels = protocols::tunnel_status(false).await?;
    let card_payments = CardPayment::query()
        .order_by(CardPayment::id.desc())
        .limit(50)
        .get()
        .await?;
    let coupons = Coupon::query().order_by(Coupon::id.desc()).limit(50).get().await?;
    let giftcards = Giftcard::query().order_by(Giftcard::id.desc()).limit(50).get().await?;
    let products = Product::query().order_by(Product::id.desc()).get().await?;
    let deliveries = ProductDelivery::query()
        .order_by(ProductDelivery::id.desc())
        .limit(50)
        .get()
        .await?;
    let apps = AppCatalogItem::query()
        .order_by(AppCatalogItem::id.desc())
        .get()
        .await?;
    let banners = AppBanner::query().order_by(AppBanner::id.desc()).get().await?;
    let music_sections = MusicSection::query().order_by(MusicSection::sort.asc()).get().await?;
    let music_tracks = MusicTrack::query()
        .order_by(MusicTrack::id.desc())
        .limit(50)
        .get()
        .await?;
    let agent_sources = AgentSource::query().order_by(AgentSource::id.desc()).get().await?;
    let agent_items = AgentItem::query()
        .order_by(AgentItem::id.desc())
        .limit(50)
        .get()
        .await?;
    let notices = Notice::query().order_by(Notice::id.desc()).limit(50).get().await?;
    let articles = KnowledgeArticle::query()
        .order_by(KnowledgeArticle::id.desc())
        .limit(50)
        .get()
        .await?;
    let payments = Payment::query().order_by(Payment::sort.asc()).get().await?;
    let shared_devices = device::shared_devices().await?;
    let device_bans = DeviceBan::query()
        .order_by(DeviceBan::id.desc())
        .limit(50)
        .get()
        .await?;
    let bot_channels = BotChannel::query().order_by(BotChannel::id.asc()).get().await?;
    let agent_model = content::agent_model_status().await?;
    let payment_health = commerce::payment_health_check().await?;
    let payment_proxy = json!({
        "enabled": settings::get_bool("payment_proxy_enable", false).await?,
        "url": settings::get_or("payment_proxy_url", "").await?,
        "has_secret": !settings::get_or("mirror_secret", "").await?.trim().is_empty()
            || !settings::get_or("payment_proxy_secret", "").await?.trim().is_empty(),
    });
    let stock_counts = content::product_stock_counts().await?;
    let now = laravel::now().timestamp().as_second();
    let today = now - now % 86400;
    let server_rank = platform::stat_server_rank(today).await?;
    let secure_path = settings::get_or("secure_path", "admin").await?;
    let orders = Order::query().order_by(Order::id.desc()).limit(50).get().await?;
    let tickets = Ticket::query().order_by(Ticket::id.desc()).limit(50).get().await?;
    let config = settings::admin_config(None).await?;
    let exchange_rate = settings::current_exchange_rate().await?;
    let protocol_list = protocols::protocol_catalog();

    Ok(inertia::render(
        "Admin",
        props! {
            overview,
            users,
            nodes,
            groups,
            routes,
            tunnels,
            card_payments,
            coupons,
            giftcards,
            products,
            stock_counts,
            deliveries,
            apps,
            banners,
            music_sections,
            music_tracks,
            agent_sources,
            agent_items,
            agent_model,
            notices,
            articles,
            payments,
            payment_health,
            payment_proxy,
            bot_channels,
            shared_devices,
            device_bans,
            server_rank,
            secure_path,
            orders,
            tickets,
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_notice_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Notice::query().filter(Notice::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_knowledge_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    KnowledgeArticle::query()
        .filter(KnowledgeArticle::id.eq(id))
        .delete()
        .await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_group_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    ServerGroup::query().filter(ServerGroup::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_route_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    ServerRoute::query().filter(ServerRoute::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_tunnel_toggle(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    protocols::toggle_tunnel(id, None).await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_tunnel_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Valid(form): Valid<AdminCouponInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let now = laravel::now().timestamp().as_second();
    create!(Coupon {
        code: form.code.trim(),
        name: &form.name,
        coupon_type: 2_i32,
        value: form.value.clamp(1, 100),
        show: true,
        limit_use: Some(100_i32),
        limit_use_with_user: Some(1_i32),
        limit_plan_ids: "[]",
        limit_period: "[]",
        owner_user_id: None::<i64>,
        is_gift: false,
        gift_plan_id: None::<i64>,
        gift_period: None::<String>,
        gift_custom_snapshot: None::<String>,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 90 * 86400,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_coupon_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Coupon::query().filter(Coupon::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminGiftcardInput {
    #[validate(required, max_length(80))]
    name: String,
    card_type: i32,
    value: i64,
}

pub async fn admin_giftcard_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminGiftcardInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let now = laravel::now().timestamp().as_second();
    let code = format!("GC-{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_uppercase());
    create!(Giftcard {
        code: &code,
        name: &form.name,
        card_type: form.card_type.clamp(1, 5),
        value: form.value.max(1),
        plan_id: None::<i64>,
        limit_use: 1_i32,
        used_count: 0_i32,
        started_at: now - 60,
        ended_at: now + 90 * 86400,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_giftcard_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Giftcard::query().filter(Giftcard::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminPaymentInput {
    #[validate(required, max_length(80))]
    name: String,
    #[validate(required, max_length(40))]
    payment: String,
    #[validate(max_length(2000))]
    config_json: Option<String>,
    #[validate(max_length(253))]
    notify_domain: Option<String>,
}

pub async fn admin_payment_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminPaymentInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let cfg_raw = form.config_json.as_deref().unwrap_or("").trim();
    let cfg = if cfg_raw.is_empty() {
        "{}".to_owned()
    } else {
        serde_json::from_str::<Value>(cfg_raw)
            .map(|v| v.to_string())
            .unwrap_or_else(|_| "{}".to_owned())
    };
    let notify = form.notify_domain.as_deref().unwrap_or("").trim();
    create!(Payment {
        uuid: &uuid::Uuid::new_v4().simple().to_string(),
        payment: form.payment.trim(),
        name: form.name.trim(),
        icon: None::<String>,
        config_json: &cfg,
        notify_domain: (!notify.is_empty()).then_some(notify.to_owned()),
        handling_fee_fixed: None::<i64>,
        handling_fee_percent: None::<String>,
        enable: true,
        sort: 0_i32,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_payment_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    Payment::query().filter(Payment::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_payment_proxy_check(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let res = commerce::payment_proxy_check().await?;
    if let Ok(session) = request.session() {
        session.put("status", commerce::payment_proxy_describe(&res));
    }
    Ok(Redirect::to("/admin"))
}

pub async fn admin_payment_check_pending(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let res = commerce::check_pending_payments().await?;
    if let Ok(session) = request.session() {
        let checked = res.get("checked").and_then(Value::as_i64).unwrap_or(0);
        let settled = res.get("settled").and_then(Value::as_i64).unwrap_or(0);
        session.put(
            "status",
            format!("بررسی معلق‌ها انجام شد: {checked} مورد بررسی، {settled} تسویه شد."),
        );
    }
    Ok(Redirect::to("/admin"))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminProductInput {
    #[validate(required, max_length(80))]
    name: String,
    #[validate(required, max_length(40))]
    category: String,
    price: i64,
    #[validate(required, max_length(20))]
    delivery_mode: String,
    #[validate(max_length(1000))]
    description: Option<String>,
}

pub async fn admin_product_create(
    user: Authenticated<User>,
    Valid(form): Valid<AdminProductInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mode = match form.delivery_mode.as_str() {
        "manual" => "manual",
        "unlimited" => "unlimited",
        _ => "stock",
    };
    create!(Product {
        name: &form.name,
        category: &form.category,
        description: form.description.as_deref().unwrap_or("").trim(),
        icon: None::<String>,
        price: form.price.max(0),
        delivery_mode: mode,
        fields_json: r#"[{"key":"account","label":"مشخصات","type":"text","secret":false},{"key":"secret","label":"رمز","type":"secret","secret":true}]"#,
        unlimited_sealed: None::<String>,
        show: true,
        sort: 0_i32,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminProductStockInput {
    product_id: u64,
    #[validate(required, max_length(20000))]
    raw: String,
}

pub async fn admin_product_stock_import(
    user: Authenticated<User>,
    session: Session,
    Valid(form): Valid<AdminProductStockInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let product = Product::find_or_fail(form.product_id).await?;
    let fields: Vec<Value> = serde_json::from_str(&product.fields_json).unwrap_or_default();
    let (units, rejected) = content::parse_product_import(&fields, &form.raw);
    for u in &units {
        let sealed = content::seal_json(u)?;
        create!(ProductItem {
            product_id: product.id,
            sealed_data: &sealed,
            status: 0_i32,
            order_id: None::<i64>,
            reserved_at: None::<i64>,
            sold_at: None::<i64>,
        })
        .await?;
    }
    session.put(
        "status",
        format!(
            "ورود انبار انجام شد: {} مورد ثبت و {} خط رد شد.",
            units.len(),
            rejected.len()
        ),
    );
    Ok(Redirect::to("/admin"))
}

#[laravel::input]
#[validate(anyone)]
pub struct AdminManualDeliverInput {
    #[validate(required, max_length(2000))]
    account: String,
    #[validate(max_length(2000))]
    secret: Option<String>,
}

pub async fn admin_product_deliver(
    user: Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<AdminManualDeliverInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut del = ProductDelivery::find_or_fail(id).await?;
    let payload = json!({
        "account": form.account.trim(),
        "secret": form.secret.as_deref().unwrap_or("").trim(),
    });
    let sealed = content::seal_json(&payload)?;
    let now = laravel::now().timestamp().as_second();
    update!(del {
        sealed_data: Some(sealed),
        status: 1_i32,
        delivered_at: Some(now),
    })
    .await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_app_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    AppCatalogItem::query()
        .filter(AppCatalogItem::id.eq(id))
        .delete()
        .await?;
    Ok(Redirect::to("/admin"))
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
    let link = form.link_url.as_deref().unwrap_or("").trim();
    create!(AppBanner {
        title: form.title.trim(),
        image_url: form.image_url.trim(),
        link_url: (!link.is_empty()).then_some(link.to_owned()),
        show: true,
        sort: 0_i32,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_banner_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    AppBanner::query().filter(AppBanner::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_music_track_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    MusicTrack::query().filter(MusicTrack::id.eq(id)).delete().await?;
    content::bump_music_rev().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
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
        every: 6_i32,
        per_day: 20_i32,
        options_json: "{}",
        last_run_at: None::<i64>,
        last_error: None::<String>,
    })
    .await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_agent_source_run(
    user: Authenticated<User>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let added = content::agent_run_source(id).await?;
    if let Ok(session) = request.session() {
        session.put(
            "status",
            format!("اسکن منبع #{id} پایان یافت: {added} مورد جدید کشف شد."),
        );
    }
    Ok(Redirect::to("/admin"))
}

pub async fn admin_agent_item_accept(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    content::publish_agent_item(id, None).await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_bot_channel_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    BotChannel::query().filter(BotChannel::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_device_revert(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    device::revert_ban(id).await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_backup_now(user: Authenticated<User>, request: Request) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let res = platform::send_scheduled_backup().await?;
    if let Ok(session) = request.session() {
        let path = res.get("path").and_then(Value::as_str).unwrap_or("backups/");
        session.put("status", format!("نسخهٔ پشتیبان ذخیره شد: {path}"));
    }
    Ok(Redirect::to("/admin"))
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
    Ok(Redirect::to("/admin"))
}

pub async fn admin_node_drop(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    NodeExtra::query().filter(NodeExtra::node_id.eq(id)).delete().await?;
    TunnelMap::query().filter(TunnelMap::node_id.eq(id)).delete().await?;
    Node::query().filter(Node::id.eq(id)).delete().await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_card_approve(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::card_verify_full(user.id, id).await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_card_reject_web(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    commerce::card_reject(user.id, id, "رد شده توسط مدیر").await?;
    Ok(Redirect::to("/admin"))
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
    Valid(form): Valid<AdminSettingInput>,
) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    settings::set(form.key.trim(), form.value.as_deref().unwrap_or("").trim()).await?;
    Ok(Redirect::to("/admin"))
}

pub async fn admin_user_toggle_ban(user: Authenticated<User>, Params(uid): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut prof = auth_api::ensure_profile(uid).await?;
    let next = !prof.banned;
    update!(prof { banned: next }).await?;
    if next {
        auth_api::revoke_all_sessions(uid).await?;
    }
    Ok(Redirect::to("/admin"))
}

pub async fn admin_user_toggle_staff(user: Authenticated<User>, Params(uid): Params<u64>) -> laravel::Result<Redirect> {
    require_web_admin(user.id).await?;
    let mut prof = auth_api::ensure_profile(uid).await?;
    let next = !prof.is_staff;
    update!(prof { is_staff: next }).await?;
    Ok(Redirect::to("/admin"))
}
