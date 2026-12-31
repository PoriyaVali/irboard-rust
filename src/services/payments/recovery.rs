//! Payments whose customer did not come back from the bank: the browser was closed, the line
//! dropped, or the panel was down. Every few minutes Zibal is asked what became of each open link
//! ([`check_pending`]); a payment it confirms settles its order, however late.
//!
//! What Zibal does not say is never taken for a payment: a question it left without an answer, or a
//! status nobody knows, leaves the order alone and tells the admins once.

use super::{is_zibal, money, proxy, zibal};
use crate::models::{CardPayment, Order, OrderExtra, Payment, PaymentTrack, Posting, User};
use crate::services::{commerce, platform};
use laravel::{
    cache::LockTimeout,
    db,
    model::{create, update},
    time::{Timestamp, ToSpan},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LAST_RUN_CACHE: &str = "payment_recovery_last_run";
const LAST_SUCCESS_CACHE: &str = "payment_recovery_last_success";
/// Links of one order that are asked about in one run, the newest first.
const LINKS_PER_ORDER: usize = 10;

/// How far a run goes. Times are in minutes unless the name says otherwise.
#[derive(Clone, Copy, Debug)]
pub struct Recovery {
    /// Look at cancelled orders as well: the customer may have paid after cancelling.
    pub cancelled: bool,
    /// Orders older than this many hours are left alone.
    pub hours: i64,
    /// A link asked about more recently than this is skipped.
    pub check_interval: i64,
    /// A pending order whose link was never used is cancelled at this age.
    pub expire_after: i64,
    /// A payment Zibal has settled but will not confirm goes to the wallet at this age.
    pub refund_after: i64,
    /// Unanswered questions about one link before the admins are told.
    pub max_inquiry_fails: i32,
    /// A link nobody paid through is given up at this age.
    pub give_up_after: i64,
}

impl Default for Recovery {
    /// The run of every five minutes.
    fn default() -> Self {
        Self {
            cancelled: false,
            hours: 6,
            check_interval: 5,
            expire_after: 30,
            refund_after: 30,
            max_inquiry_fails: 3,
            give_up_after: 120,
        }
    }
}

impl Recovery {
    /// The hourly run, which also looks at cancelled orders and further back.
    pub fn with_cancelled() -> Self {
        Self {
            cancelled: true,
            hours: 48,
            refund_after: 0,
            max_inquiry_fails: 5,
            ..Self::default()
        }
    }
}

#[derive(Default)]
struct Stats {
    checked: usize,
    verified: usize,
    refunded: usize,
    expired: usize,
    cancelled: usize,
    failed: usize,
    skipped: usize,
}

impl Stats {
    fn json(&self) -> Value {
        json!({
            "checked": self.checked,
            "verified": self.verified,
            "settled": self.verified,
            "refunded": self.refunded,
            "expired": self.expired,
            "cancelled": self.cancelled,
            "failed": self.failed,
            "skipped": self.skipped,
        })
    }
}

/// What a link turned out to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    /// Its payment settled the order.
    Settled,
    /// Its payment went to the customer's wallet.
    Refunded,
    /// Nobody paid through it, and it may still be used.
    Unpaid,
    /// Nobody paid through it, and nobody will.
    Dead,
    /// Not known; the order must wait.
    Unknown,
}

pub async fn check_pending(recovery: Recovery) -> laravel::Result<Value> {
    let lock = laravel::cache::lock("payment_check_pending", 600.seconds())?;
    let run = || Box::pin(run(&recovery));
    // The look at cancelled orders starts together with a run of the five-minute one and has to
    // wait for it: giving up instead would leave a customer whose payment arrived after the order
    // was cancelled with neither the plan nor the money.
    let stats = if recovery.cancelled {
        match lock.block(300.seconds()).get(run).await {
            Ok(stats) => Some(stats),
            Err(error) if error.is::<LockTimeout>() => None,
            Err(error) => return Err(error),
        }
    } else {
        lock.get(run).await?
    };
    Ok(match stats {
        Some(stats) => stats.json(),
        None => {
            tracing::warn!(target: "irboard::payment", "payment recovery skipped: another run is still at work");
            Stats::default().json()
        }
    })
}

