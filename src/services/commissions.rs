//! What inviters earn from the orders of those they invited.
//!
//! PHP Irboard's `OrderService::setInvite` and `CheckCommission`: an order says what it will earn
//! when it is placed, and pays it once it has stood for three days, so that an order that is
//! cancelled, refunded or given up for another plan earns nothing.

use crate::models::{CommissionLog, InviteCode, Order, OrderExtra, Posting, User, UserProfile};
use crate::services::{auth_api, codes, plan_credit, settings};
use laravel::{
    db,
    model::{create, update},
    time::ToSpan,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Make a code somebody can invite others with. An account has as many unused ones as the setting
/// `invite_gen_limit` allows.
pub async fn new_invitation(user_id: u64) -> laravel::Result<InviteCode> {
    let most = settings::get_i64("invite_gen_limit", 5).await?;
    let unused = InviteCode::query()
        .filter(InviteCode::user_id.eq(user_id) & InviteCode::status.eq(0_i32))
        .count()
        .await?;
    if unused as i64 >= most {
        return Err(laravel::abort_with(422, "به سقف تعداد کدهای دعوت رسیده‌اید."));
    }
    create!(InviteCode {
        user_id,
        code: codes::random(8),
        status: 0_i32,
        pv: 0_i64,
    })
    .await
}

/// What an order will earn.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Share {
    pub inviter: Option<i64>,
    pub amount: i64,
}

fn percent(amount: i64, percent: i64) -> i64 {
    ((amount as f64) * (percent as f64) / 100.0).round() as i64
}

/// An inviter's account, `None` when it has been deleted.
async fn account(id: i64) -> laravel::Result<Option<UserProfile>> {
    let id = id.max(0) as u64;
    if !User::query().filter(User::id.eq(id)).exists().await? {
        return Ok(None);
    }
    auth_api::ensure_profile(id).await.map(Some)
}

/// Who invited the buyer, and what an order with this much to pay earns them. What the wallet or
/// earlier orders pay for has earned its commission before.
pub async fn on(buyer: u64, due: i64) -> laravel::Result<Share> {
    let Some(inviter) = auth_api::ensure_profile(buyer).await?.invite_user_id else {
        return Ok(Share::default());
    };
    if due <= 0 {
        return Ok(Share::default());
    }
    let mut share = Share {
        inviter: Some(inviter),
        amount: 0,
    };
    let Some(profile) = account(inviter).await? else {
        return Ok(share);
    };
    let first_only = match profile.commission_type.unwrap_or(0) {
        1 => false,
        2 => true,
        _ => settings::get_bool("commission_first_time_enable", true).await?,
    };
    if first_only {
        let has_bought = Order::query()
            .filter(Order::user_id.eq(buyer) & Order::status.is_not_in(["pending", "cancelled"]))
            .exists()
            .await?;
        if has_bought {
            return Ok(share);
        }
    }
    let rate = match profile.commission_rate {
        Some(rate) => i64::from(rate),
        None => settings::get_i64("invite_commission", 10).await?,
    };
    share.amount = percent(due, rate.max(0));
    Ok(share)
}

/// Confirm the commissions of orders that have stood for three days, and pay what is confirmed.
pub async fn check() -> laravel::Result<Value> {
    let confirmed = if settings::get_bool("commission_auto_check_enable", true).await? {
        confirm().await?
    } else {
        0
    };
    let due = OrderExtra::query()
        .filter(OrderExtra::commission_status.eq(1_i32) & !OrderExtra::invite_user_id.is_null())
        .pluck(OrderExtra::order_id)
        .await?;
    let (mut settled, mut failed) = (0, 0);
    for order_id in due {
        match Box::pin(settle(order_id)).await {
            Ok(true) => settled += 1,
            Ok(false) => {}
            // One order that cannot be settled does not hold up the others.
            Err(error) => {
                failed += 1;
                tracing::error!(order_id, %error, "A commission could not be paid");
            }
        }
    }
    Ok(json!({ "confirmed": confirmed, "settled": settled, "failed": failed }))
}

async fn confirm() -> laravel::Result<usize> {
    let settled_before = laravel::now() - 72.hours();
    let candidates = OrderExtra::query()
        .join("orders", Order::id.eq(OrderExtra::order_id))
        .filter(OrderExtra::commission_status.eq(0_i32) & !OrderExtra::invite_user_id.is_null())
        .filter(Order::updated_at.le(settled_before));
    let mut ids = candidates
        .clone()
        .filter(Order::status.is_in(["paid", "completed"]))
        .pluck(OrderExtra::id)
        .await?;
    // An order that was given up for another plan was used, and the customer stayed; one whose
    // payment went back to the wallet was neither.
    let given_up = candidates
        .filter(Order::status.is_in(["discounted", "refunded"]))
        .get()
        .await?;
    if !given_up.is_empty() {
        let credited = credited_orders(given_up.iter().map(|extra| extra.order_id)).await?;
        ids.extend(
            given_up
                .iter()
                .filter(|extra| credited.contains(&extra.order_id))
                .map(|extra| extra.id),
        );
    }
    for some in ids.chunks(500) {
        update!(OrderExtra::query().filter(OrderExtra::id.is_in(some.iter().copied()) & OrderExtra::commission_status.eq(0_i32)) {
            commission_status: 1_i32,
        })
        .await?;
    }
    Ok(ids.len())
}

