use crate::{
    models::{Administrator, Order, Plan, Posting, Subscription, User},
    services::billing,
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
    Ok(inertia::render(
        "Shop",
        props! {plans,orders,admin,balance,subscription,ledger},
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
    billing::checkout(user.id, id).await?;
    Ok(Redirect::to("/shop"))
}
pub async fn cancel(user: Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<Redirect> {
    db::transaction(async |_| {
        let mut order = Order::query()
            .filter(Order::user_id.eq(user.id) & Order::id.eq(id) & Order::status.eq("pending"))
            .first_or_fail()
            .await?;
        update!(order { status: "cancelled" }).await?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/shop"))
}