async fn run(recovery: &Recovery) -> laravel::Result<Stats> {
    let now = laravel::now().timestamp().as_second();
    let _ = laravel::cache::put(LAST_RUN_CACHE, &now, 1.hours()).await;
    let since = Timestamp::from_second(now - recovery.hours * 3600).map_err(|_| laravel::abort(500))?;
    let mut links: BTreeMap<u64, Vec<PaymentTrack>> = BTreeMap::new();
    for track in PaymentTrack::query()
        .filter(PaymentTrack::is_used.eq(false) & PaymentTrack::created_at.ge(since))
        .order_by(PaymentTrack::id.desc())
        .get()
        .await?
    {
        links.entry(track.order_id as u64).or_default().push(track);
    }

    let mut stats = Stats::default();
    // The newest orders first: theirs are the customers still waiting at the screen.
    for (order_id, links) in links.into_iter().rev() {
        let Some(order) = Order::find(order_id).await? else {
            continue;
        };
        let open = order.status == "pending" || (recovery.cancelled && order.status == "cancelled");
        if !open || order.created_at < since {
            continue;
        }
        stats.checked += 1;
        if let Err(error) = look_at(recovery, &order, links, now, &mut stats).await {
            stats.failed += 1;
            tracing::error!(target: "irboard::payment", order_id, error = %error, "payment recovery error");
        }
    }
    if stats.failed > 0 || stats.refunded > 0 {
        tracing::warn!(target: "irboard::payment", stats = %stats.json(), "payment recovery left work behind");
    }
    let _ = laravel::cache::put(LAST_SUCCESS_CACHE, &laravel::now().timestamp().as_second(), 1.hours()).await;
    Ok(stats)
}