/// Which of these orders were taken off the price of a paid order of the same customer.
async fn credited_orders(orders: impl Iterator<Item = u64>) -> laravel::Result<HashSet<u64>> {
    let buyers: HashMap<u64, u64> = Order::query()
        .filter(Order::id.is_in(orders))
        .get()
        .await?
        .into_iter()
        .map(|order| (order.id, order.user_id))
        .collect();
    let changes = OrderExtra::query()
        .join("orders", Order::id.eq(OrderExtra::order_id))
        .filter(Order::user_id.is_in(buyers.values().copied().collect::<HashSet<_>>()))
        .filter(Order::status.is_in(["paid", "completed", "discounted", "refunded"]))
        .filter(!OrderExtra::surplus_order_ids.is_null())
        .get()
        .await?;
    Ok(changes
        .iter()
        .flat_map(plan_credit::order_ids)
        .filter(|id| buyers.contains_key(id))
        .collect())
}

/// Pay a confirmed commission: all of it to the inviter, or to three levels of inviters the shares
/// the panel sets.
async fn settle(order_id: u64) -> laravel::Result<bool> {
    let shares = if settings::get_bool("commission_distribution_enable", false).await? {
        vec![
            settings::get_i64("commission_distribution_l1", 0).await?,
            settings::get_i64("commission_distribution_l2", 0).await?,
            settings::get_i64("commission_distribution_l3", 0).await?,
        ]
    } else {
        vec![100]
    };
    let to_wallet = settings::get_bool("withdraw_close_enable", false).await?;
    db::transaction(async |_| {
        let mut extra = OrderExtra::query()
            .filter(OrderExtra::order_id.eq(order_id))
            .first_or_fail()
            .await?;
        if extra.commission_status != 1 {
            return Ok(false);
        }
        let order = Order::find_or_fail(order_id).await?;
        let mut paid = 0;
        let mut inviter = extra.invite_user_id;
        for (level, share) in shares.iter().enumerate() {
            let Some(mut profile) = (match inviter {
                Some(id) => account(id).await?,
                None => None,
            }) else {
                break;
            };
            let amount = percent(extra.commission_balance, (*share).max(0));
            if amount <= 0 {
                continue;
            }
            if to_wallet {
                create!(Posting {
                    user_id: profile.user_id,
                    amount,
                    reference: &format!("commission:{order_id}:{}", level + 1),
                })
                .await?;
            } else {
                let balance = profile.commission_balance + amount;
                update!(profile {
                    commission_balance: balance,
                })
                .await?;
            }
            create!(CommissionLog {
                invite_user_id: profile.user_id,
                user_id: order.user_id,
                trade_no: &extra.trade_no,
                order_amount: order.amount,
                get_amount: amount,
                level: level as i32 + 1,
            })
            .await?;
            paid += amount;
            inviter = profile.invite_user_id;
        }
        update!(extra {
            commission_status: 2_i32,
            actual_commission_balance: Some(paid),
        })
        .await?;
        Ok(true)
    })
    .await
}

/// An inviter's earnings as the app shows them: how many they invited, what they have earned, what
/// still waits to be confirmed, their rate, and what they can withdraw.
pub async fn summary(user_id: u64) -> laravel::Result<[i64; 5]> {
    let profile = auth_api::ensure_profile(user_id).await?;
    let invited = UserProfile::query()
        .filter(UserProfile::invite_user_id.eq(Some(user_id as i64)))
        .count()
        .await?;
    let earned = CommissionLog::query()
        .filter(CommissionLog::invite_user_id.eq(user_id))
        .sum(CommissionLog::get_amount)
        .await?
        .unwrap_or(0);
    let mut waiting = OrderExtra::query()
        .join("orders", Order::id.eq(OrderExtra::order_id))
        .filter(Order::status.is_in(["paid", "completed"]))
        .filter(OrderExtra::commission_status.eq(0_i32) & OrderExtra::invite_user_id.eq(Some(user_id as i64)))
        .sum(OrderExtra::commission_balance)
        .await?
        .unwrap_or(0);
    if settings::get_bool("commission_distribution_enable", false).await? {
        waiting = percent(waiting, settings::get_i64("commission_distribution_l1", 0).await?);
    }
    let rate = match profile.commission_rate {
        Some(rate) => i64::from(rate),
        None => settings::get_i64("invite_commission", 10).await?,
    };
    Ok([invited as i64, earned, waiting, rate, profile.commission_balance])
}

pub async fn transfer_to_wallet(user_id: u64, amount: i64) -> laravel::Result<()> {
    if amount <= 0 {
        return Err(laravel::abort_with(422, "مبلغ انتقال معتبر نیست."));
    }
    db::transaction(async |_| {
        let mut profile = auth_api::ensure_profile(user_id).await?;
        if profile.commission_balance < amount {
            return Err(laravel::abort_with(422, "موجودی کمیسیون کافی نیست."));
        }
        let left = profile.commission_balance - amount;
        update!(profile {
            commission_balance: left,
        })
        .await?;
        create!(Posting {
            user_id,
            amount,
            reference: &format!("commission_transfer:{user_id}:{}", Uuid::new_v4().simple()),
        })
        .await?;
        Ok(())
    })
    .await
}
