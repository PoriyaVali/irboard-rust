//! Support tickets. The app, the website, the bot, resellers and administrators go by the same rules,
//! those of PHP Irboard's `TicketService` and `TicketController`.
//!
//! Whose turn it is follows from who wrote last: PHP keeps it in a column, `reply_status`.

use super::{
    auth_api, billing, calendar,
    payments::money,
    protocols::BYTES_PER_GB,
    settings,
    telegram::{self, shortened},
};
use crate::{
    jobs::TicketNotice,
    models::{Order, Plan, Subscription, Ticket, TicketMessage, User, UserProfile},
};
use laravel::{
    cache,
    db::{self, Builder, Condition, Expr, col},
    http::client,
    model::{create, update},
    time::ToSpan,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::net::IpAddr;

/// What PHP's column takes, in bytes.
const LONGEST_MESSAGE: usize = 65_535;
/// PHP's column again, in characters.
const LONGEST_SUBJECT: usize = 255;

/// A ticket with PHP's columns.
#[derive(Debug, Clone, Serialize, db::FromRow)]
pub struct Line {
    pub id: u64,
    pub user_id: u64,
    /// Not one of PHP's: who asks, for those who answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub subject: String,
    pub level: i32,
    /// 0 is open, 1 is closed.
    pub status: i32,
    /// 0 waits for us, 1 is answered.
    pub reply_status: i32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The tickets somebody may see.
#[derive(Clone)]
pub struct Search {
    rows: Builder,
}

impl Search {
    pub fn everything() -> Self {
        Self {
            rows: db::table("tickets").left_join("users", col("users.id").eq(col("tickets.user_id"))),
        }
    }

    pub fn of(user_id: u64) -> Self {
        Self::everything().only(col("tickets.user_id").eq(user_id as i64))
    }

    /// Those of a reseller's customers: whom it invited, never staff.
    pub fn of_customers_of(reseller: u64) -> Self {
        let reseller = reseller as i64;
        Self::everything().only(db::raw!(
            "EXISTS (SELECT 1 FROM user_profiles WHERE user_profiles.user_id = tickets.user_id \
             AND user_profiles.invite_user_id = {reseller} AND user_profiles.is_staff = 0) \
             AND NOT EXISTS (SELECT 1 FROM administrators WHERE administrators.user_id = tickets.user_id)"
        ))
    }

    pub fn only(mut self, condition: impl Into<Condition>) -> Self {
        self.rows = self.rows.filter(condition.into());
        self
    }

    pub fn closed(self, closed: bool) -> Self {
        self.only(col("tickets.closed").eq(closed))
    }

    pub fn in_turn(self, states: Vec<i64>) -> Self {
        self.only(reply_status().is_in(states))
    }

    pub async fn count(&self) -> laravel::Result<u64> {
        self.rows.count().await
    }

    pub async fn newest(&self) -> laravel::Result<Vec<Line>> {
        self.sorted("tickets.created_at").select(columns()).get().await
    }

    /// A page of the tickets opened last, counted from 1.
    pub async fn page(&self, page: u64, size: u64) -> laravel::Result<Vec<Line>> {
        self.cut("tickets.created_at", page, size).await
    }

    /// A page of the tickets something happened to last.
    pub async fn page_of_activity(&self, page: u64, size: u64) -> laravel::Result<Vec<Line>> {
        self.cut("tickets.updated_at", page, size).await
    }

    async fn cut(&self, order: &'static str, page: u64, size: u64) -> laravel::Result<Vec<Line>> {
        self.sorted(order)
            .offset(page.max(1).saturating_sub(1).saturating_mul(size))
            .limit(size)
            .select(columns())
            .get()
            .await
    }

    fn sorted(&self, order: &'static str) -> Builder {
        self.rows
            .clone()
            .order_by(col(order).desc())
            .order_by(col("tickets.id").desc())
    }

    /// One of them, or an error that says there is none.
    pub async fn find(&self, id: u64) -> laravel::Result<Line> {
        self.clone()
            .only(col("tickets.id").eq(id as i64))
            .rows
            .select(columns())
            .first()
            .await?
            .ok_or_else(missing)
    }
}

fn missing() -> laravel::Error {
    laravel::abort_with(404, "تیکت پیدا نشد.")
}

fn reply_status() -> Expr {
    db::expr(db::raw!(
        "coalesce((SELECT said.user_id <> tickets.user_id FROM ticket_messages AS said \
         WHERE said.ticket_id = tickets.id ORDER BY said.id DESC LIMIT 1), 0)"
    ))
}

fn columns() -> Vec<db::Selection> {
    vec![
        col("tickets.id").into(),
        col("tickets.user_id").into(),
        col("users.email").into(),
        col("tickets.subject").into(),
        col("tickets.level").into(),
        col("tickets.closed").alias("status"),
        reply_status().alias("reply_status"),
        db::expr(db::raw!("unixepoch(tickets.created_at)")).alias("created_at"),
        db::expr(db::raw!("unixepoch(tickets.updated_at)")).alias("updated_at"),
    ]
}

/// From which side of the counter a conversation is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Customer,
    Support,
}

/// A ticket with everything said in it, as PHP's pages expect it. What the reader's own side wrote is
/// `is_me`, whoever of support it was.
pub async fn conversation(ticket: &Line, reader: Reader) -> laravel::Result<Value> {
    let said = TicketMessage::query()
        .filter(TicketMessage::ticket_id.eq(ticket.id))
        .order_by(TicketMessage::id.asc())
        .get()
        .await?;
    let mut whole = json!(ticket);
    if reader == Reader::Customer {
        whole.as_object_mut().map(|columns| columns.remove("email"));
    }
    whole["message"] = said
        .iter()
        .map(|message| {
            let customers = message.user_id == ticket.user_id;
            json!({
                "id": message.id,
                "user_id": message.user_id,
                "ticket_id": message.ticket_id,
                "message": message.message,
                "created_at": message.created_at.as_second(),
                "updated_at": message.updated_at.as_second(),
                "is_me": customers == (reader == Reader::Customer),
            })
        })
        .collect();
    Ok(whole)
}

/// What a message may be: something, and no longer than PHP's column.
pub fn checked_message(message: &str) -> laravel::Result<&str> {
    let message = message.trim();
    if message.is_empty() {
        return Err(laravel::abort_with(422, "متن پیام الزامی است."));
    }
    if message.len() > LONGEST_MESSAGE {
        return Err(laravel::abort_with(422, "متن پیام خیلی طولانی است."));
    }
    Ok(message)
}

pub fn checked_subject(subject: &str) -> laravel::Result<&str> {
    let subject = subject.trim();
    if subject.is_empty() {
        return Err(laravel::abort_with(422, "موضوع تیکت الزامی است."));
    }
    if subject.chars().count() > LONGEST_SUBJECT {
        return Err(laravel::abort_with(422, "موضوع تیکت خیلی طولانی است."));
    }
    Ok(subject)
}

pub async fn has_open(user_id: u64) -> laravel::Result<Option<u64>> {
    Ok(Ticket::query()
        .filter(Ticket::user_id.eq(user_id) & Ticket::closed.eq(false))
        .order_by(Ticket::id.desc())
        .first()
        .await?
        .map(|ticket| ticket.id))
}

/// Whether the panel takes tickets from this customer: from everybody, from who has bought something,
/// or from nobody (`ticket_status`).
pub async fn admitted(user_id: u64) -> laravel::Result<()> {
    match settings::get_i64("ticket_status", 0).await? {
        0 => Ok(()),
        1 => {
            let bought = Order::query()
                .filter(
                    Order::user_id.eq(user_id) & Order::status.is_in(["paid", "completed", "discounted", "refunded"]),
                )
                .exists()
                .await?;
            if bought {
                Ok(())
            } else {
                Err(laravel::abort_with(422, "ابتدا یک بسته خریداری کنید."))
            }
        }
        _ => Err(laravel::abort_with(422, "ثبت تیکت در حال حاضر غیرفعال است.")),
    }
}

/// A customer's new ticket. One at a time: the open one has to be closed first.
pub async fn open(
    user_id: u64,
    subject: &str,
    level: i32,
    message: &str,
    address: Option<&str>,
) -> laravel::Result<Ticket> {
    let (subject, message) = (checked_subject(subject)?, checked_message(message)?);
    let ticket = db::transaction(async |_| {
        if has_open(user_id).await?.is_some() {
            return Err(laravel::abort_with(422, "ابتدا تیکت باز قبلی را ببندید."));
        }
        admitted(user_id).await?;
        write(user_id, subject, level, message).await
    })
    .await?;
    tell_support(&ticket, message, false, address).await;
    Ok(ticket)
}

/// What the customer asks for with a button becomes a ticket, whatever the panel takes otherwise.
pub async fn open_for(
    user_id: u64,
    subject: &str,
    level: i32,
    message: &str,
    address: Option<&str>,
) -> laravel::Result<Ticket> {
    let ticket = db::transaction(async |_| write(user_id, subject, level, message).await).await?;
    tell_support(&ticket, message, false, address).await;
    Ok(ticket)
}

async fn write(user_id: u64, subject: &str, level: i32, message: &str) -> laravel::Result<Ticket> {
    let ticket = create!(Ticket {
        user_id,
        subject,
        level: level.clamp(0, 2),
        closed: false,
    })
    .await?;
    create!(TicketMessage {
        ticket_id: ticket.id,
        user_id,
        message,
    })
    .await?;
    Ok(ticket)
}

/// The customer goes on with an open ticket. In the app and on the website it is the customer's turn
/// only once support has answered; in the bot they may always add something.
pub async fn reply(
    user_id: u64,
    id: u64,
    message: &str,
    in_turn: bool,
    address: Option<&str>,
) -> laravel::Result<Ticket> {
    let message = checked_message(message)?;
    let ticket = db::transaction(async |_| {
        let ticket = Ticket::find(id)
            .await?
            .filter(|ticket| ticket.user_id == user_id)
            .ok_or_else(missing)?;
        if ticket.closed {
            return Err(laravel::abort_with(422, "تیکت بسته شده است."));
        }
        if in_turn && Search::of(user_id).find(id).await?.reply_status == 0 {
            return Err(laravel::abort_with(422, "لطفاً منتظر پاسخ پشتیبانی بمانید."));
        }
        say(id, user_id, message).await?;
        Ok(ticket)
    })
    .await?;
    tell_support(&ticket, message, true, address).await;
    Ok(ticket)
}

/// Support's answer. It opens a closed ticket again and reaches the customer on Telegram, and by
/// e-mail at most once in half an hour.
pub async fn answer(id: u64, by: u64, message: &str) -> laravel::Result<Ticket> {
    let message = checked_message(message)?;
    let ticket = db::transaction(async |_| {
        let ticket = Ticket::find(id).await?.ok_or_else(missing)?;
        say(id, by, message).await?;
        Ok(ticket)
    })
    .await?;
    if let Err(error) = tell_customer(&ticket, by, message).await {
        tracing::warn!(target: "irboard::tickets", %error, ticket = id, "The customer was not told about the answer");
    }
    Ok(ticket)
}

async fn say(ticket_id: u64, user_id: u64, message: &str) -> laravel::Result<()> {
    create!(TicketMessage {
        ticket_id,
        user_id,
        message,
    })
    .await?;
    update!(Ticket::query().filter(Ticket::id.eq(ticket_id)) { closed: false }).await?;
    Ok(())
}

pub async fn close(id: u64) -> laravel::Result<()> {
    update!(Ticket::query().filter(Ticket::id.eq(id)) { closed: true }).await?;
    Ok(())
}

/// The customer wants their commission paid out. The panel pays nobody by itself: support gets a
/// ticket with where to.
pub async fn withdraw(user_id: u64, method: &str, account: &str, address: Option<&str>) -> laravel::Result<Ticket> {
    if settings::get_bool("withdraw_close_enable", false).await? {
        return Err(laravel::abort_with(422, "برداشت کمیسیون موقتاً بسته است."));
    }
    if account.trim().is_empty() {
        return Err(laravel::abort_with(422, "شماره حساب یا کارت الزامی است."));
    }
    if !settings::withdraw_methods().await?.iter().any(|known| known == method) {
        return Err(laravel::abort_with(422, "این روش برداشت پشتیبانی نمی‌شود."));
    }
    let balance = auth_api::ensure_profile(user_id).await?.commission_balance;
    // The setting counts in hundreds, as in PHP: 100 there are 10,000 tomans.
    let least = settings::get_i64("commission_withdraw_limit", 100)
        .await?
        .saturating_mul(100);
    if balance < least {
        return Err(laravel::abort_with(
            422,
            format!("حداقل مبلغ برداشت کمیسیون {} تومان است.", money(least)),
        ));
    }
    let message = format!(
        "روش برداشت: {method}\nحساب: {}\nموجودی کمیسیون: {} تومان",
        account.trim(),
        money(balance),
    );
    open_for(
        user_id,
        "درخواست برداشت کمیسیون",
        2,
        checked_message(&message)?,
        address,
    )
    .await
}

// ── Who is told ────────────────────────────────────────────────────────────

/// The ticket is written by now: whatever goes wrong with the notice must not make the customer send
/// it again.
async fn tell_support(ticket: &Ticket, message: &str, goes_on: bool, address: Option<&str>) {
    let notice = TicketNotice {
        ticket: ticket.id,
        message: shortened(message, 3000),
        goes_on,
        address: address.map(ToOwned::to_owned),
    };
    if let Err(error) = notice.dispatch().await {
        tracing::warn!(target: "irboard::tickets", %error, ticket = ticket.id, "Support was not told about a ticket");
    }
}

/// What the administrators read on Telegram: who asks, what they have, and the question.
pub async fn notify_support(id: u64, message: &str, goes_on: bool, address: Option<&str>) -> laravel::Result<()> {
    if !settings::get_bool("telegram_bot_enable", false).await? {
        return Ok(());
    }
    let Some(ticket) = Ticket::find(id).await? else {
        return Ok(());
    };
    let user = ticket.user_id;
    let email = User::find(user)
        .await?
        .map_or_else(|| format!("#{user}"), |user| user.email);
    let profile = UserProfile::first_where(UserProfile::user_id.eq(user)).await?;
    let mut lines = vec![
        if goes_on {
            format!("📮 پاسخ کاربر در تیکت #{id}")
        } else {
            format!("📮 تیکت جدید #{id}")
        },
        LINE.to_owned(),
        format!("👤 کاربر: {email}"),
    ];
    if let Some(address) = address {
        lines.push(format!("🌐 نشانی: {address}"));
        if let Some(place) = place_of(address).await {
            lines.push(format!("📍 موقعیت: {place}"));
        }
    }
    match Subscription::first_where(Subscription::user_id.eq(user)).await? {
        Some(has) => {
            let plan = Plan::find(has.plan_id)
                .await?
                .map_or_else(|| "نامشخص".to_owned(), |plan| plan.name);
            lines.push(format!("📦 اشتراک: {plan}"));
            lines.push(format!(
                "📊 مصرف: {} از {}",
                size(has.used_bytes),
                size(has.quota_bytes)
            ));
            lines.push(format!(
                "🔼 آپلود: {} · 🔽 دانلود: {}",
                size(has.uploaded),
                size(has.used_bytes - has.uploaded)
            ));
            lines.push(if has.expires > 0 {
                format!("📅 انقضا: {}", calendar::date_time(has.expires))
            } else {
                "📅 انقضا: ندارد".to_owned()
            });
        }
        None => lines.push("📦 اشتراک: ندارد".to_owned()),
    }
    lines.push(format!(
        "💰 موجودی: {} تومان · کمیسیون: {} تومان",
        money(billing::balance(user).await?),
        money(profile.map_or(0, |profile| profile.commission_balance)),
    ));
    lines.push(LINE.to_owned());
    lines.push(format!(
        "⚡ اولویت: {}",
        match ticket.level {
            0 => "🟢 پایین",
            1 => "🟡 متوسط",
            _ => "🔴 بالا",
        }
    ));
    lines.push(format!("📋 موضوع: {}", ticket.subject));
    lines.push(LINE.to_owned());
    lines.push(format!("{message}\n\n(برای پاسخ، روی همین پیام ریپلای کنید)"));
    telegram::tell_admins_by_switch(&lines.join("\n")).await?;
    Ok(())
}

const LINE: &str = "———————————————";

fn size(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    let gigabytes = bytes / BYTES_PER_GB as f64;
    if gigabytes >= 1.0 {
        format!("{gigabytes:.2} GB")
    } else {
        format!("{:.2} MB", bytes / (1 << 20) as f64)
    }
}

/// City and country of an address, when somebody knows them within two seconds.
async fn place_of(address: &str) -> Option<String> {
    let public = match address.parse::<IpAddr>().ok()? {
        IpAddr::V4(v4) => !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()),
        IpAddr::V6(v6) => {
            !(v6.is_loopback() || v6.is_unspecified() || v6.is_unique_local() || v6.is_unicast_link_local())
        }
    };
    if !public {
        return None;
    }
    let known: Value = client::get(format!("http://ip-api.com/json/{address}?fields=status,city,country"))
        .timeout(2.seconds())
        .await
        .ok()?
        .json()
        .ok()?;
    if known["status"] != "success" {
        return None;
    }
    Some(format!("{}، {}", known["city"].as_str()?, known["country"].as_str()?))
}

