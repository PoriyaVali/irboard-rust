//! Tailored packages: what they are priced by, what a quote promises, what the order gives. The
//! cases are those of PHP Irboard's `CustomPlanAdminTest`, `CustomPlanOrderTest` and
//! `CustomPlanGiftOrderTest`.

use app::{
    models::{
        Administrator, Coupon, Order, OrderExtra, Plan, PlanExtra, Posting, ReservedPlan, Subscription, User,
        UserProfile,
    },
    services::{
        auth_api, billing, commerce,
        delivery::{self, Package},
        exchange, giftcards, payments,
        protocols::BYTES_PER_GB,
        settings,
    },
};
use axum::http::HeaderMap;
use laravel::{
    crypt,
    model::{create, update},
    testing::prelude::*,
    time::ToSpan,
};
use serde_json::Value;

const DAY: i64 = 86_400;
const SETTING: &str = "custom_plan_pricing";
const ADMIN: &str = "/api/v1/admin/plan/custom";

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

/// A plan packages can be priced by: 35 GB for its whole time at 89,000 a month, unless the test
/// says otherwise.
struct Tariff {
    volume: i64,
    prices: Vec<(&'static str, i64)>,
    usd: Value,
    access: (Option<i64>, Option<i32>, Option<i32>),
    reset: Option<i32>,
    capacity: Option<i32>,
    show: bool,
}

impl Default for Tariff {
    fn default() -> Self {
        Self {
            volume: 35,
            prices: vec![("month_price", 89_000)],
            usd: json!({}),
            access: (Some(1), None, None),
            reset: Some(2),
            capacity: None,
            show: true,
        }
    }
}

impl Tariff {
    async fn make(self) -> laravel::Result<Plan> {
        let price = |period: &str| {
            self.prices
                .iter()
                .find(|(name, _)| *name == period)
                .map(|(_, price)| *price)
        };
        let plan = create!(Plan {
            name: "پلن حجمی",
            quota_gib: self.volume,
            months: 1_i32,
            price: self.prices.first().map_or(0, |(_, price)| *price),
            enabled: self.show,
        })
        .await?;
        create!(PlanExtra {
            plan_id: plan.id,
            content: "",
            sort: 0_i32,
            group_id: self.access.0,
            device_limit: self.access.1,
            speed_limit: self.access.2,
            capacity_limit: self.capacity,
            reset_traffic_method: self.reset,
            carry_over_days: false,
            renew: true,
            show: self.show,
            month_price: price("month_price"),
            quarter_price: price("quarter_price"),
            half_year_price: price("half_year_price"),
            year_price: price("year_price"),
            usd_prices_json: self.usd.to_string(),
            last_exchange_rate: 0_i64,
        })
        .await?;
        Ok(plan)
    }
}

/// A panel at 60,000 tomans a dollar with a session for its admin.
struct Panel {
    app: Application,
    admin: String,
}

impl Panel {
    async fn new(app: Application) -> laravel::Result<Self> {
        exchange::set_manual(Some(60_000)).await?;
        let admin = User::factory().create().await?;
        create!(Administrator { user_id: admin.id }).await?;
        Ok(Self {
            admin: session(&admin).await?,
            app,
        })
    }

    /// A panel that sells packages priced by one plan.
    async fn selling(app: Application) -> laravel::Result<(Self, Plan)> {
        let panel = Self::new(app).await?;
        let plan = Tariff::default().make().await?;
        panel.approve(true, &[(&plan, &["month_price"])]).await;
        Ok((panel, plan))
    }

    async fn settings(&self) -> Value {
        let page = self
            .app
            .get(format!("{ADMIN}/fetch"))
            .header("Authorization", &self.admin)
            .await;
        page.assert_ok();
        page.json()["data"].clone()
    }

    /// The form as it is posted from a page that has just been loaded.
    async fn post(&self, action: &str, configuration: &Value) -> laravel::testing::TestResponse {
        let page = self.settings().await;
        self.post_from(&page, action, configuration).await
    }

    async fn post_from(&self, page: &Value, action: &str, configuration: &Value) -> laravel::testing::TestResponse {
        self.app
            .post(format!("{ADMIN}/{action}"))
            .header("Authorization", &self.admin)
            .json(json!({
                "settings_revision": page["settings_revision"],
                "source_revision": page["source_revision"],
                "configuration": configuration,
            }))
            .await
    }

    async fn approve(&self, enabled: bool, references: &[(&Plan, &[&str])]) {
        self.post("save", &form(enabled, references)).await.assert_ok();
    }

    async fn catalogue(&self, session: &str) -> Value {
        let chart = self
            .app
            .get("/api/v1/user/plan/custom")
            .header("Authorization", session)
            .await;
        chart.assert_ok();
        chart.json()["data"].clone()
    }

    async fn post_quote(&self, session: &str, wish: Value) -> laravel::testing::TestResponse {
        let mut body = json!({
            "volume_gb": 73,
            "duration_days": 17,
            "pricing_revision": self.catalogue(session).await["pricing_revision"],
        });
        for (key, value) in wish.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }
        self.app
            .post("/api/v1/user/plan/custom/quote")
            .header("Authorization", session)
            .json(body)
            .await
    }

    async fn quote(&self, session: &str, wish: Value) -> Value {
        let quote = self.post_quote(session, wish).await;
        quote.assert_ok();
        quote.json()["data"].clone()
    }

    async fn buy(&self, session: &str, route: &str, quote: &Value, more: Value) -> laravel::testing::TestResponse {
        let mut body = json!({ "quote_token": quote["quote_token"] });
        for (key, value) in more.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }
        self.app
            .post(format!("/api/v1/user/order/{route}"))
            .header("Authorization", session)
            .json(body)
            .await
    }

    async fn order(
        &self,
        session: &str,
        route: &str,
        quote: &Value,
        more: Value,
    ) -> laravel::Result<(Order, OrderExtra)> {
        let answer = self.buy(session, route, quote, more).await;
        answer.assert_ok();
        let trade_no = answer.json()["data"].as_str().unwrap().to_owned();
        let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade_no))
            .await?
            .unwrap();
        Ok((Order::find_or_fail(extra.order_id).await?, extra))
    }
}

