//! Points for what customers bought before the loyalty club was switched on.
//!
//! PHP Irboard's `LoyaltyHistoryService`: an account's purchases are replayed in the order they
//! happened to find its runs. Everything is credited once, so the command may be run again.

use crate::models::{LoyaltyLog, Order, OrderExtra, PlanExtra, ReservedPlan, UserProfile};
use crate::services::{
    auth_api, commerce,
    delivery::{PACKAGE_PERIOD, Package},
    loyalty::{self, Rules},
    payments::money,
    plan_credit,
};
use laravel::{db, model::update};
use std::collections::{HashMap, HashSet};

struct Row {
    reason: &'static str,
    points: i64,
    detail: String,
    order_id: Option<u64>,
}

/// What an account's earlier purchases are worth.
#[derive(Default)]
pub struct Earlier {
    pub orders: usize,
    pub points: i64,
    pub bonuses: usize,
    pub bonus: i64,
    pub notified: bool,
    rows: Vec<Row>,
    streak: Option<(i32, u64)>,
}

impl Earlier {
    pub fn total(&self) -> i64 {
        self.points + self.bonus
    }

    /// Whether there is anything to credit. An account that gave back as much as it paid gets
    /// nothing, and loses nothing.
    pub fn counts(&self) -> bool {
        !self.rows.is_empty() && self.total() > 0
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn notice(&self) -> Vec<String> {
        if self.points <= 0 {
            return vec![format!(
                "🎁 بابت سابقهٔ خریدهای شما {} امتیاز وفاداری به حسابتان اضافه شد.",
                money(self.total())
            )];
        }
        let mut lines = vec![format!(
            "🎁 بابت {} خرید قبلی شما {} امتیاز وفاداری به حسابتان اضافه شد.",
            self.orders,
            money(self.points)
        )];
        if self.bonus > 0 {
            lines.push(format!("🔥 جایزهٔ خریدهای پشت‌سرهم: {} امتیاز دیگر.", money(self.bonus)));
        }
        lines
    }
}

/// Which plans add a renewal to the days still left.
pub async fn carrying_plans() -> laravel::Result<HashSet<u64>> {
    Ok(PlanExtra::query()
        .filter(PlanExtra::carry_over_days.eq(true))
        .pluck(PlanExtra::plan_id)
        .await?
        .into_iter()
        .collect())
}

type Purchase = (Order, OrderExtra);

/// The orders of an account that were opened, oldest first. An order with status 4 was either opened
/// and later given up for another plan, or paid late into the wallet; only the first is a purchase.
async fn purchases(user_id: u64) -> laravel::Result<Vec<Purchase>> {
    let orders = Order::query()
        .filter(Order::user_id.eq(user_id))
        .filter(Order::status.is_in(["paid", "completed", "discounted", "refunded"]))
        .order_by(Order::id.asc())
        .get()
        .await?;
    let mut extras: HashMap<u64, OrderExtra> = OrderExtra::query()
        .filter(OrderExtra::order_id.is_in(orders.iter().map(|order| order.id)))
        .get()
        .await?
        .into_iter()
        .map(|extra| (extra.order_id, extra))
        .collect();
    let given_up: HashSet<u64> = extras.values().flat_map(plan_credit::order_ids).collect();
    Ok(orders
        .into_iter()
        .filter(|order| loyalty::opened(order) || given_up.contains(&order.id))
        .filter_map(|order| extras.remove(&order.id).map(|extra| (order, extra)))
        .collect())
}

/// What an account would be credited now.
pub async fn of(profile: &UserProfile, rules: &Rules, carrying: &HashSet<u64>) -> laravel::Result<Earlier> {
    let user_id = profile.user_id;
    let purchases = purchases(user_id).await?;
    if purchases.is_empty() {
        return Ok(Earlier::default());
    }
    let queue: HashMap<u64, ReservedPlan> = ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user_id))
        .get()
        .await?
        .into_iter()
        .filter_map(|item| Some((item.order_id? as u64, item)))
        .collect();
    let (mut logged, mut bonused) = (HashSet::new(), HashSet::new());
    // The first order the club counted itself.
    let mut live = u64::MAX;
    for row in LoyaltyLog::query()
        .filter(LoyaltyLog::user_id.eq(user_id))
        .get()
        .await?
    {
        if let Some(order_id) = row.order_id {
            logged.insert(order_id as u64);
            if row.reason == "order" {
                live = live.min(order_id as u64);
            }
        }
        if row.reason == "streak" {
            // "TRADE_NO #n"
            let trade_no = row.reference.split(" #").next().unwrap_or_default();
            bonused.insert(trade_no.to_owned());
        }
    }
    // An order paid with points, opened or not: the club was there by then.
    let paid_with_points = OrderExtra::query()
        .join("orders", Order::id.eq(OrderExtra::order_id))
        .filter(Order::user_id.eq(user_id) & OrderExtra::loyalty_points.gt(0_i64))
        .min(OrderExtra::order_id)
        .await?;
    live = live.min(paid_with_points.unwrap_or(u64::MAX));

    let mut run = replay(
        purchases.iter().filter(|(order, _)| order.id < live),
        &queue,
        rules,
        carrying,
    )?;
    let counted = profile.loyalty_streak_order.max(0) as u64;
    if counted > 0 && counted != run.last && counted < live {
        // The club has counted an order without awarding it points, one worth less than a point.
        // Only what came before it is replayed.
        run = replay(
            purchases.iter().filter(|(order, _)| order.id < counted),
            &queue,
            rules,
            carrying,
        )?;
    }

    let mut earlier = Earlier::default();
    for (order, extra) in &purchases {
        let points = rules.points_for(order, extra);
        if points != 0 && !logged.contains(&order.id) {
            earlier.orders += 1;
            earlier.points += points;
            earlier.rows.push(Row {
                reason: "history",
                points,
                detail: extra.trade_no.clone(),
                order_id: Some(order.id),
            });
        }
        if let Some((n, bonus)) = run.bonuses.get(&order.id)
            && !bonused.contains(&extra.trade_no)
        {
            earlier.bonuses += 1;
            earlier.bonus += bonus;
            earlier.rows.push(Row {
                reason: "streak",
                points: *bonus,
                detail: format!("{} #{n}", extra.trade_no),
                order_id: None,
            });
        }
    }
    // The replayed run goes on when the club has not counted anything yet.
    earlier.streak = (run.last > counted).then_some((run.count, run.last));
    Ok(earlier)
}

