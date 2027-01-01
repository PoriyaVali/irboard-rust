//! Groups of nodes that a customer adds to their plan and pays by the gigabyte, with the rules of
//! PHP Irboard's `AddonController`. What the traffic costs is taken where nodes report it.

use crate::models::{ServerGroup, Subscription, UserGroup, UserGroupUsage};
use crate::services::{billing, payments::money};
use laravel::{
    db,
    model::{create, update},
};
use serde_json::{Value, json};
use std::collections::HashMap;

const NO_PLAN: &str = "برای فعال‌سازی این افزودنی، ابتدا باید یک پلن پایه داشته باشید.";

/// A group is on sale when the administrator has switched that on and given it a price.
fn on_sale(group: &ServerGroup) -> bool {
    group.addon_enabled && group.price_per_gb > 0
}

/// What a wallet must hold before a group works: the price of one gigabyte.
fn smallest_balance(group: &ServerGroup) -> i64 {
    group.price_per_gb
}

/// A grant that has run out is a leftover of an earlier plan, not access.
fn is_live(grant: &UserGroup, now: i64) -> bool {
    grant.expired_at.is_none_or(|expires| expires > now)
}

/// Every group on sale with everything the app needs to know about it for this customer: whether it
/// is on, whether it can be switched on, and if not, why not.
pub async fn list(user_id: u64) -> laravel::Result<Value> {
    let now = laravel::now().timestamp().as_second();
    let balance = billing::balance(user_id).await?;
    // Access by the gigabyte comes on top of a plan. Without one there is no traffic to use it with.
    let has_plan = Subscription::query()
        .filter(Subscription::user_id.eq(user_id))
        .exists()
        .await?;
    let grants: HashMap<u64, UserGroup> = UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id))
        .get()
        .await?
        .into_iter()
        .map(|grant| (grant.group_id, grant))
        .collect();
    let items: Vec<Value> = ServerGroup::query()
        .order_by(ServerGroup::id.asc())
        .get()
        .await?
        .iter()
        .filter(|group| on_sale(group))
        .map(|group| {
            let live = grants.get(&group.id).filter(|grant| is_live(grant, now));
            let bought = live.filter(|grant| grant.is_paid);
            let granted = live.is_some_and(|grant| !grant.is_paid);
            let needed = smallest_balance(group);
            let reason = if bought.is_some() {
                None
            } else if granted {
                Some("این دسترسی برای حساب شما رایگان فعال شده است.".to_owned())
            } else if !has_plan {
                Some(NO_PLAN.to_owned())
            } else if balance < needed {
                Some(format!(
                    "حداقل {} تومان موجودی لازم است (موجودی شما: {}).",
                    money(needed),
                    money(balance)
                ))
            } else {
                None
            };
            json!({
                "group_id": group.id,
                "name": group.name,
                "price_per_gb": group.price_per_gb,
                "note": group.addon_note,
                "min_balance": needed,
                "active": bought.is_some(),
                "granted": granted,
                "balance_gb": balance.div_euclid(group.price_per_gb),
                "expired_at": bought.and_then(|grant| grant.expired_at),
                "can_enable": bought.is_none() && reason.is_none(),
                "reason": reason,
            })
        })
        .collect();
    Ok(json!({ "balance": balance, "has_plan": has_plan, "items": items }))
}

/// Switch a group on for a customer, for as long as their plan lasts.
pub async fn enable(user_id: u64, group_id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        let group = ServerGroup::find(group_id)
            .await?
            .filter(on_sale)
            .ok_or_else(|| laravel::abort_with(422, "این افزودنی برای فروش فعال نیست"))?;
        let plan = Subscription::first_where(Subscription::user_id.eq(user_id))
            .await?
            .ok_or_else(|| laravel::abort_with(422, NO_PLAN))?;
        let grant = UserGroup::query()
            .filter(UserGroup::user_id.eq(user_id) & UserGroup::group_id.eq(group_id))
            .first()
            .await?;
        let now = laravel::now().timestamp().as_second();
        if grant.as_ref().is_some_and(|grant| is_live(grant, now)) {
            return Err(laravel::abort_with(422, "این افزودنی از قبل فعال است"));
        }
        let needed = smallest_balance(&group);
        let balance = billing::balance(user_id).await?;
        if balance < needed {
            return Err(laravel::abort_with(
                422,
                format!(
                    "برای فعال‌سازی «{}» حداقل {} تومان موجودی لازم است (موجودی شما: {}).",
                    group.name,
                    money(needed),
                    money(balance)
                ),
            ));
        }
        let expired_at = (plan.expires > 0).then_some(plan.expires);
        // Parts of a gigabyte that an earlier time of it left unpaid are forgotten.
        match grant {
            Some(mut grant) => {
                update!(grant {
                    is_paid: true,
                    unbilled_bytes: 0_i64,
                    expired_at,
                })
                .await?;
            }
            None => {
                create!(UserGroup {
                    user_id,
                    group_id,
                    is_paid: true,
                    unbilled_bytes: 0_i64,
                    expired_at,
                })
                .await?;
            }
        }
        Ok(())
    })
    .await
}

/// Switch a group off that a customer has bought.
pub async fn disable(user_id: u64, group_id: u64) -> laravel::Result<()> {
    let gone = UserGroup::query()
        .filter(UserGroup::user_id.eq(user_id) & UserGroup::group_id.eq(group_id) & UserGroup::is_paid.eq(true))
        .delete()
        .await?;
    if gone == 0 {
        return Err(laravel::abort_with(422, "این افزودنی فعال نیست"));
    }
    Ok(())
}

/// What a customer has used and paid, day by day, newest first.
pub async fn usage(user_id: u64) -> laravel::Result<Vec<Value>> {
    let names: HashMap<u64, String> = ServerGroup::query()
        .get()
        .await?
        .into_iter()
        .map(|group| (group.id, group.name))
        .collect();
    let days = UserGroupUsage::query()
        .filter(UserGroupUsage::user_id.eq(user_id))
        .order_by(UserGroupUsage::day.desc())
        .limit(60)
        .get()
        .await?;
    Ok(days
        .into_iter()
        .map(|used| {
            json!({
                "record_at": used.day,
                "group_id": used.group_id,
                "name": names.get(&used.group_id).cloned().unwrap_or_else(|| format!("گروه #{}", used.group_id)),
                "bytes": used.bytes,
                "amount": used.charged,
            })
        })
        .collect())
}