async fn tell_customer(ticket: &Ticket, by: u64, message: &str) -> laravel::Result<()> {
    let Some(user) = User::find(ticket.user_id).await? else {
        return Ok(());
    };
    if cache::add(&format!("ticket_mail:{}", user.id), &1, 30.minutes()).await? {
        let app = settings::get_or("app_name", "Irboard").await?;
        auth_api::queue_plain_mail(
            &user.email,
            &format!("تیکت شما در {app} پاسخ داده شد"),
            &format!("موضوع: {}\r\nمتن پاسخ: {message}", ticket.subject),
            "notify",
        )
        .await?;
    }
    if by == user.id || !settings::get_bool("telegram_bot_enable", false).await? {
        return Ok(());
    }
    let chat = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .and_then(|profile| profile.telegram_id);
    if let Some(chat) = chat {
        telegram::tell(
            chat,
            &format!(
                "💬 پاسخ جدید به تیکت شما\n{LINE}\n🎫 تیکت #{}\n📋 موضوع: {}\n{LINE}\n{}\n\nبرای دیدن و ادامهٔ گفت‌وگو، در ربات وارد بخش پشتیبانی و تیکت‌های من شوید.",
                ticket.id,
                ticket.subject,
                shortened(message, 3500),
            ),
        )
        .await?;
    }
    Ok(())
}