async fn look_at(
    recovery: &Recovery,
    order: &Order,
    links: Vec<PaymentTrack>,
    now: i64,
    stats: &mut Stats,
) -> laravel::Result<()> {
    let Some(extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? else {
        return Ok(());
    };
    // A run may start a few seconds early; that is not "too soon".
    let due = now - recovery.check_interval * 60 + 30;
    if links
        .iter()
        .any(|link| link.last_checked_at.is_some_and(|checked| checked > due))
    {
        stats.skipped += 1;
        return Ok(());
    }
    let age = (now - order.created_at.as_second()) / 60;
    let more = links.len() > LINKS_PER_ORDER;
    let mut seen = Vec::with_capacity(links.len());
    for mut link in links.into_iter().take(LINKS_PER_ORDER) {
        let found = ask(recovery, order, &extra, &mut link, age, now).await?;
        if matches!(found, Link::Settled | Link::Refunded) {
            if found == Link::Settled {
                stats.verified += 1;
            } else {
                stats.refunded += 1;
            }
            return Ok(());
        }
        seen.push(found);
    }
    // An order is given up only when none of its links can still turn out to be paid.
    if order.status != "pending" || more || seen.contains(&Link::Unknown) {
        stats.skipped += 1;
        return Ok(());
    }
    let dead = seen.iter().all(|link| *link == Link::Dead);
    if !dead && age < recovery.expire_after {
        stats.skipped += 1;
        return Ok(());
    }
    if commerce::cancel_order_by_id(order.user_id, order.id, true)
        .await
        .is_err()
    {
        // Paid, cancelled, or waiting for an admin's word on a card transfer meanwhile.
        stats.skipped += 1;
        return Ok(());
    }
    spend_links(&extra.trade_no, "expired").await?;
    if dead {
        stats.cancelled += 1;
    } else {
        stats.expired += 1;
    }
    tracing::info!(target: "irboard::payment", trade_no = extra.trade_no, age, "unpaid order cancelled");
    Ok(())
}

async fn ask(
    recovery: &Recovery,
    order: &Order,
    extra: &OrderExtra,
    link: &mut PaymentTrack,
    age: i64,
    now: i64,
) -> laravel::Result<Link> {
    let Some(payment) = zibal::method_of(Some(link), extra, None).await? else {
        alert_once(
            &format!("config_{}", order.id),
            "🚨 پرداخت بررسی نشد",
            order,
            extra,
            &link.track_id,
            "درگاه زیبالی برای پرسیدن وضعیت این پرداخت تنظیم نشده است.",
        )
        .await?;
        return Ok(Link::Unknown);
    };
    let Some(inquiry) = zibal::inquiry(&payment, &link.track_id).await? else {
        // No answer says nothing about whether the customer paid.
        let fails = link.inquiry_fails + 1;
        update!(link {
            inquiry_fails: fails,
            last_checked_at: Some(now),
        })
        .await?;
        if fails >= recovery.max_inquiry_fails && age >= recovery.refund_after {
            alert_once(
                &format!("inquiry_failed_{}", order.id),
                "⚠️ زیبال درباره‌ی یک پرداخت جواب نمی‌دهد",
                order,
                extra,
                &link.track_id,
                "وضعیت پرداخت معلوم نیست و چیزی به کیف پول اضافه نشد؛ بررسی ادامه دارد.",
            )
            .await?;
        }
        return Ok(Link::Unknown);
    };
    update!(link {
        inquiry_fails: 0_i32,
        last_checked_at: Some(now),
    })
    .await?;

    match inquiry.status {
        Some(status @ (1 | 2)) => paid(recovery, order, extra, &payment, link, status, age).await,
        // Waiting for the customer.
        Some(0) => Ok(Link::Unpaid),
        // Never opened, cancelled at the bank, refused by it, or returned to the payer.
        Some(-1 | 3..=12 | 15 | 16 | 18) => {
            if age < recovery.give_up_after {
                return Ok(Link::Unknown);
            }
            update!(link {
                is_used: true,
                used_at: Some(now),
                status: "expired",
            })
            .await?;
            Ok(Link::Dead)
        }
        status => {
            // A status nobody understands is no evidence of a payment.
            if age >= recovery.refund_after {
                let status = status.map_or_else(|| "—".to_owned(), |status| status.to_string());
                alert_once(
                    &format!("unknown_status_{}_{status}", order.id),
                    "⚠️ وضعیت ناشناخته از زیبال",
                    order,
                    extra,
                    &link.track_id,
                    &format!("وضعیت {status} شناخته نشد؛ چیزی به کیف پول اضافه نشد. دستی بررسی کنید."),
                )
                .await?;
            }
            Ok(Link::Unknown)
        }
    }
}

/// Zibal says the customer paid: 2 when it still waits for us to accept the money, 1 when that has
/// been done.
async fn paid(
    recovery: &Recovery,
    order: &Order,
    extra: &OrderExtra,
    payment: &Payment,
    link: &PaymentTrack,
    status: i64,
    age: i64,
) -> laravel::Result<Link> {
    let settled = super::exclusively(&extra.trade_no, || async {
        // The bank's return may have come in meanwhile.
        let order = Order::find_or_fail(order.id).await?;
        let extra = OrderExtra::find_or_fail(extra.id).await?;
        let Some(confirmed) = zibal::verify(&order, &extra, payment, &link.track_id, Some(link)).await? else {
            return Ok(None);
        };
        zibal::record(&order, &extra, &link.track_id, &confirmed).await?;
        Ok(Some(()))
    })
    .await?;
    match settled {
        Some(Some(())) => {
            tracing::info!(target: "irboard::payment", trade_no = extra.trade_no, track_id = link.track_id,
                "payment recovered");
            return Ok(Link::Settled);
        }
        // Somebody else is at work on this order's payment right now.
        None => return Ok(Link::Unknown),
        Some(None) => {}
    }
    if age < recovery.refund_after {
        return Ok(Link::Unknown);
    }
    if status == 2 {
        // Not accepted by us, so the bank gives the money back to the payer; crediting the wallet
        // as well would pay them twice.
        alert_once(
            &format!("verify_unverified_{}", order.id),
            "⚠️ پرداختی که زیبال تأیید نمی‌کند",
            order,
            extra,
            &link.track_id,
            "پول هنوز برداشته نشده است؛ اگر تأیید نشود بانک آن را برمی‌گرداند. چیزی به کیف پول اضافه نشد.",
        )
        .await?;
        return Ok(Link::Unknown);
    }
    // The money is ours, but it does not match the order as it is now.
    if refund_to_wallet(order.id, &extra.trade_no, &link.track_id).await? {
        alert_once(
            &format!("refunded_{}", order.id),
            "⚠️ پرداخت به کیف پول رفت",
            order,
            extra,
            &link.track_id,
            "پرداخت نزد زیبال موفق است ولی برای این سفارش تأیید نشد؛ مبلغ سفارش به کیف پول کاربر اضافه شد.",
        )
        .await?;
        return Ok(Link::Refunded);
    }
    Ok(Link::Unknown)
}

/// Put a payment that cannot open its order into the customer's wallet, once.
async fn refund_to_wallet(order_id: u64, trade_no: &str, track_id: &str) -> laravel::Result<bool> {
    Box::pin(db::transaction(async |_| {
        let mut order = Order::find_or_fail(order_id).await?;
        if order.status == "pending" {
            // Gives back what the order had taken: wallet part, points, coupon, stock.
            commerce::cancel_order_by_id(order.user_id, order.id, true).await?;
            order = Order::find_or_fail(order_id).await?;
        }
        let credit = order.status == "cancelled";
        if credit {
            if order.amount > 0 {
                create!(Posting {
                    user_id: order.user_id,
                    amount: order.amount,
                    reference: &format!("late_payment:{}", order.id),
                })
                .await?;
            }
            update!(order { status: "refunded" }).await?;
            if let Some(mut extra) = OrderExtra::first_where(OrderExtra::order_id.eq(order.id)).await? {
                update!(extra {
                    paid_at: Some(laravel::now().timestamp().as_second()),
                    callback_no: Some(track_id.to_owned()),
                })
                .await?;
            }
        }
        spend_links(trade_no, "refunded").await?;
        Ok(credit)
    }))
    .await
}

/// No link of an order that is done with is asked about, or accepted, again.
async fn spend_links(trade_no: &str, status: &str) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    update!(PaymentTrack::query()
    .filter(PaymentTrack::trade_no.eq(trade_no) & PaymentTrack::is_used.eq(false)) {
        is_used: true,
        used_at: Some(now),
        status,
    })
    .await?;
    zibal::forget_track(trade_no).await;
    Ok(())
}

