use crate::{
    models::{AccessKey, Administrator, Node, Order, Plan, Posting, Subscription, TrafficLog, User},
    services::{billing, commerce},
};
use laravel::{
    auth::Authenticated,
    db,
    inertia::{self, Page, props},
    model::{create, update},
    prelude::*,
    validation::invalid,
};

pub async fn show(user: Authenticated<User>) -> laravel::Result<Page> {
    let uid = user.id;
    let admin = Administrator::check(uid).await?;
    let balance = billing::balance(uid).await?;
    let subscription = Subscription::first_where(Subscription::user_id.eq(uid)).await?;
    let mut query = Plan::query();
    if !admin {
        query = query.filter(Plan::enabled.eq(true));
    }
    let plans = query.order_by(Plan::price.asc()).get().await?;
    let orders = Order::query()
        .filter(Order::user_id.eq(uid))
        .order_by(Order::id.desc())
        .paginate(15)
        .await?;
    let ledger = Posting::query()
        .filter(Posting::user_id.eq(uid))
        .order_by(Posting::id.desc())
        .limit(20)
        .get()
        .await?;
    let nodes = if admin { Node::query().get().await? } else { Vec::new() };
    let mut link = None;
    let mut available = false;
    if let Some(sub) = subscription.as_ref()
        && crate::services::access::active(sub)
    {
        available = Node::query()
            .filter(Node::plan_id.eq(sub.plan_id) & Node::enabled.eq(true))
            .first()
            .await?
            .is_some();
        if available && let Some(key) = AccessKey::first_where(AccessKey::user_id.eq(uid)).await? {
            link = Some(crate::services::subscription_links::url(&key).await?);
        }
    }
    let traffic = TrafficLog::query()
        .filter(TrafficLog::user_id.eq(uid))
        .order_by(TrafficLog::day.desc())
        .limit(30)
        .get()
        .await?;
    Ok(inertia::render(
        "Shop",
        props! {plans,orders,admin,balance,subscription,ledger,nodes,link,available,traffic},
    ))
}

#[laravel::input]
#[validate(anyone)]
pub struct NewPlan {
    #[validate(required, max_length(80))]
    name: String,
    price: i64,
    months: i32,
    quota_gib: i64,
}

async fn admin(uid: u64) -> laravel::Result<()> {
    laravel::abort_unless(Administrator::check(uid).await?, 403)
}
pub async fn publish(user: Authenticated<User>, Valid(plan): Valid<NewPlan>) -> laravel::Result<Redirect> {
    admin(user.id).await?;
    if !matches!(plan.months, 1 | 3 | 6 | 12 | 24 | 36)
        || !(1..=1_000_000).contains(&plan.quota_gib)
        || !(0..=1_000_000_000_000).contains(&plan.price)
    {
        invalid!(plan => "مبلغ، حجم یا مدت معتبر نیست.");
    }
    create!(Plan {
        name: &plan.name,
        price: plan.price,
        months: plan.months,
        quota_gib: plan.quota_gib,
        enabled: true
    })
    .await?;
    Ok(Redirect::to("/shop"))
}
pub async fn disable(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    admin(user.id).await?;
    let mut plan = Plan::find_or_fail(id).await?;
    update!(plan { enabled: false }).await?;
    Ok(Redirect::to("/shop"))
}
#[laravel::input]
#[validate(anyone)]
pub struct Credit {
    #[transform(lowercase)]
    #[validate(required, email)]
    email: String,
    amount: i64,
    #[validate(required, max_length(64))]
    reference: String,
}
pub async fn credit(user: Authenticated<User>, Valid(form): Valid<Credit>) -> laravel::Result<Redirect> {
    admin(user.id).await?;
    if !(1..=1_000_000_000_000).contains(&form.amount) {
        invalid!(amount => "مبلغ معتبر نیست.");
    }
    let Some(target) = User::first_where(User::email.eq(&form.email)).await? else {
        invalid!(email => "حساب پیدا نشد.");
    };
    let reference = format!("credit:{}", form.reference.trim());
    db::transaction(async |_| {
        if Posting::first_where(Posting::reference.eq(&reference)).await?.is_some() {
            invalid!(reference => "این شمارهٔ مرجع قبلاً ثبت شده است.");
        }
        create!(Posting {
            user_id: target.id,
            amount: form.amount,
            reference: &reference
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/shop"))
}
pub async fn order(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    let uid = user.id;
    if let Some(extra) = crate::models::PlanExtra::first_where(crate::models::PlanExtra::plan_id.eq(id)).await? {
        let plan = Plan::find_or_fail(id).await?;
        let period = [
            "month_price",
            "quarter_price",
            "half_year_price",
            "year_price",
            "two_year_price",
            "three_year_price",
            "onetime_price",
        ]
        .into_iter()
        .find(|key| commerce::plan_period_price(&plan, Some(&extra), key) == Some(plan.price))
        .ok_or_else(|| laravel::abort(422))?;
        commerce::create_api_order(uid, id, period, None, None, false, "web").await?;
        return Ok(Redirect::to("/shop"));
    }
    db::transaction(async |_| {
        let plan = Plan::query()
            .filter(Plan::id.eq(id) & Plan::enabled.eq(true))
            .first_or_fail()
            .await?;
        if Order::query()
            .filter(Order::user_id.eq(uid) & Order::status.eq("pending"))
            .first()
            .await?
            .is_some()
        {
            invalid!(order => "ابتدا سفارش باز قبلی را پرداخت یا لغو کنید.");
        }
        create!(Order {
            user_id: uid,
            plan_id: id,
            name: &plan.name,
            amount: plan.price,
            status: "pending"
        })
        .await?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/shop"))
}
pub async fn pay(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    if crate::models::OrderExtra::first_where(crate::models::OrderExtra::order_id.eq(id))
        .await?
        .is_some()
    {
        Order::query()
            .filter(Order::id.eq(id) & Order::user_id.eq(user.id))
            .first_or_fail()
            .await?;
        commerce::open_order(id, Some("wallet"), true).await?;
    } else {
        billing::checkout(user.id, id).await?;
    }
    Ok(Redirect::to("/shop"))
}
pub async fn cancel(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    commerce::cancel_order_by_id(user.id, id, false).await?;
    Ok(Redirect::to("/shop"))
}

pub async fn rotate(user: Authenticated<User>) -> laravel::Result<Redirect> {
    db::transaction(async |_| {
        Subscription::query()
            .filter(Subscription::user_id.eq(user.id))
            .first_or_fail()
            .await?;
        crate::services::access::issue(user.id, true).await
    })
    .await?;
    Ok(Redirect::to("/shop"))
}
