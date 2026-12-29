use crate::models::{Order, Plan, Posting, Subscription};
use icu_calendar::{Date, cal::Persian};
use laravel::{
    db,
    model::{create, update},
    time::Timestamp,
    validation::invalid,
};

pub async fn balance(uid: u64) -> laravel::Result<i64> {
    Ok(Posting::query()
        .filter(Posting::user_id.eq(uid))
        .sum(Posting::amount)
        .await?
        .unwrap_or(0))
}

// Each period advances by the length of the Persian month it starts in.
fn period_end(mut start: i64, months: i32) -> laravel::Result<i64> {
    for _ in 0..months {
        let date = Timestamp::from_second(start)
            .and_then(|t| t.in_tz("Asia/Tehran"))
            .map_err(|_| laravel::abort(500))?;
        let iso = Date::try_new_iso(date.year().into(), date.month() as u8, date.day() as u8)
            .map_err(|_| laravel::abort(500))?;
        start += i64::from(iso.to_calendar(Persian).days_in_month()) * 86400;
    }
    Ok(start)
}

pub async fn checkout(uid: u64, id: u64) -> laravel::Result<()> {
    db::transaction(async |_| {
        let mut order = Order::query()
            .filter(Order::id.eq(id) & Order::user_id.eq(uid))
            .first_or_fail()
            .await?;
        if order.status == "paid" {
            return Ok(());
        }
        if order.status != "pending" {
            invalid!(order => "این سفارش لغو شده است.");
        }
        let plan = Plan::find_or_fail(order.plan_id).await?;
        if !plan.enabled || plan.price != order.amount {
            invalid!(order => "این پلن دیگر قابل خرید نیست.");
        }
        if balance(uid).await? < order.amount {
            invalid!(order => "اعتبار حساب کافی نیست.");
        }
        let now = laravel::now().timestamp().as_second();
        let quota = plan.quota_gib * 1_073_741_824;
        if let Some(mut sub) = Subscription::first_where(Subscription::user_id.eq(uid)).await? {
            if sub.expires > now && sub.plan_id != plan.id {
                invalid!(order => "تا پایان اشتراک فقط می‌توانید همین پلن را تمدید کنید.");
            }
            let used = if sub.expires > now { sub.used_bytes } else { 0 };
            let uploaded = if sub.expires > now { sub.uploaded } else { 0 };
            let end = period_end(sub.expires.max(now), plan.months)?;
            update!(sub {
                plan_id: plan.id,
                expires: end,
                quota_bytes: quota,
                used_bytes: used,
                uploaded: uploaded
            })
            .await?;
        } else {
            let end = period_end(now, plan.months)?;
            create!(Subscription {
                user_id: uid,
                plan_id: plan.id,
                expires: end,
                quota_bytes: quota,
                used_bytes: 0_i64,
                uploaded: 0_i64
            })
            .await?;
        }
        super::access::issue(uid, false).await?;
        let reference = format!("order:{id}");
        create!(Posting {
            user_id: uid,
            amount: -order.amount,
            reference: &reference
        })
        .await?;
        update!(order { status: "paid" }).await?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jalali_month_lengths() {
        for (day, days) in [("2024-03-01", 29), ("2025-03-01", 30), ("2025-03-22", 31)] {
            let start = format!("{day}T12:00:00Z").parse::<Timestamp>().unwrap().as_second();
            assert_eq!(period_end(start, 1).unwrap() - start, days * 86400);
        }
    }
}