/// Tell the admins once, not on every run.
async fn alert_once(
    key: &str,
    title: &str,
    order: &Order,
    extra: &OrderExtra,
    track_id: &str,
    detail: &str,
) -> laravel::Result<()> {
    if !laravel::cache::add(&format!("recovery_alert_{key}"), 1, 3.days()).await? {
        return Ok(());
    }
    tracing::warn!(target: "irboard::payment", trade_no = extra.trade_no, track_id, title, detail, "payment needs a look");
    let email = User::find(order.user_id)
        .await?
        .map(|user| user.email)
        .unwrap_or_default();
    let minutes = (laravel::now().timestamp().as_second() - order.created_at.as_second()) / 60;
    let text = format!(
        "{title}\n———————————————\nشماره سفارش: {}\nشناسه پیگیری: {track_id}\nایمیل کاربر: {email}\nمبلغ: {} تومان\nعمر سفارش: {minutes} دقیقه\n———————————————\n{detail}",
        extra.trade_no,
        money(order.amount),
    );
    let _ = platform::notify_admins_telegram(&text).await;
    Ok(())
}

/// Links nobody paid through in `hours` are not asked about any more.
pub async fn expire_old_tracks(hours: i64) -> laravel::Result<u64> {
    let now = laravel::now().timestamp().as_second();
    let before = Timestamp::from_second(now - hours.max(24) * 3600).map_err(|_| laravel::abort(500))?;
    update!(PaymentTrack::query()
    .filter(PaymentTrack::is_used.eq(false) & PaymentTrack::created_at.lt(before)) {
        is_used: true,
        used_at: Some(now),
        status: "expired",
    })
    .await
}

/// Forget the links that are done with. They are what tells a receipt shown twice from a new one, so
/// they are kept for as long as anyone might show it again.
pub async fn clean_up_tracks(hours: i64) -> laravel::Result<u64> {
    let now = laravel::now().timestamp().as_second();
    let before = Timestamp::from_second(now - hours.max(72) * 3600).map_err(|_| laravel::abort(500))?;
    PaymentTrack::query()
        .filter(PaymentTrack::is_used.eq(true) & PaymentTrack::created_at.lt(before))
        .delete()
        .await
}

/// The state of payments from what the panel knows itself, for the admin page.
pub async fn local_health() -> laravel::Result<Value> {
    let proxy = laravel::cache::get::<String>(proxy::HEALTH_CACHE)
        .await
        .ok()
        .flatten()
        .and_then(|report| serde_json::from_str::<Value>(&report).ok())
        .unwrap_or_else(|| json!({ "state": "unknown" }));
    health(proxy).await
}

/// The same with a fresh look at the payment proxy.
pub async fn health_check() -> laravel::Result<Value> {
    health(proxy::check().await?).await
}

async fn health(proxy: Value) -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let gateways: Vec<Payment> = Payment::query().filter(Payment::enable.eq(true)).get().await?;
    let links: Vec<PaymentTrack> = PaymentTrack::query()
        .filter(PaymentTrack::is_used.eq(false))
        .get()
        .await?;
    let stale = links
        .iter()
        .filter(|link| now - link.created_at.as_second() > 1800)
        .count();
    let cards = CardPayment::query()
        .filter(CardPayment::status.eq("claimed"))
        .get()
        .await?
        .len();
    let last_run = laravel::cache::get::<i64>(LAST_RUN_CACHE).await.ok().flatten();
    let last_success = laravel::cache::get::<i64>(LAST_SUCCESS_CACHE).await.ok().flatten();
    // Only a panel that sells through Zibal needs the recovery to run.
    let needed = gateways.iter().any(is_zibal) && !links.is_empty();
    let recovering = !needed || last_run.is_some_and(|at| now - at <= 900);
    let state = proxy.get("state").and_then(Value::as_str).unwrap_or("unknown");
    let healthy = state != "down" && stale == 0 && recovering;
    Ok(json!({
        "enabled_gateways": gateways.len(),
        "proxy": proxy,
        "pending_tracks": links.len(),
        "stale_tracks": stale,
        "pending_cards": cards,
        "pending_card_claims": cards,
        "recovery_last_run": last_run,
        "recovery_last_success": last_success,
        "recovering": recovering,
        "healthy": healthy,
    }))
}
