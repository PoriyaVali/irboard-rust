use app::{
    models::{Administrator, Order, Plan, ReservedPlan, Subscription, User},
    services::billing::balance,
};
use laravel::{model::create, testing::prelude::*};

#[laravel::test]
async fn wallet_checkout_retries_and_renewals(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let staff = User::factory().create().await?;
    create!(Administrator { user_id: staff.id }).await?;
    let offer = json!({"name":"آزمایشی","months":1,"quota_gib":10,"price":100});
    app.post("/plans")
        .acting_as(&user)
        .json(offer.clone())
        .await
        .assert_forbidden();
    app.post("/plans").acting_as(&staff).json(offer).await.assert_redirect();
    let plan = Plan::query().first_or_fail().await?;
    let save = format!("/plans/{}/order", plan.id);
    app.post(&save)
        .acting_as(&user)
        .json(json!({"price":0}))
        .await
        .assert_redirect();
    app.post(&save)
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_status(422);
    let order = Order::query().first_or_fail().await?;
    assert_eq!(order.amount, 100);
    let pay = format!("/orders/{}/pay", order.id);
    app.post(&pay).acting_as(&staff).await.assert_not_found();
    app.post(&pay).acting_as(&user).json(json!({})).await.assert_status(422);
    assert!(Subscription::query().first().await?.is_none());
    let credit = json!({"email":user.email,"amount":220,"reference":"test-123"});
    app.post("/credit")
        .acting_as(&user)
        .json(credit.clone())
        .await
        .assert_forbidden();
    app.post("/credit")
        .acting_as(&staff)
        .json(credit.clone())
        .await
        .assert_redirect();
    app.post("/credit")
        .acting_as(&staff)
        .json(credit)
        .await
        .assert_status(422);
    for _ in 0..2 {
        app.post(&pay).acting_as(&user).await.assert_redirect();
    }
    assert_eq!(balance(user.id).await?, 120);
    let sub = Subscription::query().first_or_fail().await?;
    assert_eq!(sub.quota_bytes, 10 * 1073741824_i64);
    app.post(&save).acting_as(&user).await.assert_redirect();
    let renewal = Order::first_where(Order::status.eq("pending")).await?.unwrap();
    app.post(format!("/orders/{}/pay", renewal.id))
        .acting_as(&user)
        .await
        .assert_redirect();
    // The first month still runs: the second waits for it.
    let waiting = ReservedPlan::query().first_or_fail().await?;
    assert_eq!((waiting.user_id, waiting.status), (user.id, 0));
    assert_eq!(Subscription::find_or_fail(sub.id).await?.expires, sub.expires);
    assert_eq!(balance(user.id).await?, 20);
    app.post(&save).acting_as(&user).await.assert_redirect();
    let cancel = Order::first_where(Order::status.eq("pending")).await?.unwrap();
    app.post(format!("/orders/{}/cancel", cancel.id))
        .acting_as(&user)
        .await
        .assert_redirect();
    app.post(format!("/orders/{}/pay", cancel.id))
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_status(422);
    assert_eq!(balance(user.id).await?, 20);
    Ok(())
}