/// Credit an account's earlier purchases, once.
pub async fn credit(user_id: u64, rules: &Rules, carrying: &HashSet<u64>, notify: bool) -> laravel::Result<Earlier> {
    Box::pin(db::transaction(async |_| {
        let mut profile = auth_api::ensure_profile(user_id).await?;
        let mut earlier = of(&profile, rules, carrying).await?;
        if earlier.counts() {
            for row in &earlier.rows {
                loyalty::change(&mut profile, row.points, row.reason, &row.detail, row.order_id).await?;
            }
        } else {
            earlier.rows.clear();
        }
        if let Some((count, last)) = earlier.streak {
            update!(profile {
                loyalty_streak: count,
                loyalty_streak_order: last as i64,
            })
            .await?;
        }
        earlier.notified = notify && !earlier.rows.is_empty() && !profile.banned && profile.telegram_id.is_some();
        if earlier.notified {
            loyalty::notify(&profile, earlier.notice()).await?;
        }
        Ok(earlier)
    }))
    .await
}

#[derive(Default)]
struct Run {
    count: i32,
    /// The last order counted, 0 when there was none.
    last: u64,
    bonuses: HashMap<u64, (i32, i64)>,
}

/// Go through an account's purchases as they happened, with the plan each one gave.
fn replay<'a>(
    purchases: impl Iterator<Item = &'a Purchase>,
    queue: &HashMap<u64, ReservedPlan>,
    rules: &Rules,
    carrying: &HashSet<u64>,
) -> laravel::Result<Run> {
    struct Event<'a> {
        at: i64,
        bought: bool,
        purchase: &'a Purchase,
        queued: bool,
    }
    let mut events = Vec::new();
    for purchase in purchases {
        let (order, extra) = purchase;
        let item = queue.get(&order.id);
        events.push(Event {
            at: extra.paid_at.unwrap_or_else(|| order.created_at.as_second()),
            bought: true,
            purchase,
            queued: item.is_some(),
        });
        // A queued plan takes effect when it begins; one that still waits, or was cancelled, not yet.
        if let Some(at) = item.filter(|item| item.status == 1).and_then(|item| item.activated_at) {
            events.push(Event {
                at,
                bought: false,
                purchase,
                queued: false,
            });
        }
    }
    // In the same second a plan begins first.
    events.sort_by_key(|event| (event.at, event.bought, event.purchase.0.id));

    let mut run = Run::default();
    let mut plan: Option<i64> = None;
    for event in events {
        let (order, extra) = event.purchase;
        if event.bought && loyalty::counts_for_streak(order, extra) {
            run.count = if loyalty::continues(plan, order.created_at.as_second()) {
                run.count + 1
            } else {
                1
            };
            let bonus = rules.streak_bonus(run.count);
            if bonus > 0 {
                run.bonuses.insert(order.id, (run.count, bonus));
            }
            run.last = run.last.max(order.id);
        }
        if !event.queued {
            plan = effect(order, extra, event.at, plan, !event.bought, carrying)?;
        }
    }
    Ok(run)
}

/// When the plan ends that an account has after an order took effect; 0 is never.
fn effect(
    order: &Order,
    extra: &OrderExtra,
    at: i64,
    plan: Option<i64>,
    from_queue: bool,
    carrying: &HashSet<u64>,
) -> laravel::Result<Option<i64>> {
    if extra.is_gift || extra.order_type == 9 {
        return Ok(plan);
    }
    match extra.period.as_str() {
        PACKAGE_PERIOD => Ok(match Package::of(extra) {
            Some(package) => Some(at + package.duration_days * 86_400),
            None => plan,
        }),
        "onetime_price" => Ok(Some(0)),
        period => {
            let Some(months) = commerce::period_months(period) else {
                return Ok(plan);
            };
            let fresh =
                from_queue || extra.order_type == 3 || (extra.order_type == 2 && !carrying.contains(&order.plan_id));
            let from = if fresh { at } else { plan.unwrap_or(0).max(at) };
            commerce::add_persian_months(from, months).map(Some)
        }
    }
}