/// The admin's form: these plans sell one fixed amount of traffic, and these of their periods are
/// references.
fn form(enabled: bool, references: &[(&Plan, &[&str])]) -> Value {
    json!({
        "enabled": enabled,
        "classifications": references
            .iter()
            .map(|(plan, _)| json!({ "plan_id": plan.id, "quota_type": "finite_total" }))
            .collect::<Vec<_>>(),
        "references": references
            .iter()
            .flat_map(|(plan, periods)| periods.iter().map(|period| json!({ "plan_id": plan.id, "period": period })))
            .collect::<Vec<_>>(),
    })
}

async fn session(user: &User) -> laravel::Result<String> {
    Ok(auth_api::issue_session(user, &HeaderMap::new()).await?.0)
}

/// A customer with this much in their wallet, and a session of theirs.
async fn customer(wallet: i64) -> laravel::Result<(User, String)> {
    let user = User::factory().create().await?;
    auth_api::ensure_profile(user.id).await?;
    if wallet > 0 {
        put_into_wallet(&user, wallet, "seed").await?;
    }
    let session = session(&user).await?;
    Ok((user, session))
}

async fn put_into_wallet(user: &User, amount: i64, why: &str) -> laravel::Result<()> {
    create!(Posting {
        user_id: user.id,
        amount,
        reference: &format!("{why}:{}", user.id),
    })
    .await?;
    Ok(())
}

async fn profile(user: &User) -> laravel::Result<UserProfile> {
    auth_api::ensure_profile(user.id).await
}

async fn subscription(user: &User) -> laravel::Result<Option<Subscription>> {
    Subscription::first_where(Subscription::user_id.eq(user.id)).await
}

