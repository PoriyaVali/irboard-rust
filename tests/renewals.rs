//! Automatic renewals from the wallet, as PHP Irboard's `CheckRenewal` does them.

use app::{
    models::{MailLog, Order, Plan, PlanExtra, Posting, ReservedPlan, Subscription, User},
    services::{auth_api, billing, protocols::BYTES_PER_GB, renewals},
};
use laravel::{
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};

const DAY: i64 = 86_400;

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// A plan of 100 GB that is sold for three months (270,000), and for ever.
async fn quarterly() -> laravel::Result<Plan> {
    let plan = create!(Plan {
        name: "سه‌ماهه",
        quota_gib: 100_i64,
        months: 3_i32,
        price: 270_000_i64,
        enabled: true,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        content: "",
        sort: 0_i32,
        carry_over_days: false,
        renew: true,
        show: true,
        quarter_price: Some(270_000_i64),
        onetime_price: Some(100_000_i64),
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
    })
    .await?;
    Ok(plan)
}

/// A customer who has switched renewals on; `used` is in gigabytes, `expires` 0 is never.
async fn customer(plan: &Plan, expires: i64, used: i64, wallet: i64) -> laravel::Result<User> {
    let user = User::factory().create().await?;
    let mut profile = auth_api::ensure_profile(user.id).await?;
    update!(profile { auto_renewal: true }).await?;
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires,
        quota_bytes: 100 * BYTES_PER_GB,
        used_bytes: used * BYTES_PER_GB,
        uploaded: 5_i64,
    })
    .await?;
    if wallet > 0 {
        create!(Posting {
            user_id: user.id,
            amount: wallet,
            reference: &format!("seed:{}", user.id),
        })
        .await?;
    }
    Ok(user)
}

async fn sub_of(user: &User) -> laravel::Result<Subscription> {
    Subscription::query()
        .filter(Subscription::user_id.eq(user.id))
        .first_or_fail()
        .await
}

async fn opted_in(user: &User) -> laravel::Result<bool> {
    Ok(auth_api::ensure_profile(user.id).await?.auto_renewal)
}

#[laravel::test]
async fn a_plan_is_renewed_in_its_last_hour_from_the_wallet(_app: Application) -> laravel::Result<()> {
    let plan = quarterly().await?;
    let end = now() + 1800;
    let user = customer(&plan, end, 60, 300_000).await?;
    for _ in 0..2 {
        renewals::run().await?;
        let sub = sub_of(&user).await?;
        assert_eq!((sub.expires, sub.used_bytes, sub.uploaded), (end + 90 * DAY, 0, 0));
        assert_eq!(billing::balance(user.id).await?, 30_000, "it is paid for once");
    }
    assert!(opted_in(&user).await?);
    assert_eq!(Order::query().count().await?, 0, "a debit, not an order");
    let mail = MailLog::query().first_or_fail().await?;
    assert_eq!(
        (mail.email, mail.template.as_str()),
        (user.email, "auto_renewal_success")
    );
    Ok(())
}

#[laravel::test]
async fn who_is_due(_app: Application) -> laravel::Result<()> {
    let plan = quarterly().await?;
    for (what, expires, used, renewed) in [
        ("has time and traffic", now() + 10 * DAY, 50, false),
        ("has used its traffic", now() + 10 * DAY, 100, true),
        ("ended three days ago", now() - 3 * DAY, 0, true),
        ("ended long ago", now() - 8 * DAY, 0, false),
        ("never ends", 0, 100, false),
    ] {
        let user = customer(&plan, expires, used, 1_000_000).await?;
        renewals::run().await?;
        let left = billing::balance(user.id).await?;
        assert_eq!(left, if renewed { 730_000 } else { 1_000_000 }, "a plan that {what}");
        let expected = if renewed {
            expires.max(now()) + 90 * DAY
        } else {
            expires
        };
        assert_eq!(sub_of(&user).await?.expires, expected, "a plan that {what}");
    }
    Ok(())
}

#[laravel::test]
async fn a_short_wallet_switches_renewals_off_and_is_told_once(_app: Application) -> laravel::Result<()> {
    let plan = quarterly().await?;
    let end = now() + 1800;
    let user = customer(&plan, end, 0, 200_000).await?;
    for _ in 0..2 {
        assert_eq!(renewals::run().await?, 0);
    }
    assert!(!opted_in(&user).await?);
    assert_eq!(sub_of(&user).await?.expires, end);
    assert_eq!(billing::balance(user.id).await?, 200_000);
    let mails = MailLog::query().get().await?;
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].template, "auto_renewal_failed");
    Ok(())
}

#[laravel::test]
async fn whoever_has_bought_the_next_plan_is_not_renewed(app: Application) -> laravel::Result<()> {
    let plan = quarterly().await?;
    let user = customer(&plan, now() + 1800, 0, 300_000).await?;
    let mut next = create!(ReservedPlan {
        user_id: user.id,
        plan_id: plan.id as i64,
        period: "quarter_price",
        quota_bytes: 100 * BYTES_PER_GB,
        duration_days: 90_i32,
        status: 0_i32,
    })
    .await?;
    assert_eq!(renewals::run().await?, 0);
    assert_eq!(billing::balance(user.id).await?, 300_000);
    update!(next { status: 2_i32 }).await?;
    assert_eq!(renewals::run().await?, 1);

    // The admins hear of it the next morning.
    app.travel(24.hours());
    let report = renewals::daily_report().await?;
    assert_eq!((&report["count"], &report["revenue"]), (&json!(1), &json!(270_000)));
    Ok(())
}