async fn has_plan(user: &User, plan: &Plan, expires: i64) -> laravel::Result<()> {
    create!(Subscription {
        user_id: user.id,
        plan_id: plan.id,
        expires,
        quota_bytes: 100 * BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    Ok(())
}

async fn percent_off(value: i64, uses: i32) -> laravel::Result<Coupon> {
    create!(Coupon {
        code: &format!("OFF{value}"),
        name: "تخفیف",
        coupon_type: 2_i32,
        value,
        show: true,
        limit_use: Some(uses),
        used_count: 0_i32,
        limit_plan_ids: "[]",
        limit_period: "[]",
        is_gift: false,
        started_at: now() - 10,
        ended_at: now() + DAY,
    })
    .await
}

async fn paid(order: &Order) -> laravel::Result<()> {
    payments::record_payment(order.id, "bank").await?;
    Ok(())
}

async fn orders() -> laravel::Result<u64> {
    Order::query().count().await
}

fn codes(errors: &Value) -> Vec<&str> {
    errors
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|error| error["code"].as_str())
        .collect()
}

// ── What packages are priced by ──

#[laravel::test]
async fn nothing_is_on_sale_until_an_admin_has_approved_a_price(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff::default().make().await?;
    let page = panel.settings().await;
    assert_eq!(page["capable"], true);
    assert_eq!(
        page["configuration"],
        json!({ "enabled": false, "classifications": [], "references": [] })
    );
    assert_eq!(page["validation"], json!({ "valid": true, "errors": [] }));
    assert_eq!(page["preview"], json!({ "enabled": false }));
    let candidate = &page["candidates"][0];
    assert_eq!(candidate["plan_id"], plan.id);
    assert_eq!(candidate["quota_type"], "unknown");
    let month = &candidate["periods"][0];
    assert_eq!(
        (&month["period"], &month["price_toman"]),
        (&json!("month_price"), &json!(89_000))
    );
    assert_eq!(month["reasons"], json!(["not_finite_total"]));
    assert!(settings::get(SETTING).await?.is_none(), "looking writes nothing");

    let (_, session) = customer(500_000).await?;
    assert_eq!(panel.catalogue(&session).await, json!({ "enabled": false }));
    let refused = panel
        .post_quote(&session, json!({ "pricing_revision": "a".repeat(64) }))
        .await;
    refused.assert_status(503);
    assert_eq!(refused.json()["code"], "custom_unavailable");
    assert_eq!(Plan::query().count().await?, 1);
    Ok(())
}

#[laravel::test]
async fn only_admins_see_and_change_the_prices(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let (user, session) = customer(0).await?;
    let mut staff = profile(&user).await?;
    update!(staff { is_staff: true }).await?;
    panel
        .app
        .get(format!("{ADMIN}/fetch"))
        .header("Authorization", &session)
        .await
        .assert_status(403);
    for action in ["save", "preview"] {
        panel
            .app
            .post(format!("{ADMIN}/{action}"))
            .header("Authorization", &session)
            .json(json!({ "settings_revision": "", "source_revision": "", "configuration": form(false, &[]) }))
            .await
            .assert_status(403);
    }
    Ok(())
}

/// The plans of PHP Irboard's own shop, and the base price it finds for them.
#[laravel::test]
async fn the_base_price_is_the_median_of_the_approved_prices(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let mut plans = Vec::new();
    for (volume, month, quarter, half) in [
        (35, 1.49, 1.70, None),
        (70, 2.00, 2.70, None),
        (200, 3.10, 3.80, None),
        (500, 6.20, 7.30, Some(8.99)),
    ] {
        let mut usd = json!({ "month_price": month, "quarter_price": quarter });
        let mut prices = vec![("month_price", 89_000), ("quarter_price", 100_000)];
        if let Some(half) = half {
            usd["half_year_price"] = json!(half);
            prices.push(("half_year_price", 200_000));
        }
        let tariff = Tariff {
            volume,
            prices,
            usd,
            ..Tariff::default()
        };
        plans.push(tariff.make().await?);
    }
    let two: &[&str] = &["month_price", "quarter_price"];
    let three: &[&str] = &["month_price", "quarter_price", "half_year_price"];
    panel
        .approve(
            true,
            &[(&plans[0], two), (&plans[1], two), (&plans[2], two), (&plans[3], three)],
        )
        .await;

    let (_, session) = customer(0).await?;
    let chart = panel.catalogue(&session).await;
    assert_eq!(chart["enabled"], true);
    assert_eq!(chart["supports_custom_gift"], true);
    let base = chart["model"]["base_usd"].as_f64().unwrap();
    assert!((base - 1.498_661_842).abs() < 1e-8, "{base}");
    assert_eq!(chart["source_points"].as_array().unwrap().len(), 9);
    assert_eq!(
        (&chart["exchange_rate"], &chart["currency"]),
        (&json!(60_000), &json!("Toman"))
    );
    assert_eq!(
        chart["bounds"],
        json!({ "volume_gb": { "min": 1, "max": 1024 }, "duration_days": { "min": 1, "max": 365 } })
    );
    assert_eq!((Plan::query().count().await?, orders().await?), (4, 0));
    Ok(())
}

#[laravel::test]
async fn a_plan_priced_in_tomans_is_read_at_todays_rate(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff {
        prices: vec![("month_price", 120_000)],
        ..Tariff::default()
    }
    .make()
    .await?;
    panel.approve(true, &[(&plan, &["month_price"])]).await;
    let (_, session) = customer(0).await?;
    let chart = panel.catalogue(&session).await;
    assert_eq!(chart["source_points"][0]["price_source"], "toman");
    assert_eq!(chart["model"]["base_usd"], 2.0);
    let same = panel
        .quote(&session, json!({ "volume_gb": 35, "duration_days": 30 }))
        .await;
    assert_eq!(
        (&same["tariff_amount"], &same["price_usd"]),
        (&json!(120_000), &json!(2.0))
    );
    Ok(())
}

/// The bundled admin page shows a draft before it is saved.
#[laravel::test]
async fn a_draft_shows_its_price_without_being_saved(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff {
        prices: vec![("month_price", 120_000), ("year_price", 900_000)],
        ..Tariff::default()
    }
    .make()
    .await?;
    let shown = panel.post("preview", &form(false, &[(&plan, &["month_price"])])).await;
    shown.assert_ok();
    let shown = shown.json()["data"].clone();
    assert_eq!(shown["configuration"]["references"][0]["period"], "month_price");
    assert_eq!(shown["preview"]["model"]["base_usd"], 2.0);
    assert_eq!(shown["preview"]["source_points"].as_array().unwrap().len(), 1);
    assert_eq!(shown["preview"]["source_plan_id"], plan.id);
    assert!(settings::get(SETTING).await?.is_none());

    // A price nobody approved has no say in it.
    let mut extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?.unwrap();
    update!(extra {
        year_price: Some(1_i64),
    })
    .await?;
    let again = panel.post("preview", &form(false, &[(&plan, &["month_price"])])).await;
    assert_eq!(again.json()["data"]["preview"]["model"]["base_usd"], 2.0);
    Ok(())
}

#[laravel::test]
async fn what_cannot_be_a_reference_is_refused_with_the_reason(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let good = Tariff::default().make().await?;
    let cases = [
        (
            "hidden_plan",
            Tariff {
                show: false,
                ..Tariff::default()
            },
        ),
        (
            "capacity_limited",
            Tariff {
                capacity: Some(0),
                ..Tariff::default()
            },
        ),
        (
            "invalid_volume",
            Tariff {
                volume: 0,
                ..Tariff::default()
            },
        ),
        (
            "invalid_volume",
            Tariff {
                volume: 1025,
                ..Tariff::default()
            },
        ),
        (
            "resetting_quota",
            Tariff {
                reset: Some(0),
                ..Tariff::default()
            },
        ),
        // The panel's own rule, by default a reset on the first of the month, counts for a plan without one.
        (
            "resetting_quota",
            Tariff {
                reset: None,
                ..Tariff::default()
            },
        ),
        (
            "invalid_access",
            Tariff {
                access: (None, None, None),
                ..Tariff::default()
            },
        ),
        (
            "invalid_access",
            Tariff {
                access: (Some(1), Some(-1), None),
                ..Tariff::default()
            },
        ),
        (
            "missing_price",
            Tariff {
                prices: vec![("month_price", 0)],
                ..Tariff::default()
            },
        ),
        (
            "invalid_usd_price",
            Tariff {
                usd: json!({ "month_price": 0 }),
                ..Tariff::default()
            },
        ),
        (
            "mixed_cohort",
            Tariff {
                access: (Some(2), None, None),
                ..Tariff::default()
            },
        ),
        (
            "mixed_cohort",
            Tariff {
                access: (Some(1), Some(3), None),
                ..Tariff::default()
            },
        ),
        (
            "mixed_cohort",
            Tariff {
                access: (Some(1), None, Some(40)),
                ..Tariff::default()
            },
        ),
    ];
    for (why, tariff) in cases {
        let plan = tariff.make().await?;
        let refused = panel
            .post(
                "save",
                &form(true, &[(&good, &["month_price"]), (&plan, &["month_price"])]),
            )
            .await;
        refused.assert_status(422);
        let answer = refused.json();
        assert_eq!(answer["code"], "custom_settings_invalid");
        assert!(codes(&answer["errors"]).contains(&why), "{why}: {answer}");
        assert_eq!(answer["errors"][0]["plan_id"], plan.id, "{why}");
        assert_eq!(answer["data"]["preview"], json!({ "enabled": false }), "{why}");
    }
    // Only an admin's word makes a number of gigabytes the whole of what is sold.
    for quota in ["unknown", "unlimited_fup"] {
        let mut wrong = form(true, &[(&good, &["month_price"])]);
        wrong["classifications"][0]["quota_type"] = json!(quota);
        let refused = panel.post("save", &wrong).await;
        refused.assert_status(422);
        assert_eq!(codes(&refused.json()["errors"]), ["not_finite_total"]);
    }
    let gone = json!({
        "enabled": true, "classifications": [], "references": [{ "plan_id": 999, "period": "month_price" }],
    });
    assert_eq!(
        codes(&panel.post("save", &gone).await.json()["errors"]),
        ["plan_missing"]
    );
    assert_eq!(
        codes(&panel.post("save", &form(true, &[])).await.json()["errors"]),
        ["no_references"]
    );
    assert!(settings::get(SETTING).await?.is_none());

    settings::set("reset_traffic_method", "2").await?;
    let inherits = Tariff {
        reset: None,
        ..Tariff::default()
    }
    .make()
    .await?;
    panel
        .approve(true, &[(&good, &["month_price"]), (&inherits, &["month_price"])])
        .await;
    Ok(())
}

#[laravel::test]
async fn a_form_that_is_not_as_it_should_be_changes_nothing(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff::default().make().await?;
    let id = plan.id;
    let row = json!({ "plan_id": id, "quota_type": "finite_total" });
    let reference = json!({ "plan_id": id, "period": "month_price" });
    for wrong in [
        json!({ "enabled": true }),
        json!({ "enabled": "yes", "classifications": [], "references": [] }),
        json!({ "enabled": false, "classifications": [], "references": [], "base_usd": 1 }),
        json!({ "enabled": false, "classifications": [row, row], "references": [] }),
        json!({ "enabled": false, "classifications": [], "references": [reference, reference] }),
        json!({ "enabled": false, "classifications": [{ "plan_id": 0, "quota_type": "finite_total" }], "references": [] }),
        json!({ "enabled": false, "classifications": [{ "plan_id": id, "quota_type": "endless" }], "references": [] }),
        json!({ "enabled": false, "classifications": [], "references": [{ "plan_id": id, "period": "onetime_price" }] }),
        json!({
            "enabled": false,
            "classifications": (1..=301)
                .map(|id| json!({ "plan_id": id, "quota_type": "unknown" }))
                .collect::<Vec<_>>(),
            "references": [],
        }),
    ] {
        let refused = panel.post("save", &wrong).await;
        refused.assert_status(422);
        assert_eq!(refused.json()["code"], "custom_settings_invalid", "{wrong}");
    }
    assert!(settings::get(SETTING).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn an_older_page_overwrites_nothing(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff::default().make().await?;
    let empty = panel.settings().await;
    let draft = form(true, &[(&plan, &["month_price"])]);
    panel.post_from(&empty, "save", &draft).await.assert_ok();
    let first = settings::get(SETTING).await?;

    // Another admin still has the empty form.
    let stale = panel.post_from(&empty, "save", &form(false, &[])).await;
    stale.assert_status(409);
    assert_eq!(stale.json()["code"], "custom_settings_stale");
    assert_eq!(settings::get(SETTING).await?, first);

    // Saving the same once more is a new price list all the same: older quotes end with it.
    let page = panel.settings().await;
    panel.post_from(&page, "save", &draft).await.assert_ok();
    let second = panel.settings().await;
    assert_ne!(second["settings_revision"], page["settings_revision"]);
    assert_ne!(
        second["preview"]["pricing_revision"],
        page["preview"]["pricing_revision"]
    );

    // A price that changed while the form was open has to be looked at first.
    let mut extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?.unwrap();
    update!(extra {
        month_price: Some(90_000_i64),
    })
    .await?;
    for action in ["preview", "save"] {
        panel.post_from(&second, action, &draft).await.assert_status(409);
    }
    Ok(())
}

#[laravel::test]
async fn a_reference_that_stops_being_fit_ends_the_sale(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let (first, second, marked) = (
        Tariff::default().make().await?,
        Tariff::default().make().await?,
        Tariff::default().make().await?,
    );
    let month: &[&str] = &["month_price"];
    panel
        .approve(true, &[(&first, month), (&second, month), (&marked, &[])])
        .await;
    let (_, session) = customer(0).await?;
    assert_eq!(panel.catalogue(&session).await["enabled"], true);

    // A plan that is only marked can go; packages are not priced by it.
    PlanExtra::query()
        .filter(PlanExtra::plan_id.eq(marked.id))
        .delete()
        .await?;
    Plan::query().filter(Plan::id.eq(marked.id)).delete().await?;
    assert_eq!(panel.catalogue(&session).await["enabled"], true);

    // One of two references is not enough: nobody has agreed to that price.
    let mut hidden = PlanExtra::first_where(PlanExtra::plan_id.eq(second.id)).await?.unwrap();
    update!(hidden { show: false }).await?;
    assert_eq!(panel.catalogue(&session).await, json!({ "enabled": false }));
    let page = panel.settings().await;
    assert_eq!(page["configuration"]["enabled"], true);
    assert_eq!(codes(&page["validation"]["errors"]), ["hidden_plan"]);
    assert_eq!(page["preview"], json!({ "enabled": false }));
    Ok(())
}

#[laravel::test]
async fn settings_that_cannot_be_read_stop_the_sale_and_can_be_repaired(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (_, session) = customer(0).await?;
    for broken in ["", "null", "{}", r#"{"version":2,"generation":"x","configuration":{}}"#] {
        settings::set(SETTING, broken).await?;
        assert_eq!(panel.catalogue(&session).await, json!({ "enabled": false }), "{broken}");
        let page = panel.settings().await;
        assert_eq!(
            codes(&page["validation"]["errors"]),
            ["invalid_configuration"],
            "{broken}"
        );
    }
    panel.approve(true, &[(&plan, &["month_price"])]).await;
    assert_eq!(panel.catalogue(&session).await["enabled"], true);
    Ok(())
}

// ── Quote and order ──

#[laravel::test]
async fn a_quote_takes_nothing_and_leaves_one_hidden_plan(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let coupon = percent_off(10, 1).await?;
    let first = panel.quote(&session, json!({ "coupon_code": coupon.code })).await;
    let second = panel
        .quote(&session, json!({ "volume_gb": 1024, "duration_days": 365 }))
        .await;
    assert_eq!(first["template_plan_id"], second["template_plan_id"]);
    let hidden = first["template_plan_id"].as_u64().unwrap();
    let plan = Plan::find_or_fail(hidden).await?;
    let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(hidden)).await?.unwrap();
    assert!(!plan.enabled && !extra.show && !extra.renew);
    assert_eq!((extra.reset_traffic_method, extra.month_price), (Some(2), None));
    // The key PHP Irboard gives the plan of [1, null, null], so that imported packages find theirs.
    assert_eq!(
        extra.custom_key.as_deref(),
        Some("2b330296c14615d8703687dcbd2935878204607a50f383828394efcbd16b7c91")
    );
    assert_eq!((Plan::query().count().await?, orders().await?), (2, 0));
    assert_eq!(Coupon::find_or_fail(coupon.id).await?.used_count, 0);
    assert_eq!(billing::balance(user.id).await?, 500_000);
    assert_eq!(first["total_amount"], first["balance_amount"]);
    assert_eq!(
        (&first["payable_amount"], &first["wallet_balance"]),
        (&json!(0), &json!(500_000))
    );
    assert_eq!(
        (&first["wallet_eligible"], &first["purpose"]),
        (&json!(true), &json!("self"))
    );

    // Neither the shop nor the form of an ordinary order sells the plan behind it.
    for route in ["save", "saveGift"] {
        let answer = panel
            .app
            .post(format!("/api/v1/user/order/{route}"))
            .header("Authorization", &session)
            .json(json!({ "plan_id": hidden, "period": "month_price" }))
            .await;
        assert!(answer.status().is_client_error(), "{route}: {}", answer.status());
    }
    assert_eq!(orders().await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_size_out_of_range_or_an_old_chart_gets_no_price(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (_, session) = customer(500_000).await?;
    for wrong in [
        json!({ "volume_gb": 0 }),
        json!({ "volume_gb": 1025 }),
        json!({ "volume_gb": "1,5" }),
        json!({ "volume_gb": 1.5 }),
        json!({ "duration_days": 0 }),
        json!({ "duration_days": 366 }),
        json!({ "pricing_revision": null }),
    ] {
        panel.post_quote(&session, wrong).await.assert_status(422);
    }
    let old = panel
        .post_quote(&session, json!({ "pricing_revision": "a".repeat(64) }))
        .await;
    old.assert_status(409);
    assert_eq!(old.json()["code"], "custom_price_changed");
    assert_eq!((Plan::query().count().await?, orders().await?), (1, 0));
    Ok(())
}

#[laravel::test]
async fn the_order_gives_exactly_what_was_quoted_once(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let quote = panel.quote(&session, json!({})).await;
    let total = quote["total_amount"].as_i64().unwrap();
    // What a client adds of its own counts for nothing.
    let (order, extra) = panel
        .order(
            &session,
            "saveCustom",
            &quote,
            json!({ "total_amount": 1, "volume_gb": 1024, "duration_days": 365, "plan_id": 0 }),
        )
        .await?;
    assert_eq!((order.amount, extra.balance_amount, extra.order_type), (0, total, 1));
    let package = Package::of(&extra).unwrap();
    assert_eq!((package.volume_gb, package.duration_days), (73, 17));
    assert_eq!(billing::balance(user.id).await?, 500_000 - total);
    assert!(subscription(&user).await?.is_none());

    // The same yes again is the same order.
    let (again, _) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    assert_eq!((again.id, orders().await?), (order.id, 1));
    assert_eq!(billing::balance(user.id).await?, 500_000 - total);

    let before = now();
    panel
        .app
        .post("/api/v1/user/order/checkout")
        .header("Authorization", &session)
        .json(json!({ "trade_no": extra.trade_no }))
        .await
        .assert_ok();
    let sub = subscription(&user).await?.unwrap();
    assert_eq!(sub.quota_bytes, 73 * BYTES_PER_GB);
    assert!((before + 17 * DAY..=now() + 17 * DAY).contains(&sub.expires));
    paid(&order).await?;
    assert_eq!(subscription(&user).await?.unwrap().expires, sub.expires);

    // It stays that order when it has been delivered, the quote is long over and prices are others.
    exchange::set_manual(Some(90_000)).await?;
    panel.app.travel(2.hours());
    let (later, _) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    assert_eq!((later.id, orders().await?), (order.id, 1));
    Ok(())
}

#[laravel::test]
async fn a_quote_is_good_for_its_customer_and_fifteen_minutes(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let (_, other) = customer(500_000).await?;
    let quote = panel.quote(&session, json!({})).await;
    let foreign = panel.buy(&other, "saveCustom", &quote, json!({})).await;
    foreign.assert_status(422);
    assert_eq!(foreign.json()["code"], "custom_invalid_quote");
    let token = quote["quote_token"].as_str().unwrap();
    for wrong in [format!("{token}x"), crypt::encrypt_string("{}").unwrap(), String::new()] {
        panel
            .buy(&session, "saveCustom", &json!({ "quote_token": wrong }), json!({}))
            .await
            .assert_status(422);
    }
    panel.app.travel(16.minutes());
    let late = panel.buy(&session, "saveCustom", &quote, json!({})).await;
    late.assert_status(409);
    assert_eq!(late.json()["code"], "custom_quote_expired");
    assert_eq!((orders().await?, billing::balance(user.id).await?), (0, 500_000));
    Ok(())
}

#[laravel::test]
async fn nobody_pays_another_price_than_the_one_they_saw(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let mut own = profile(&user).await?;
    update!(own { discount: 10 }).await?;
    let mut coupon = percent_off(10, 1).await?;
    let code = json!({ "coupon_code": coupon.code });
    let quote = panel.quote(&session, code.clone()).await;
    let refused = async |why: &str, code: &Value, expected: &str| {
        let answer = panel.buy(&session, "saveCustom", &quote, code.clone()).await;
        assert_eq!(
            (answer.status().as_u16(), &answer.json()["code"]),
            (409, &json!(expected)),
            "{why}"
        );
    };

    refused("the code is missing", &json!({}), "custom_quote_changed").await;
    put_into_wallet(&user, -500_000, "spent").await?;
    refused("the wallet is empty", &code, "custom_quote_changed").await;
    put_into_wallet(&user, 500_000, "back").await?;
    update!(own { discount: 20 }).await?;
    refused("another discount", &code, "custom_quote_changed").await;
    update!(own { discount: 10 }).await?;
    update!(coupon { value: 20_i64 }).await?;
    refused("another coupon value", &code, "custom_quote_changed").await;
    update!(coupon {
        value: 10_i64,
        used_count: 1,
    })
    .await?;
    refused("the coupon is used up", &code, "custom_quote_changed").await;
    update!(coupon { used_count: 0 }).await?;

    let mut extra = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?.unwrap();
    update!(extra {
        capacity_limit: Some(10),
    })
    .await?;
    refused("the reference has a limit now", &code, "custom_price_changed").await;
    update!(extra {
        capacity_limit: None::<i32>,
        month_price: Some(99_000_i64),
    })
    .await?;
    refused("the reference has another price", &code, "custom_price_changed").await;
    update!(extra {
        month_price: Some(89_000_i64),
    })
    .await?;
    exchange::set_manual(Some(61_000)).await?;
    refused("the dollar has moved", &code, "custom_price_changed").await;
    exchange::set_manual(Some(60_000)).await?;

    assert_eq!((orders().await?, coupon.used_count), (0, 0));
    assert_eq!(billing::balance(user.id).await?, 500_000);
    // With everything back as it was the quote is good again.
    panel.buy(&session, "saveCustom", &quote, code).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn code_and_own_discount_come_off_the_full_price(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let mut own = profile(&user).await?;
    update!(own { discount: 10 }).await?;
    let coupon = percent_off(20, 1).await?;
    let code = json!({ "coupon_code": coupon.code });
    let quote = panel.quote(&session, code.clone()).await;
    let tariff = quote["tariff_amount"].as_i64().unwrap();
    assert_eq!(
        quote["discount_amount"].as_i64().unwrap(),
        (tariff as f64 * 0.3).round() as i64
    );
    let (order, extra) = panel
        .order(
            &session,
            "saveCustom",
            &quote,
            json!({ "coupon_code": coupon.code, "use_wallet": false }),
        )
        .await?;
    assert_eq!(Some(order.amount), quote["total_amount"].as_i64());
    assert_eq!(
        (extra.balance_amount, extra.discount_amount),
        (0, tariff - order.amount)
    );
    assert_eq!(billing::balance(user.id).await?, 500_000);
    assert_eq!(Coupon::find_or_fail(coupon.id).await?.used_count, 1);
    Ok(())
}

#[laravel::test]
async fn a_code_for_one_plan_or_period_is_not_for_any_amount_of_traffic(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (_, session) = customer(500_000).await?;
    let mut coupon = percent_off(50, 1).await?;
    let everything = json!({ "volume_gb": 1024, "duration_days": 365, "coupon_code": coupon.code });
    for (plans, periods) in [
        (format!("[\"{}\"]", plan.id), "[]"),
        ("[]".into(), r#"["month_price"]"#),
    ] {
        update!(coupon {
            limit_plan_ids: &plans,
            limit_period: periods,
        })
        .await?;
        panel.post_quote(&session, everything.clone()).await.assert_status(422);
    }
    Ok(())
}

#[laravel::test]
async fn an_open_order_and_a_full_queue_are_seen_before_the_wallet(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    has_plan(&user, &plan, now() + 20 * DAY).await?;
    let quote = panel.quote(&session, json!({})).await;
    assert_eq!(quote["will_reserve"], true);
    for _ in 0..10 {
        create!(ReservedPlan {
            user_id: user.id,
            plan_id: plan.id as i64,
            period: "month_price",
            quota_bytes: 0_i64,
            duration_days: 0_i32,
            status: 0_i32,
        })
        .await?;
    }
    let full = panel.buy(&session, "saveCustom", &quote, json!({})).await;
    assert!(full.status().is_client_error());
    // Whoever has a full queue can still buy for somebody else.
    let gift = panel.quote(&session, json!({ "is_gift": true })).await;
    assert_eq!(
        (&gift["will_reserve"], &gift["purpose"]),
        (&json!(false), &json!("gift"))
    );
    let (order, _) = panel
        .order(&session, "saveCustomGift", &gift, json!({ "use_wallet": false }))
        .await?;

    ReservedPlan::query()
        .filter(ReservedPlan::user_id.eq(user.id))
        .delete()
        .await?;
    let waiting = panel.buy(&session, "saveCustom", &quote, json!({})).await;
    waiting.assert_status(409);
    assert_eq!(waiting.json()["code"], "pending_order");
    assert_eq!(billing::balance(user.id).await?, 500_000);

    commerce::cancel_order_by_id(user.id, order.id, false).await?;
    panel.buy(&session, "saveCustom", &quote, json!({})).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn a_package_waits_for_the_current_plan_and_then_runs_its_days(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    has_plan(&user, &plan, now() + 20 * DAY).await?;
    let quote = panel.quote(&session, json!({})).await;
    let (order, extra) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    assert_eq!(extra.order_type, 3);
    paid(&order).await?;
    let current = subscription(&user).await?.unwrap();
    assert_eq!((current.plan_id, current.quota_bytes), (plan.id, 100 * BYTES_PER_GB));

    // What the app shows about it: the package, never the hidden plan or the raw note.
    let fetched = panel
        .app
        .get("/api/v1/user/order/fetch")
        .header("Authorization", &session)
        .await
        .json()["data"][0]
        .clone();
    let detail = panel
        .app
        .get(format!("/api/v1/user/order/detail?trade_no={}", extra.trade_no))
        .header("Authorization", &session)
        .await
        .json()["data"]
        .clone();
    for shown in [&fetched, &detail] {
        assert_eq!(shown["is_custom"], true);
        assert_eq!(shown["custom_volume_gb"], 73);
        assert_eq!(shown["custom_duration_days"], 17);
        assert_eq!(shown["plan"]["transfer_enable"], 73);
        assert!(shown.get("custom_snapshot").is_none());
    }
    let queue = panel
        .app
        .get("/api/v1/user/reserved")
        .header("Authorization", &session)
        .await;
    queue.assert_ok();
    assert_eq!(queue.json()["data"][0]["custom_volume_gb"], 73);
    assert_eq!(queue.json()["data"][0]["custom_duration_days"], 17);

    // The plan it was priced by is gone by then; what was paid for is not.
    PlanExtra::query()
        .filter(PlanExtra::plan_id.eq(plan.id))
        .delete()
        .await?;
    panel.app.travel((21 * 24).hours());
    let before = now();
    assert_eq!(delivery::activate_due().await?, 1);
    let sub = subscription(&user).await?.unwrap();
    assert_eq!(sub.quota_bytes, 73 * BYTES_PER_GB);
    assert!((before + 17 * DAY..=now() + 17 * DAY).contains(&sub.expires));
    assert_eq!(delivery::activate_due().await?, 0);
    assert_eq!(subscription(&user).await?.unwrap().expires, sub.expires);

    let shown = panel
        .app
        .get("/api/v1/user/getSubscribe")
        .header("Authorization", &session)
        .await
        .json()["data"]
        .clone();
    assert_eq!(shown["plan"]["is_custom"], true);
    assert_eq!(shown["plan"]["transfer_enable"], 73);
    assert_eq!(shown["reset_day"], Value::Null, "one allowance for the whole time");
    Ok(())
}

#[laravel::test]
async fn the_smallest_and_the_largest_package_are_delivered(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    for (volume, days) in [(1, 1), (1024, 365)] {
        let (user, session) = customer(5_000_000).await?;
        let quote = panel
            .quote(&session, json!({ "volume_gb": volume, "duration_days": days }))
            .await;
        let (order, _) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
        let before = now();
        paid(&order).await?;
        let sub = subscription(&user).await?.unwrap();
        assert_eq!(sub.quota_bytes, volume * BYTES_PER_GB);
        assert!((before + days * DAY..=now() + days * DAY).contains(&sub.expires));
    }
    let templates = PlanExtra::query()
        .filter(!PlanExtra::custom_key.is_null())
        .count()
        .await?;
    assert_eq!(templates, 1);
    Ok(())
}

/// A package is one lot of traffic: nothing of it is taken off the price of the next plan.
#[laravel::test]
async fn a_package_is_no_credit_towards_a_plan(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let quote = panel.quote(&session, json!({})).await;
    let (order, _) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    paid(&order).await?;
    let mut sub = subscription(&user).await?.unwrap();
    update!(sub {
        used_bytes: sub.quota_bytes - 1,
    })
    .await?;
    let next = Tariff {
        prices: vec![("month_price", 150_000)],
        ..Tariff::default()
    }
    .make()
    .await?;
    let bought = panel
        .app
        .post("/api/v1/user/order/save")
        .header("Authorization", &session)
        .json(json!({ "plan_id": next.id, "period": "month_price", "use_wallet": false }))
        .await;
    bought.assert_ok();
    let trade_no = bought.json()["data"].as_str().unwrap().to_owned();
    let extra = OrderExtra::first_where(OrderExtra::trade_no.eq(&trade_no))
        .await?
        .unwrap();
    assert_eq!(Order::find_or_fail(extra.order_id).await?.amount, 150_000);
    assert_eq!((extra.surplus_amount, extra.refund_amount), (0, 0));
    Ok(())
}

#[laravel::test]
async fn money_for_a_cancelled_package_goes_back_once(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(10_000).await?;
    let quote = panel.quote(&session, json!({})).await;
    let (order, _) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    assert!(order.amount > 0);
    assert_eq!(billing::balance(user.id).await?, 0);
    commerce::cancel_order_by_id(user.id, order.id, false).await?;
    assert_eq!(billing::balance(user.id).await?, 10_000);
    paid(&order).await?;
    paid(&order).await?;
    assert_eq!(billing::balance(user.id).await?, 10_000 + order.amount);
    assert!(subscription(&user).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn staff_do_not_buy_with_the_money_they_sell_with(app: Application) -> laravel::Result<()> {
    let (panel, _) = Panel::selling(app).await?;
    let (user, session) = customer(500_000).await?;
    let mut staff = profile(&user).await?;
    update!(staff { is_staff: true }).await?;
    let quote = panel.quote(&session, json!({})).await;
    assert_eq!(
        (&quote["wallet_balance"], &quote["wallet_eligible"]),
        (&json!(500_000), &json!(false))
    );
    assert_eq!(
        (&quote["balance_amount"], &quote["payable_amount"]),
        (&json!(0), &quote["total_amount"])
    );
    let (order, extra) = panel.order(&session, "saveCustom", &quote, json!({})).await?;
    assert_eq!(
        (Some(order.amount), extra.balance_amount),
        (quote["total_amount"].as_i64(), 0)
    );
    assert_eq!(billing::balance(user.id).await?, 500_000);
    Ok(())
}

// ── As a gift ──

#[laravel::test]
async fn a_gift_costs_its_full_price_and_is_not_the_buyers(app: Application) -> laravel::Result<()> {
    let (panel, plan) = Panel::selling(app).await?;
    let (buyer, session) = customer(500_000).await?;
    let mut own = profile(&buyer).await?;
    update!(own { discount: 90 }).await?;
    has_plan(&buyer, &plan, now() + 20 * DAY).await?;
    let gift = json!({ "is_gift": true });

    let coupon = percent_off(100, 1).await?;
    panel
        .post_quote(&session, json!({ "is_gift": true, "coupon_code": coupon.code }))
        .await
        .assert_status(422);
    let personal = panel.quote(&session, json!({})).await;
    let quote = panel.quote(&session, gift).await;
    assert_eq!(quote["tariff_amount"], quote["total_amount"]);
    assert_eq!(
        (&quote["discount_amount"], &quote["is_gift"]),
        (&json!(0), &json!(true))
    );
    assert!(personal["total_amount"].as_i64() < quote["total_amount"].as_i64());

    // A quote for oneself is not one for a gift, nor the other way round.
    for (route, quote) in [("saveCustomGift", &personal), ("saveCustom", &quote)] {
        let answer = panel.buy(&session, route, quote, json!({})).await;
        answer.assert_status(422);
        assert_eq!(answer.json()["code"], "custom_invalid_quote");
    }
    panel
        .buy(
            &session,
            "saveCustomGift",
            &quote,
            json!({ "coupon_code": coupon.code }),
        )
        .await
        .assert_status(409);
    assert_eq!(
        (orders().await?, Coupon::find_or_fail(coupon.id).await?.used_count),
        (0, 0)
    );

    let (order, extra) = panel
        .order(&session, "saveCustomGift", &quote, json!({ "is_gift": false }))
        .await?;
    assert!(extra.is_gift);
    assert_eq!((extra.order_type, extra.gift_code.as_deref()), (8, None));
    paid(&order).await?;
    paid(&order).await?;
    let extra = OrderExtra::first_where(OrderExtra::order_id.eq(order.id))
        .await?
        .unwrap();
    let code = extra.gift_code.unwrap();
    assert!(code.len() == 64 && code.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)));
    assert_eq!(Coupon::query().filter(Coupon::is_gift.eq(true)).count().await?, 1);
    let sub = subscription(&buyer).await?.unwrap();
    assert_eq!((sub.plan_id, sub.quota_bytes), (plan.id, 100 * BYTES_PER_GB));
    assert_eq!(ReservedPlan::query().count().await?, 0);

    // The code buys no other package, and no more traffic.
    let (friend, friends) = customer(12_345).await?;
    panel
        .post_quote(&friends, json!({ "volume_gb": 1024, "coupon_code": code }))
        .await
        .assert_status(422);

    // Whoever gets it receives what was paid for, whatever packages cost by now.
    settings::set(SETTING, "").await?;
    let mut access = PlanExtra::first_where(PlanExtra::plan_id.eq(plan.id)).await?.unwrap();
    update!(access { show: false }).await?;
    let before = now();
    let answer = panel
        .app
        .post("/api/v1/user/redeemgiftcard")
        .header("Authorization", &friends)
        .json(json!({ "giftcard": code }))
        .await;
    answer.assert_ok();
    let redemption = &answer.json()["redemption"];
    assert_eq!(
        (&redemption["status"], &redemption["is_custom"]),
        (&json!("active"), &json!(true))
    );
    assert_eq!(
        (&redemption["volume_gb"], &redemption["duration_days"]),
        (&json!(73), &json!(17))
    );
    let sub = subscription(&friend).await?.unwrap();
    assert_eq!(sub.quota_bytes, 73 * BYTES_PER_GB);
    assert!((before + 17 * DAY..=now() + 17 * DAY).contains(&sub.expires));
    assert_eq!(profile(&friend).await?.group_id, Some(1));
    assert_eq!(billing::balance(friend.id).await?, 12_345);
    let (_, somebody) = customer(0).await?;
    assert!(
        giftcards::redeem(auth_user(&somebody).await?, &code).await.is_err(),
        "one code, one use"
    );
    Ok(())
}

async fn auth_user(session: &str) -> laravel::Result<u64> {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", session.parse().unwrap());
    Ok(auth_api::authenticate(&headers, None).await?.user.id)
}

// ── The website ──

#[laravel::test]
async fn the_website_sells_and_sets_up_packages_too(app: Application) -> laravel::Result<()> {
    let panel = Panel::new(app).await?;
    let plan = Tariff::default().make().await?;
    let admin = User::first_where(User::id.eq(auth_user(&panel.admin).await?))
        .await?
        .unwrap();
    let page = panel.settings().await;
    let post = |configuration: Value| {
        json!({
            "settings_revision": page["settings_revision"],
            "source_revision": page["source_revision"],
            "configuration": configuration,
        })
    };
    // A refusal is shown on the page.
    panel
        .app
        .post("/admin/plans/custom")
        .acting_as(&admin)
        .json(post(form(true, &[])))
        .await
        .assert_redirect();
    assert!(settings::get(SETTING).await?.is_none());
    panel
        .app
        .post("/admin/plans/custom")
        .acting_as(&admin)
        .json(post(form(true, &[(&plan, &["month_price"])])))
        .await
        .assert_redirect();
    assert_eq!(panel.settings().await["configuration"]["enabled"], true);

    let (user, session) = customer(500_000).await?;
    let revision = panel.catalogue(&session).await["pricing_revision"].clone();
    let order = |revision: Value| json!({ "volume_gb": 50, "duration_days": 30, "pricing_revision": revision });
    panel
        .app
        .post("/invites/custom-order")
        .acting_as(&user)
        .json(order(json!("a".repeat(64))))
        .await
        .assert_redirect_to("/invites");
    assert_eq!(orders().await?, 0);
    panel
        .app
        .post("/invites/custom-order")
        .acting_as(&user)
        .json(order(revision))
        .await
        .assert_redirect();
    let sub = subscription(&user).await?.unwrap();
    assert_eq!(sub.quota_bytes, 50 * BYTES_PER_GB);
    Ok(())
}
