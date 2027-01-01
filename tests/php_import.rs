use app::{
    models::{Plan, PlanExtra, Setting, Subscription, User, UserProfile},
    services::{
        access, billing, calendar, commerce,
        delivery::{self, Lasts, Terms},
        gifts::FixedGift,
        nodes,
        php_import::{self, Options, Report},
        products, protocols, settings,
    },
};
use laravel::{
    crypt::{Cipher, Encrypter},
    db::{self, AssertSqlSafe},
    testing::prelude::*,
};
use serde_json::{Map, Value};
use std::{fs, path::PathBuf};

const FOR_GOOD: Options = Options {
    dry_run: false,
    replace: false,
};

/// A file of `scripts/export_php_irboard.py`.
struct Export(PathBuf);

impl Export {
    /// `panel` has what stands in the first line beside the tables, which are given as lists of rows. A column a row
    /// does not name is as good as NULL.
    fn new(panel: &Value, tables: &Value) -> Self {
        let mut head = json!({"irboard": "php-export", "version": 3, "exported_at": 1_790_000_000, "left_out": []});
        for (part, value) in panel.as_object().unwrap() {
            head[part] = value.clone();
        }
        let mut lines = vec![head.to_string()];
        let mut counts = Map::new();
        for (table, rows) in tables.as_object().unwrap() {
            let rows = rows.as_array().unwrap();
            counts.insert(table.clone(), rows.len().into());
            lines.extend(
                rows.iter()
                    .map(|row| format!("{{\"table\":\"{table}\",\"row\":{row}}}")),
            );
        }
        lines.push(json!({ "end": counts }).to_string());
        Self::of(&(lines.join("\n") + "\n"))
    }

    fn of(text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("irboard-import-{}.jsonl", uuid::Uuid::new_v4()));
        fs::write(&path, text).unwrap();
        Self(path)
    }

    async fn bring(&self, options: Options) -> laravel::Result<Report> {
        Box::pin(php_import::run(&self.0, options)).await
    }
}

/// A row of `v2_user`. `but` has what is not as with everybody.
fn account(id: u64, but: &Value) -> Value {
    let mut row = json!({"id": id, "email": format!("customer{id}@example.org"), "password": "x", "balance": 0,
        "uuid": format!("{id:08}-0000-4000-8000-000000000000"), "token": format!("token-{id}"), "group_id": 1,
        "plan_id": 2, "transfer_enable": 1000, "u": 10, "d": 20, "expired_at": 4_000_000_000_i64, "banned": 0,
        "created_at": 1_700_000_000, "updated_at": 1_700_000_500});
    for (column, value) in but.as_object().unwrap() {
        row[column] = value.clone();
    }
    row
}

/// The rows of a table, each as the list of these columns, in the order of its first column.
async fn rows(table: &str, columns: &str) -> laravel::Result<Value> {
    let query = format!("SELECT json_group_array(json_array({columns})) FROM (SELECT * FROM {table} ORDER BY 1)");
    let rows = db::default_connection()?.query(AssertSqlSafe(query)).scalar::<String>();
    Ok(serde_json::from_str(&rows.await?.unwrap_or_default())?)
}

/// The number the next row of a table gets.
async fn next(table: &str) -> laravel::Result<i64> {
    let last = db::query!("SELECT seq FROM sqlite_sequence WHERE name = {table}").scalar::<i64>();
    Ok(last.await?.unwrap_or(0) + 1)
}

impl Drop for Export {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[laravel::test]
async fn imported_permanent_subscription_keeps_usage_and_group(_app: Application) -> laravel::Result<()> {
    let dump = Export::new(
        &json!({}),
        &json!({
            "v2_plan": [{"id": 15, "name": "Permanent", "group_id": 92, "renew": 0, "onetime_price": 3000,
                "transfer_enable": 5}],
            "v2_server_group": [{"id": 92, "name": "Test"}],
            "v2_server_route": [{"id": 77, "remarks": "Example", "match": "[]", "action": "block"}],
            "v2_server_vless": [{"id": 777, "name": "Test", "host": "example.org", "port": "443", "server_port": 443,
                "group_id": "[\"92\"]", "route_id": "[77]", "rate": "1", "show": 1, "network": "tcp", "tls": 0}],
            "v2_user": [{"id": 31, "email": "import@example.org", "uuid": "0d4ee4a5-6a25-4b43-9f2f-92ba3e1b5d10",
                "token": "0123456789abcdef0123456789abcdef", "password": "x", "plan_id": 15, "group_id": 92,
                "balance": -90, "device_limit": 4, "auto_renewal": 1, "remind_expire": 1, "remind_traffic": 0,
                "transfer_enable": 5_368_709_120_i64, "expired_at": null, "u": 128, "d": 256}],
        }),
    );
    dump.bring(Options {
        dry_run: true,
        replace: false,
    })
    .await?;
    assert!(User::first_where(User::email.eq("import@example.org")).await?.is_none());
    let report = dump.bring(FOR_GOOD).await?;
    assert_eq!(report.count("v2_server_vless"), 1);
    let user = User::first_where(User::email.eq("import@example.org")).await?.unwrap();
    let profile = UserProfile::first_where(UserProfile::user_id.eq(user.id))
        .await?
        .unwrap();
    let sub = Subscription::first_where(Subscription::user_id.eq(user.id))
        .await?
        .unwrap();
    let extra = PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id))
        .await?
        .unwrap();
    let node = protocols::load_full_nodes().await?.pop().unwrap();
    assert_eq!(extra.group_id, profile.group_id);
    // Everything keeps its number.
    assert_eq!((user.id, sub.plan_id, profile.group_id), (31, 15, Some(92)));
    assert_eq!(
        (node.node.id, node.group_ids(), node.route_ids()),
        (777, vec![92], vec![77])
    );
    assert_eq!(nodes::users::of(&node).await?.accounts.len(), 1);
    assert_eq!(profile.device_limit, 4);
    assert!(profile.auto_renewal && profile.remind_expire && !profile.remind_traffic);
    assert!(!extra.renew);
    assert_eq!(billing::balance(user.id).await?, -90);
    assert_eq!(sub.used_bytes, 384);
    assert!(access::active(&sub));
    assert!(!delivery::wait_for_plan(&sub));
    let terms = Terms {
        plan_id: sub.plan_id,
        quota_bytes: 1024,
        lasts: Lasts::Forever,
        group_id: profile.group_id,
        device_limit: 4,
        speed_limit: 0,
        carry_over_days: false,
    };
    let next = delivery::apply(user.id, &terms, false, laravel::now().timestamp().as_second()).await?;
    assert_eq!(next.expires, 0);
    assert_eq!(next.quota_bytes, sub.quota_bytes - 384 + 1024);
    assert_eq!(next.used_bytes, 0);
    Ok(())
}

/// PHP Irboard took over panels with other ways to keep a password, and renews them when somebody logs in.
#[laravel::test]
async fn customers_log_in_with_the_password_they_have(app: Application) -> laravel::Result<()> {
    let bcrypt = laravel::hash::make("LegacySecret#2026").await?;
    let account = |id: u64, password: &str, algorithm: Value, salt: Value| {
        json!({"id": id, "email": format!("Old{id}@Example.org"), "password": password, "password_algo": algorithm,
            "password_salt": salt, "uuid": uuid::Uuid::new_v4(), "token": format!("token-{id}"), "balance": 75_000,
            "transfer_enable": 0, "created_at": 1_700_000_000, "updated_at": 1_700_000_000})
    };
    let dump = Export::new(
        &json!({}),
        &json!({"v2_user": [
            account(1, &bcrypt.as_str().replacen("$2b$", "$2y$", 1), Value::Null, Value::Null),
            // md5("LegacySecret#2026"), sha256 of the same, and md5("LegacySecret#2026" + "pepper")
            account(2, "00d04cb2b46dcbbf8770a81945af86fb", json!("md5"), Value::Null),
            account(3, "3b519169bb4528af28827ea020c9c0de499ac159a1b9600a2f77744fa92bb60d", json!("sha256"), Value::Null),
            account(4, "8459148ff4ab6adb14ff786992828def", json!("md5salt"), json!("pepper")),
        ]}),
    );
    dump.bring(FOR_GOOD).await?;
    for id in 1..=4_u64 {
        let email = format!("old{id}@example.org");
        let login = |password: &'static str| {
            app.post("/api/v1/passport/auth/login")
                .json(json!({"email": email, "password": password}))
        };
        login("LegacySecret#2027").await.assert_status(422);
        login("LegacySecret#2026").await.assert_ok();
        let user = User::find_or_fail(id).await?;
        assert!(user.password.as_str().starts_with("$2"), "{}", user.password.as_str());
        login("LegacySecret#2026").await.assert_ok();
        assert_eq!(billing::balance(id).await?, 75_000);
    }
    Ok(())
}

#[laravel::test]
async fn only_an_empty_panel_takes_a_file(_app: Application) -> laravel::Result<()> {
    let plan = json!({"id": 3, "name": "طلایی", "transfer_enable": 40, "month_price": 80_000, "show": 1});
    let dump = Export::new(
        &json!({"config": {"app_name": "پنل قدیم"}}),
        &json!({ "v2_plan": [plan] }),
    );
    let refused = |outcome: laravel::Result<Report>| outcome.expect_err("has to be refused").to_string();

    User::factory().create().await?;
    let why = refused(dump.bring(FOR_GOOD).await);
    assert!(
        why.contains("این پنل خالی نیست (1 حساب)") && why.contains("--replace"),
        "{why}"
    );
    assert_eq!(Plan::query().count().await?, 0);

    // Emptied first, when that is asked for; a dry run empties nothing.
    let replace = |dry_run| Options { dry_run, replace: true };
    dump.bring(replace(true)).await?;
    assert_eq!((User::query().count().await?, Plan::query().count().await?), (1, 0));
    let report = dump.bring(replace(false)).await?;
    assert!(report.text().contains("پاک شد (1 حساب)"), "{}", report.text());
    assert_eq!((User::query().count().await?, Plan::query().count().await?), (0, 1));
    assert_eq!(Plan::find_or_fail(3).await?.name, "طلایی");
    let name = Setting::first_where(Setting::key.eq("app_name")).await?.unwrap();
    assert_eq!(name.value, "پنل قدیم");

    // Files that are no file of this exporter, or only a part of one.
    let whole = fs::read_to_string(&dump.0)?;
    let cut = Export::of(whole.split_inclusive('\n').take(2).collect::<String>().as_str());
    assert!(refused(cut.bring(FOR_GOOD).await).contains("فایل ناقص است"));
    let lost = Export::of(&whole.replace("\"v2_plan\":1", "\"v2_plan\":2"));
    assert!(refused(lost.bring(FOR_GOOD).await).contains("جدول v2_plan باید 2 سطر داشته باشد ولی 1 سطر دارد"));
    let old = Export::of("{\"users\": [], \"plans\": []}\n");
    assert!(refused(old.bring(FOR_GOOD).await).contains("scripts/export_php_irboard.py"));
    Ok(())
}

#[test]
fn reset_days_follow_original_calendar() {
    let seconds = |value: &str| value.parse::<laravel::time::Timestamp>().unwrap().as_second();
    let now = seconds("2024-02-27T12:00:00Z");
    let end = seconds("2024-03-31T12:00:00Z");
    assert_eq!(commerce::reset_days(now, end, 0), Some(2));
    assert_eq!(commerce::reset_days(now, end, 1), Some(2));
    assert_eq!(commerce::reset_days(now, end, 2), None);
    assert_eq!(commerce::reset_days(now, 0, 0), None);
}

#[laravel::test]
async fn imported_group_override_matches_feed_node_and_billing(_app: Application) -> laravel::Result<()> {
    let node = |id: u64, name: &str, group: u64| {
        json!({"id": id, "name": name, "host": format!("{id}.example.org"), "port": "443", "server_port": 443,
            "group_id": format!("[\"{group}\"]"), "rate": "1", "show": 1, "network": "tcp", "tls": 0})
    };
    let dump = Export::new(
        &json!({}),
        &json!({
            "v2_plan": [{"id": 15, "name": "Base", "group_id": 92, "month_price": 2000, "transfer_enable": 5}],
            "v2_server_group": [{"id": 92, "name": "Plan group"}, {"id": 93, "name": "Override"}],
            "v2_server_vmess": [node(1, "Base", 92), node(2, "Override", 93)],
            "v2_user": [{"id": 1, "email": "override@example.org", "password": "x", "token": "t", "plan_id": 15,
                "uuid": "0d4ee4a5-6a25-4b43-9f2f-92ba3e1b5d10", "group_id": 93, "transfer_enable": 1024,
                "expired_at": null}],
        }),
    );
    dump.bring(FOR_GOOD).await?;
    let sub = Subscription::query().first_or_fail().await?;
    let feed = protocols::available_nodes_for_user(sub.user_id, &sub).await?;
    assert_eq!(feed.len(), 1);
    assert_eq!(feed[0].node.name, "Override");
    let reports = std::collections::BTreeMap::from([(sub.user_id, [20, 30])]);
    for node in protocols::load_full_nodes().await? {
        let users = nodes::users::of(&node).await?;
        assert_eq!(users.accounts.len(), usize::from(node.node.name == "Override"));
        protocols::record_node_push(&node, None, &reports).await?;
    }
    // Both nodes' reports count: a node says who used it, not who may.
    assert_eq!(Subscription::find_or_fail(sub.id).await?.used_bytes, 100);
    Ok(())
}

/// What `created_at` and `updated_at` are in the rows of the tests.
const DATES: [(&str, i64); 2] = [("created_at", 1_700_000_000), ("updated_at", 1_700_000_500)];

/// Rows that have `all` in common.
fn each(all: Value, rows: &[Value]) -> Value {
    rows.iter()
        .map(|row| {
            let mut whole = all.clone();
            for (column, value) in DATES {
                whole[column] = value.into();
            }
            for (column, value) in row.as_object().unwrap() {
                whole[column] = value.clone();
            }
            whole
        })
        .collect()
}

#[laravel::test]
async fn orders_keep_their_amounts_and_what_was_sold(_app: Application) -> laravel::Result<()> {
    // Not as this panel would write it: what was agreed on stays as it is, to the letter.
    let package = r#"{"version": 1,"volume_gb":30,"duration_days":45,"price_usd":1.25,"tariff_amount":260000,"exchange_rate":210000,"source_plan_id":2,"access":{"group_id":1,"device_limit":2,"speed_limit":0}}"#;
    let gift = json!({"kind": "fixed_gift", "version": 1, "source_plan_id": 5, "period": "quarter_price",
        "plan": {"name": "ویژه", "transfer_enable": 200, "group_id": 4, "device_limit": 5, "speed_limit": null,
            "reset_traffic_method": 1, "carry_over_days": 1}});
    let order = json!({"is_gift": 0, "plan_id": 2, "type": 1, "period": "month_price", "total_amount": 150_000,
        "status": 3, "commission_status": 0, "commission_balance": 0, "loyalty_points": 0, "loyalty_amount": 0,
        "source": "web", "paid_at": 1_700_000_300});
    let dump = Export::new(
        &json!({}),
        &json!({
            "v2_server_group": each(json!({}), &[json!({"id": 1, "name": "پایه"}),
                json!({"id": 4, "name": "ویژه", "addon_enabled": 1, "price_per_gb": 5000, "addon_note": "سریع"})]),
            "v2_plan": each(json!({"show": 1, "renew": 1, "sort": 3, "transfer_enable": 100}), &[
                json!({"id": 2, "name": "یک‌ماهه", "group_id": 1, "month_price": 150_000, "reset_price": 50_000,
                    "device_limit": 2, "capacity_limit": 50, "carry_over_days": 1, "reset_traffic_method": 1,
                    "content": "متن"}),
                json!({"id": 5, "name": "ویژه", "group_id": 4, "quarter_price": 400_000, "show": 0})]),
            "v2_plan_prices": [{"id": 1, "plan_id": 2, "month_price_usd": "0.72", "last_exchange_rate": 208_000,
                "price_updated_at": "2026-12-31 12:00:00", "updated_at": "2026-12-31 13:00:00"},
                {"id": 2, "plan_id": 80, "month_price_usd": "1", "last_exchange_rate": 100_000,
                "price_updated_at": "2025-01-01 00:00:00"}],
            "v2_payment": each(json!({"enable": 1, "sort": 1, "handling_fee_fixed": null}), &[
                json!({"id": 1, "uuid": "aaaaaaaa", "payment": "Card2Card", "name": "کارت", "config": "{\"min_amount\":\"10000\"}"}),
                json!({"id": 2, "uuid": "bbbbbbbb", "payment": "ZibalPayment", "name": "آنلاین", "config": "{}",
                    "handling_fee_percent": "1.50"}),
                json!({"id": 3, "uuid": "cccccccc", "payment": "AlipayF2F", "name": "قدیمی", "config": "{}"})]),
            "v2_user": [account(3, &json!({"balance": 50_000})),
                account(7, &json!({"invite_user_id": 3, "loyalty_points": 340})),
                account(8, &json!({"invite_user_id": 7}))],
            "v2_coupon": each(json!({"type": 2, "show": 1, "started_at": 1, "ended_at": 2_000_000_000}), &[
                json!({"id": 50, "code": "GIFT-50", "name": "هدیه", "value": 100, "limit_use": 1, "owner_user_id": 3,
                    "limit_plan_ids": "[\"5\"]", "limit_period": "[\"quarter_price\"]"}),
                json!({"id": 51, "code": "OFF10", "name": "ده درصد", "value": 10, "limit_use": 7,
                    "limit_use_with_user": 3}),
                json!({"id": 52, "code": "OFF10", "name": "دوباره", "value": 20, "limit_use": null})]),
            "v2_giftcard": each(json!({"started_at": 1, "ended_at": 2_000_000_000}), &[
                json!({"id": 60, "code": "CARD-A", "name": "شارژ", "type": 1, "value": 50_000, "limit_use": null,
                    "used_user_ids": "[3, 999]"}),
                json!({"id": 61, "code": "CARD-B", "name": "پلن", "type": 5, "value": 30, "plan_id": 5, "limit_use": 2,
                    "used_user_ids": "\"[7]\""})]),
            "v2_order": each(order, &[
                json!({"id": 101, "user_id": 8, "trade_no": "T101", "coupon_id": 51, "discount_amount": 15_000,
                    "payment_id": 2, "callback_no": "cb", "handling_amount": 2500, "invite_user_id": 7,
                    "commission_status": 2, "commission_balance": 15_000, "actual_commission_balance": 15_000}),
                json!({"id": 102, "user_id": 7, "trade_no": "T102", "period": "custom_price", "total_amount": 260_000,
                    "custom_snapshot": package, "exchange_rate": 210_000, "source": "app", "loyalty_points": 100,
                    "loyalty_amount": 10_000}),
                json!({"id": 103, "user_id": 3, "trade_no": "T103", "type": 8, "is_gift": 1, "plan_id": 5,
                    "period": "quarter_price", "custom_snapshot": gift.to_string(), "gift_coupon_id": 50,
                    "gift_code_snapshot": "GIFT-50", "total_amount": 400_000}),
                json!({"id": 105, "user_id": 3, "trade_no": "T105", "type": 9, "plan_id": 0, "period": "deposit"}),
                json!({"id": 106, "user_id": 8, "trade_no": "T106", "status": 0, "paid_at": null, "coupon_id": 51,
                    "balance_amount": 20_000, "loyalty_points": 50, "loyalty_amount": 5000}),
                json!({"id": 107, "user_id": 8, "trade_no": "T107", "status": 0, "paid_at": null}),
                json!({"id": 108, "user_id": 7, "trade_no": "T108", "plan_id": 78, "period": "onetime_price"}),
                json!({"id": 109, "user_id": 7, "trade_no": "T109", "status": 4, "type": 3, "surplus_amount": 120_000,
                    "refund_amount": 3000, "surplus_order_ids": "[101,102]"}),
                json!({"id": 110, "user_id": 999, "trade_no": "T110", "coupon_id": 51})]),
            "v2_reserved_plans": each(json!({"status": 0}), &[
                json!({"id": 1, "user_id": 7, "order_id": 102, "plan_id": 2, "period": "custom_price"}),
                json!({"id": 2, "user_id": 3, "order_id": 103, "plan_id": 5, "period": "quarter_price", "status": 1,
                    "activated_at": 1_700_000_400}),
                json!({"id": 3, "user_id": 8, "order_id": 101, "plan_id": 78, "period": "month_price"})]),
            "payment_tracks": each(json!({"amount": 150_000, "payment_method": "ZibalPayment", "is_used": 0,
                    "created_at": "2026-12-31 00:00:00"}), &[
                json!({"id": 1, "track_id": "900", "order_id": 101, "user_id": 8, "trade_no": "T101", "is_used": 1,
                    "used_at": "2026-12-31 08:30:00"}),
                json!({"id": 2, "track_id": "901", "order_id": 109, "user_id": 7, "trade_no": "T109", "is_used": 1}),
                json!({"id": 3, "track_id": "902", "order_id": 107, "user_id": 8, "trade_no": "T107"})]),
            "v2_card_payments": each(json!({"card_number": "6037", "card_holder": "x", "expires_at": 1_700_003_600}), &[
                json!({"id": 4, "order_id": 105, "user_id": 3, "trade_no": "T105", "expected_amount": 150_123,
                    "actual_amount": 150_123, "status": "verified", "verified_by": 3, "verified_at": 1_700_000_300,
                    "receipt_file_id": "local:card-receipts/4.png", "tracking_number": "123456"}),
                json!({"id": 5, "order_id": 107, "user_id": 8, "trade_no": "T107", "expected_amount": 150_321,
                    "status": "claimed", "claimed_at": 1_700_000_200, "receipt_file_id": "AgACAgQ"})]),
            "v2_commission_log": each(json!({"user_id": 8, "trade_no": "T101", "order_amount": 150_000}), &[
                json!({"id": 1, "invite_user_id": 7, "get_amount": 15_000}),
                json!({"id": 2, "invite_user_id": 3, "get_amount": 7500})]),
            "v2_loyalty_log": [
                {"id": 1, "user_id": 7, "points": 440, "balance": 440, "type": "order", "order_id": 102, "created_at": 1},
                {"id": 2, "user_id": 7, "points": -100, "balance": 340, "type": "pay", "detail": "خرج", "created_at": 2}],
            "v2_reseller_log": [{"id": 1, "staff_id": 3, "user_id": 7, "plan_id": 79, "period": "month_price",
                "original_price": 150_000, "discount": 20, "final_price": 120_000, "description": "تخصیص",
                "created_at": 1}],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;

    let plans = "plan_id, group_id, sort, capacity_limit, device_limit, reset_traffic_method, renew, show, \
        carry_over_days, month_price, quarter_price, reset_price, usd_prices_json, last_exchange_rate, content";
    assert_eq!(
        rows("plan_extras WHERE custom_key IS NULL", plans).await?,
        json!([
            [
                2,
                1,
                3,
                50,
                2,
                1,
                1,
                1,
                1,
                150_000,
                null,
                50_000,
                "{\"month_price\":0.72}",
                208_000,
                "متن"
            ],
            [5, 4, 3, null, null, null, 1, 0, 0, null, 400_000, null, "{}", 0, ""],
        ])
    );
    assert_eq!(
        rows("server_groups", "id, name, addon_enabled, price_per_gb, addon_note").await?,
        json!([[1, "پایه", 0, 0, ""], [4, "ویژه", 1, 5000, "سریع"]])
    );
    // 12:00 in Shanghai, where PHP Irboard keeps its clock.
    let rate: Value = serde_json::from_str(&settings::get("exchange_last_good").await?.unwrap())?;
    assert_eq!((&rate["rate"], &rate["at"]), (&json!(208_000), &json!(1_798_689_600)));
    assert_eq!(
        rows("payments", "id, uuid, payment, name, enable, handling_fee_percent").await?,
        json!([
            [1, "aaaaaaaa", "Card2Card", "کارت", 1, null],
            [2, "bbbbbbbb", "ZibalPayment", "آنلاین", 1, "1.50"],
            [3, "cccccccc", "AlipayF2F", "قدیمی", 0, null],
        ])
    );

    // Orders: the amounts, the state, and the name by which the customer knows them.
    let no_plan = rows("plan_extras WHERE custom_key = 'system_zero_plan'", "plan_id").await?[0][0].clone();
    let orders = rows("orders", "id, user_id, plan_id, name, amount, status").await?;
    assert_eq!(
        orders,
        json!([
            [101, 8, 2, "یک‌ماهه", 150_000, "paid"],
            [102, 7, 2, delivery::PACKAGE_NAME, 260_000, "paid"],
            [103, 3, 5, "ویژه", 400_000, "paid"],
            [105, 3, no_plan, "شارژ کیف پول", 150_000, "paid"],
            [106, 8, 2, "یک‌ماهه", 150_000, "cancelled"],
            [107, 8, 2, "یک‌ماهه", 150_000, "pending"],
            [108, 7, no_plan, "پلن حذف‌شده", 150_000, "paid"],
            [109, 7, 2, "یک‌ماهه", 150_000, "discounted"],
        ])
    );
    let amounts = "order_id, order_type, coupon_id, discount_amount, balance_amount, surplus_amount, refund_amount, \
        surplus_order_ids, loyalty_points, loyalty_amount, payment_id, handling_amount, callback_no, exchange_rate, \
        source, commission_status, commission_balance, invite_user_id, paid_at";
    let amounts = rows(
        "(SELECT * FROM order_extras ORDER BY order_id) WHERE order_id IN (101, 102, 109)",
        amounts,
    );
    let mut amounts = amounts.await?;
    amounts.as_array_mut().unwrap().sort_by_key(|row| row[0].as_i64());
    assert_eq!(
        amounts,
        json!([
            [
                101,
                1,
                51,
                15_000,
                0,
                0,
                0,
                null,
                0,
                0,
                2,
                2500,
                "cb",
                0,
                "web",
                2,
                15_000,
                7,
                1_700_000_300
            ],
            [
                102,
                1,
                null,
                0,
                0,
                0,
                0,
                null,
                100,
                10_000,
                null,
                null,
                null,
                210_000,
                "app",
                0,
                0,
                null,
                1_700_000_300
            ],
            [
                109,
                3,
                null,
                0,
                0,
                120_000,
                3000,
                "[101,102]",
                0,
                0,
                null,
                null,
                null,
                0,
                "web",
                0,
                0,
                null,
                1_700_000_300
            ],
        ])
    );
    let snapshots = rows(
        "order_extras WHERE custom_snapshot IS NOT NULL",
        "order_id, custom_snapshot",
    )
    .await?;
    assert_eq!(snapshots[0], json!([102, package]));
    let sold = FixedGift::read(snapshots[1][1].as_str().unwrap()).unwrap();
    assert_eq!(
        (sold.source_plan_id, sold.quota_gib, sold.name.as_str()),
        (5, 200, "ویژه")
    );

    // Of two unpaid orders the one with a card transfer stays. The other gives back what it held.
    assert!(
        report
            .text()
            .contains("لغو شد، چون همان حساب سفارش تازه‌تری در انتظار داشت (106)")
    );
    assert_eq!(
        (billing::balance(3).await?, billing::balance(8).await?),
        (50_000, 20_000)
    );
    assert_eq!(
        rows("user_profiles", "user_id, loyalty_points").await?,
        json!([[3, 0], [7, 340], [8, 50]])
    );

    // In PHP the limit of a coupon is what is left, 7 here; in this panel it is all uses there can be. A cancelled
    // order does not raise it, but the customer may use the code again.
    let coupons = "id, code, value, limit_use, used_count, limit_use_with_user, limit_plan_ids, limit_period, \
        owner_user_id, is_gift, gift_plan_id, gift_period";
    assert_eq!(
        rows("coupons", coupons).await?,
        json!([
            [
                50,
                "GIFT-50",
                100,
                1,
                0,
                null,
                "[\"5\"]",
                "[\"quarter_price\"]",
                3,
                1,
                5,
                "quarter_price"
            ],
            [51, "OFF10", 10, 10, 3, 3, "[]", "[]", null, 0, null, null],
            [52, "OFF10-52", 20, null, 0, null, "[]", "[]", null, 0, null, null],
        ])
    );
    assert_eq!(
        rows("coupon_usages", "coupon_id, user_id, order_id").await?,
        json!([[51, 8, 101]])
    );
    assert_eq!(
        rows(
            "giftcards",
            "id, code, card_type, value, plan_id, limit_use - used_count, used_count"
        )
        .await?,
        json!([
            [60, "CARD-A", 1, 50_000, null, i32::MAX - 2, 2],
            [61, "CARD-B", 5, 30, 5, 2, 1]
        ])
    );
    assert_eq!(
        rows("giftcard_usages", "giftcard_id, user_id").await?,
        json!([[60, 3], [61, 7]])
    );

    let reserved =
        "user_id, order_id, plan_id, period, quota_bytes, duration_days, custom_snapshot, status, activated_at";
    let gib = 1_073_741_824_i64;
    // A gift is a plan of its own here, which nobody sees.
    let own = "plan_extras WHERE show = 0 AND custom_key IS NOT NULL AND custom_key <> 'system_zero_plan'";
    let gift_plan = rows(own, "plan_id").await?[0][0].clone();
    assert_eq!(
        rows("reserved_plans", reserved).await?,
        json!([
            [7, 102, 2, "custom_price", 30 * gib, 45, package, 0, null],
            [
                3,
                103,
                gift_plan,
                "quarter_price",
                200 * gib,
                90,
                snapshots[1][1],
                1,
                1_700_000_400
            ],
        ])
    );
    assert!(
        report.text().contains("پلن‌های رزرو: 1 مورد پلنش حذف شده است (8)"),
        "{}",
        report.text()
    );

    assert_eq!(
        rows(
            "payment_tracks",
            "track_id, order_id, payment_id, amount, is_used, used_at, status"
        )
        .await?,
        json!([
            ["900", 101, 2, 150_000, 1, 1_798_677_000, "verified"],
            ["901", 109, null, 150_000, 1, null, "expired"],
            ["902", 107, null, 150_000, 0, null, "pending"],
        ])
    );
    let cards = "id, order_id, expected_amount, paid_amount, status, tracking_number, receipt_path, receipt_file_id, \
        claimed_at, verified_by";
    assert_eq!(
        rows("card_payments", cards).await?,
        json!([
            [
                4,
                105,
                150_123,
                150_123,
                "verified",
                "123456",
                "card-receipts/4.png",
                null,
                null,
                3
            ],
            [
                5,
                107,
                150_321,
                null,
                "claimed",
                null,
                null,
                "AgACAgQ",
                1_700_000_200,
                null
            ],
        ])
    );
    assert_eq!(
        rows(
            "commission_logs",
            "invite_user_id, user_id, trade_no, order_amount, get_amount, level"
        )
        .await?,
        json!([[7, 8, "T101", 150_000, 15_000, 1], [3, 8, "T101", 150_000, 7500, 2]])
    );
    assert_eq!(
        rows(
            "loyalty_logs WHERE id < 3",
            "id, user_id, points, balance_after, reason, reference, order_id"
        )
        .await?,
        json!([
            [1, 7, 440, 440, "order", "", 102],
            [2, 7, -100, 340, "pay", "خرج", null]
        ])
    );
    assert_eq!(
        rows(
            "reseller_logs",
            "staff_id, user_id, plan_id, original_price, paid_price, discount_percent, note"
        )
        .await?,
        json!([[3, 7, 79, 150_000, 120_000, 20, "تخصیص"]])
    );

    // What is made from now on gets no number anything old still names: plan 79 is in a reseller's sale, account 999 in
    // the list of those who used a gift card only.
    assert_eq!((next("orders").await?, next("coupons").await?), (110, 53));
    assert!(next("plans").await? > 79 && next("users").await? >= 9);
    Ok(())
}

/// V2bX asks for its node by the kind and the number in its configuration, and both are PHP's.
#[laravel::test]
async fn v2bx_goes_on_with_the_configuration_it_has(app: Application) -> laravel::Result<()> {
    const TOKEN: &str = "0123456789abcdef0123";
    let node = |id: u64, name: &str, port: u16, but: Value| {
        let mut row = json!({"id": id, "name": name, "host": "node.example.org", "port": port.to_string(),
            "server_port": port, "group_id": "[\"1\"]", "rate": "1", "show": 1, "sort": null,
            "created_at": 1_700_000_000 + id, "updated_at": 1_700_000_500});
        for (column, value) in but.as_object().unwrap() {
            row[column] = value.clone();
        }
        row
    };
    let tcp = || json!({"network": "tcp", "tls": 0});
    let dump = Export::new(
        &json!({"config": {"server_token": TOKEN}}),
        &json!({
            "v2_server_group": [{"id": 1, "name": "همه"}],
            "v2_server_route": [{"id": 9, "remarks": "x", "match": "[\"domain:example.org\"]", "action": "block"}],
            "v2_plan": [{"id": 2, "name": "پلن", "group_id": 1, "transfer_enable": 100}],
            "v2_user": [account(3, &json!({}))],
            "v2_server_shadowsocks": [node(1, "ss", 101, json!({"cipher": "aes-256-gcm"}))],
            "v2_server_trojan": [node(1, "trojan", 201, json!({"network": "tcp", "rate": "2.5", "route_id": "[9]"}))],
            "v2_server_vmess": [node(1, "vmess", 301, tcp()), node(2, "vmess relay", 302, json!({"network": "tcp",
                "tls": 0, "parent_id": 1})), node(7, "hidden", 307, json!({"network": "tcp", "tls": 0, "show": 0}))],
            "v2_server_vless": [node(1, "vless", 401, tcp()), node(2, "vless 2", 402, tcp())],
            "v2_server_hysteria": [node(2, "hysteria", 502, json!({"version": 2, "up_mbps": 100, "down_mbps": 100}))],
            "v2_server_anytls": [node(1, "anytls", 601, json!({"server_name": "a.example.org"})),
                node(4, "anytls 4", 604, json!({"server_name": "b.example.org"}))],
            // Nodes that were deleted, of which one is in the statistics only.
            "v2_stat_server": [
                {"id": 1, "server_id": 1, "server_type": "trojan", "u": 5, "d": 6, "record_type": "d",
                    "record_at": 1_700_006_400, "created_at": 1_700_006_400, "updated_at": 1_700_006_400},
                {"id": 2, "server_id": 40, "server_type": "vless", "u": 5, "d": 6, "record_type": "d",
                    "record_at": 1_700_006_400, "created_at": 1_700_006_400, "updated_at": 1_700_006_400}],
            "v2_tunnel_map": [{"server_id": 4, "direct_host": "direct.example.org", "tunnel_ip": "10.1.1.1"},
                {"server_id": 5, "direct_host": "gone.example.org", "tunnel_ip": "10.1.1.2"}],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;
    let ask = |action: &str, kind: &str, number: u64| {
        app.get(format!(
            "/api/v1/server/UniProxy/{action}?node_type={kind}&node_id={number}&token={TOKEN}"
        ))
    };
    let all = [
        ("shadowsocks", 1, 101),
        ("trojan", 1, 201),
        ("vmess", 1, 301),
        ("vmess", 2, 302),
        ("vmess", 7, 307),
        ("vless", 1, 401),
        ("vless", 2, 402),
        ("hysteria", 2, 502),
        ("anytls", 1, 601),
        ("anytls", 4, 604),
    ];
    for (kind, number, port) in all {
        let config = ask("config", kind, number).await;
        config.assert_ok();
        assert_eq!(config.json()["server_port"], port, "{kind} {number}");
        ask("user", kind, number).await.assert_ok();
        // The name V2bX had for vmess once, and the one of Hysteria's second version.
        let other = match kind {
            "vmess" => "v2ray",
            "hysteria" => "hysteria2",
            _ => continue,
        };
        assert_eq!(ask("config", other, number).await.json()["server_port"], port);
    }
    // A number nobody has is refused.
    assert_eq!(db::table("nodes").count().await? as usize, all.len());
    for (kind, number) in [("trojan", 2), ("vless", 7), ("vless", 40)] {
        assert_ne!(ask("config", kind, number).await.status(), 200, "{kind} {number}");
    }

    // Relays follow their node, traffic is counted for the right one at its rate, and the tunnel is that of anytls 4.
    let of =
        |kind: &str, number: u64| format!("(SELECT id FROM nodes WHERE protocol = '{kind}' AND number = {number})");
    let parent = format!(
        "node_extras WHERE node_id = {} AND parent_id = {}",
        of("vmess", 2),
        of("vmess", 1)
    );
    assert_eq!(rows(&parent, "route_ids").await?, json!([["[]"]]));
    let push = |kind: &str| {
        app.post(format!(
            "/api/v1/server/UniProxy/push?node_type={kind}&node_id=1&token={TOKEN}"
        ))
        .json(json!({"3": [100, 200]}))
    };
    push("trojan").await.assert_ok();
    assert_eq!(
        rows("subscriptions", "uploaded, used_bytes").await?,
        json!([[10 + 250, 30 + 750]])
    );
    let traffic = format!("stat_servers WHERE node_id = {}", of("trojan", 1));
    assert_eq!(
        rows(&traffic, "day = 1700006400, uploaded > 5").await?,
        json!([[1, 0], [0, 1]])
    );
    let tunnel = format!("tunnel_maps WHERE node_id = {}", of("anytls", 4));
    assert_eq!(rows(&tunnel, "direct_host").await?, json!([["direct.example.org"]]));
    for left in [
        "آمار روزانهٔ نودها: 1 مورد نودش حذف شده است",
        "تونل‌ها: 1 مورد نودش حذف شده است (5)",
    ] {
        assert!(report.text().contains(left), "{}", report.text());
    }

    // A node made here later is asked for by its id, and gets none that was a number once.
    let new = json!({"name": "new", "host": "n.example.org", "port": 443, "server_port": 443, "group_id": ["1"],
        "network": "tcp", "tls": 0, "rate": 1});
    let new = Box::pin(protocols::save_node("vless", &new)).await?.node;
    assert!(new.id > 40, "{}", new.id);
    assert_eq!(ask("config", "vless", new.id).await.json()["server_port"], 443);
    Ok(())
}

#[laravel::test]
async fn what_two_accounts_share_stays_with_one(_app: Application) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let uuid = |id: u64| format!("{id:08}-0000-4000-8000-000000000000");
    let dump = Export::new(
        &json!({}),
        &json!({
            "v2_server_group": [{"id": 1, "name": "همه"}],
            "v2_plan": [{"id": 2, "name": "پلن", "group_id": 1, "transfer_enable": 100}],
            "v2_user": [
                // Account 1 cannot connect, account 2 has the same UUID and can: nodes know that one.
                account(1, &json!({"uuid": uuid(2), "expired_at": now - 5, "telegram_id": 77})),
                account(2, &json!({"uuid": uuid(2).to_uppercase(), "telegram_id": 77, "email": " Two@Example.org "})),
                account(3, &json!({"email": "TWO@example.org", "token": "token-2", "uuid": ""})),
            ],
            "v2_invite_code": [{"id": 1, "user_id": 1, "code": "abcd", "status": 0, "pv": 3},
                {"id": 2, "user_id": 2, "code": "abcd", "status": 0, "pv": 0},
                {"id": 3, "user_id": 9, "code": "efgh", "status": 0, "pv": 0}],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;
    let text = report.text();
    let emails = rows("users", "id, email").await?;
    assert_eq!(
        emails,
        json!([
            [1, "customer1@example.org"],
            [2, "two@example.org"],
            [3, "3-two@example.org"]
        ])
    );
    let keys = rows("access_keys", "user_id, token, uuid").await?;
    assert_eq!(keys[1], json!([2, "token-2", uuid(2).to_uppercase()]));
    assert_eq!(keys[0][1], "token-1");
    for (at, key) in [(0, 2), (2, 2), (2, 1)] {
        let new = keys[at][key].as_str().unwrap();
        assert!(new.len() >= 32 && new != uuid(2) && new != "token-2", "{keys}");
    }
    assert_eq!(
        rows("user_profiles", "user_id, telegram_id").await?,
        json!([[1, 77], [2, null], [3, null]])
    );
    assert_eq!(
        rows("invite_codes", "user_id, code, pv").await?,
        json!([[1, "abcd", 3]])
    );
    for told in [
        "حساب‌ها: 2 مورد UUID تکراری یا خالی داشت و UUID تازه گرفت (باید لینک اشتراکش را به‌روز کند) \
         (customer1@example.org، 3-two@example.org)",
        "حساب‌ها: 1 مورد ایمیل تکراری یا خالی داشت و شماره‌اش جلوی ایمیل آمد (two@example.org)",
        "حساب‌ها: 1 مورد لینک اشتراک تکراری یا خالی داشت و لینک تازه گرفت (3-two@example.org)",
        "حساب‌ها: 1 مورد تلگرامش به حساب دیگری هم وصل بود و از این حساب جدا شد (two@example.org)",
        "کدهای دعوت: 1 مورد کدش تکراری است (abcd)",
        "کدهای دعوت: 1 مورد حسابش حذف شده است (efgh)",
    ] {
        assert!(text.contains(told), "{told}\n---\n{text}");
    }
    Ok(())
}

/// A node lets everybody in whose group it serves, who has traffic and time. PHP asks for no plan.
#[laravel::test]
async fn nobody_loses_or_wins_time(_app: Application) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let no_plan = |but: Value| {
        let mut row = but;
        row["plan_id"] = Value::Null;
        row
    };
    let dump = Export::new(
        &json!({}),
        &json!({
            "v2_server_group": [{"id": 1, "name": "همه"}],
            "v2_server_vmess": [{"id": 1, "name": "n", "host": "n.example.org", "port": "443", "server_port": 443,
                "group_id": "[\"1\"]", "rate": "1", "show": 1, "network": "tcp", "tls": 0}],
            "v2_plan": [{"id": 2, "name": "پلن", "group_id": 1, "transfer_enable": 100}],
            "v2_user": [
                account(1, &json!({"expired_at": now + 500})),
                account(2, &json!({"expired_at": null})),
                account(3, &json!({"expired_at": 0})),
                account(4, &json!({"expired_at": -7})),
                account(5, &json!({"expired_at": "not a time"})),
                account(6, &no_plan(json!({"expired_at": null}))),
                account(7, &no_plan(json!({"expired_at": now + 500}))),
                account(8, &no_plan(json!({"expired_at": 0}))),
                account(9, &no_plan(json!({"u": 999, "expired_at": null}))),
                account(10, &no_plan(json!({"group_id": null, "expired_at": null}))),
                account(11, &json!({"plan_id": 70, "expired_at": null})),
                account(12, &json!({"banned": 1})),
            ],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;
    let node = protocols::load_full_nodes().await?.pop().unwrap();
    let users = nodes::users::of(&node).await?;
    let mut connected: Vec<u64> = users.accounts.iter().map(|account| account.id).collect();
    connected.sort_unstable();
    assert_eq!(connected, [1, 2, 6, 7, 11]);
    let hidden = rows("plans WHERE name = 'بدون پلن'", "id, enabled").await?[0].clone();
    assert_eq!(hidden[1], 0);
    // Number 70 is that of a deleted plan: no other gets it.
    assert!(hidden[0].as_u64() > Some(70));
    assert_eq!(
        rows("subscriptions", "user_id, plan_id, expires").await?,
        json!([
            [1, 2, now + 500],
            [2, 2, 0],
            [3, 2, 1],
            [4, 2, 1],
            [5, 2, 1],
            [6, hidden[0], 0],
            [7, hidden[0], now + 500],
            [11, hidden[0], 0],
            [12, 2, 4_000_000_000_i64],
        ])
    );
    assert!(
        report
            .text()
            .contains("پلن 70 حذف شده است ولی هنوز حساب‌هایی آن را دارند.")
    );
    // The hidden plan is neither sold nor renewed, and its traffic never starts anew.
    assert_eq!(
        rows(
            "plan_extras WHERE custom_key = 'without_plan'",
            "show, renew, reset_traffic_method"
        )
        .await?,
        json!([[0, 0, 2]])
    );
    Ok(())
}

/// PHP Irboard keeps what it sells under its `APP_KEY`.
const APP_KEY: &str = "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=";

fn sealed(data: &Value) -> String {
    let key = Encrypter::new(APP_KEY, Cipher::Aes256Cbc).unwrap();
    key.encrypt_string(&data.to_string()).unwrap()
}

#[laravel::test]
async fn what_customers_read_and_bought_comes_over(_app: Application) -> laravel::Result<()> {
    let fields = r#"[{"key": "email", "label": "ایمیل"}]"#;
    let day = 1_798_646_400_i64;
    let (song, other) = ("a1".repeat(32), "b2".repeat(32));
    let link = |label: &str, url: &str| json!({"label": label, "type": "link", "url": url});
    let links = json!([
        link("اصلی", "https://example.org/a.apk"),
        link("کانال", "https://t.me/x"),
        link("", "bot_files/x")
    ]);
    let dump = Export::new(
        &json!({
            "env": {"APP_KEY": APP_KEY},
            "streams": {(other.as_str()): "https://cdn.example.org/2.mp3"},
            "store": {
                "categories": [{"id": "android", "title": "اندروید", "apps": [
                    {"id": "v2rayng", "name": "v2rayNG", "description": "d", "icon": "/app-files/i/1.png", "version": "1.9",
                        "size": "20 MB", "downloadUrl": "/app-files/f/1.apk", "urls": {"arm64": "/app-files/f/1a.apk"},
                        "order": 2},
                    {"id": "v2rayng", "name": "the same id", "url": "https://example.org/b.apk", "external": true}]}],
                "banners": [{"title": "تخفیف", "image": "https://example.org/b.png", "link": "https://example.org",
                    "enabled": true, "badge": "نو"}]
            }
        }),
        &json!({
            "v2_server_group": [{"id": 1, "name": "همه"}],
            "v2_plan": [{"id": 2, "name": "پلن", "group_id": 1, "transfer_enable": 100}],
            "v2_user": [account(3, &json!({"telegram_id": 77, "bot_test_count": 2})), account(22, &json!({}))],
            // One account may have several open tickets: an answer opens a closed one again.
            "v2_ticket": each(json!({"user_id": 22, "level": 1, "status": 0, "reply_status": 0}), &[
                json!({"id": 70, "subject": "یک"}), json!({"id": 71, "subject": "دو"}),
                json!({"id": 72, "subject": "سه", "status": 1}), json!({"id": 73, "subject": "x", "user_id": 999})]),
            "v2_ticket_message": each(json!({"user_id": 22}), &[json!({"id": 90, "ticket_id": 70, "message": "سلام"}),
                json!({"id": 91, "ticket_id": 70, "message": "پاسخ", "user_id": 995}),
                json!({"id": 92, "ticket_id": 73, "message": "x"})]),
            "v2_notice": each(json!({}), &[json!({"id": 1, "title": "خبر", "content": "متن", "show": 1,
                "tags": "[\"app\"]", "target_email": "customer3@example.org"})]),
            "v2_knowledge": each(json!({}), &[json!({"id": 4, "language": "fa-IR", "category": "راهنما", "title": "t",
                "body": "b", "sort": 7, "show": 1})]),
            "v2_product": each(json!({"show": 1, "sort": 1, "low_stock": 5}), &[
                json!({"id": 1, "name": "حساب", "category": "apple-id", "price": 250_000, "delivery": "stock",
                    "fields": fields, "per_user_limit": 2, "image": "https://example.org/p.png"}),
                json!({"id": 2, "name": "راهنما", "category": "learn", "price": 50_000, "delivery": "unlimited",
                    "fields": "[]", "content": sealed(&json!({"link": "https://example.org/video"}))})]),
            "v2_product_item": each(json!({"product_id": 1, "status": 0}), &[
                json!({"id": 1, "data": sealed(&json!({"email": "یک"})), "status": 2, "order_id": 104, "sold_at": 9}),
                json!({"id": 2, "data": sealed(&json!({"email": "دو"}))}), json!({"id": 3, "data": "broken"})]),
            "v2_product_delivery": each(json!({}), &[json!({"id": 1, "order_id": 104, "user_id": 3, "product_id": 1,
                "item_id": 1, "status": 1, "data": sealed(&json!({"email": "یک"})), "note": "خوش آمدید",
                "delivered_at": 9})]),
            "v2_order": each(json!({"id": 104, "user_id": 3, "trade_no": "T104", "type": 10, "period": "product",
                "plan_id": 0, "product_id": 1, "total_amount": 250_000, "status": 3, "source": "web"}), &[json!({
                "product_snapshot": r#"{"name":"حساب","category":"apple-id","price":250000,"delivery":"stock"}"#})]),
            "v2_bot_texts": [{"key": "text_help", "value": "کمک"}, {"key": "text_start", "value": "سلام"},
                {"key": "help_android_text", "value": "راهنمای اندروید"}, {"key": "help_android_links",
                "value": links.to_string()}, {"key": "help_android_send_credentials", "value": "1"},
                {"key": "help_ios_text", "value": "راهنمای آیفون"}],
            "v2_bot_channels": [{"id": 1, "channel_id": "@irb", "title": "کانال", "invite_link": "https://t.me/irb",
                "status": 1}, {"id": 2, "channel_id": "-100123", "title": null, "invite_link": null, "status": 0}],
            "v2_music_section": each(json!({}), &[json!({"id": 1, "name": "تازه", "icon": "star", "show": 1,
                "sort": 0, "image": "c/1.jpg"})]),
            "v2_music_track": each(json!({"show": 1}), &[json!({"id": 1, "title": "ترانه", "artist": "خواننده",
                "hash": song, "format": "mp3", "size": 5_000_000, "duration": 215_000, "bitrate": 186, "plays": 50,
                "downloads": 7, "lyrics": "[00:01]لا"}), json!({"id": 2, "title": "Song", "hash": other, "format": "mp3"})]),
            "v2_music_section_track": [{"section_id": 1, "track_id": 2, "sort": 0}, {"section_id": 1, "track_id": 1,
                "sort": 1}, {"section_id": 9, "track_id": 1, "sort": 0}],
            "v2_music_like": [{"user_id": 3, "track_id": 1, "created_at": 1}, {"user_id": 999, "track_id": 1,
                "created_at": 1}],
            "v2_music_download": [{"id": 1, "user_id": 3, "track_id": 1, "day": 20_261_231, "created_at": 1}],
            "v2_music_day": [{"track_id": 1, "day": 20_261_231, "plays": 4, "downloads": 1},
                {"track_id": 77, "day": 20_261_231, "plays": 9, "downloads": 9}],
            "v2_agent_source": each(json!({}), &[json!({"id": 1, "kind": "music", "name": "سایت",
                "address": "https://music.example.org", "enabled": 1, "auto": 0, "every": 360, "per_day": 10,
                "options": "{\"section\":1}"})]),
            "v2_agent_item": each(json!({"source_id": 1, "kind": "music"}), &[json!({"id": 1, "mark": "a",
                "url": "https://music.example.org/a.mp3", "name": "ترانه", "state": "added", "tries": 1, "track_id": 1,
                "data": "{\"artist\":\"خواننده\",\"score\":88}"})]),
            "v2_stat": [{"id": 1, "record_at": day, "record_type": "d", "order_count": 3, "order_total": 9,
                "register_count": 2, "paid_count": 1, "paid_total": 5, "transfer_used_total": "123456789012"},
                {"id": 2, "record_at": day, "record_type": "m", "order_count": 300}],
            // What an account used is counted at the rate of the node, and of all nodes together.
            "v2_stat_user": [
                {"id": 1, "user_id": 3, "server_rate": "1.00", "u": 100, "d": 200, "record_type": "d", "record_at": day},
                {"id": 2, "user_id": 3, "server_rate": "2.50", "u": 10, "d": 21, "record_type": "d", "record_at": day}],
            "v2_stat_user_device": [{"id": 1, "user_id": 3, "record_at": day, "peak": 3, "total": 30, "samples": 20}],
            "v2_user_group": each(json!({}), &[json!({"id": 1, "user_id": 3, "group_id": 1, "is_paid": 1,
                "unbilled_bytes": 55, "expired_at": null})]),
            "v2_user_group_usage": [{"id": 1, "user_id": 3, "group_id": 1, "u": 1000, "d": 2000, "amount": 75,
                "record_at": day, "created_at": day}],
            "v2_user_network": [{"user_id": 3, "device": "0123456789abcdef", "transport": "wifi", "operator": "MCI",
                "mccmnc": "43211", "asn": 197_207, "name": "MCCI", "changed_at": 5, "seen_at": 9}],
            "v2_device_ban": [
                {"id": 1, "batch": "b", "hash": "hwid:c", "user_id": 3, "was_banned": 0, "admin_id": 1, "created_at": 5},
                {"id": 2, "batch": "b", "hash": "hwid:c", "user_id": 999, "was_banned": 1, "admin_id": 1,
                    "created_at": 5}],
            "v2_log": each(json!({}), &[json!({"id": 1, "title": "t", "level": "ERROR", "uri": "/x", "method": "GET",
                "data": "{}"})]),
            "v2_mail_log": each(json!({}), &[json!({"id": 1, "email": "customer3@example.org", "subject": "s",
                "template_name": "mail.default.verify", "error": "550"})]),
            "v2_tutorial": [{"id": 1, "title": "x"}],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;
    assert_eq!(
        rows("tickets", "id, user_id, subject, level, closed").await?,
        json!([[70, 22, "یک", 1, 0], [71, 22, "دو", 1, 0], [72, 22, "سه", 1, 1]])
    );
    assert_eq!(
        rows("ticket_messages", "id, ticket_id, user_id, message").await?,
        json!([[90, 70, 22, "سلام"], [91, 70, 995, "پاسخ"]])
    );
    assert!(
        next("users").await? > 995,
        "nobody new becomes the author of old answers"
    );
    assert_eq!(
        rows("notices", "title, content, show, tags, target_email").await?,
        json!([["خبر", "متن", 1, "[\"app\"]", "customer3@example.org"]])
    );
    assert_eq!(
        rows("knowledge_articles", "id, language, category, sort").await?,
        json!([[4, "fa-IR", "راهنما", 7]])
    );

    // Products: what was sealed in PHP is sealed here, and what its key does not open is told.
    let products = "id, name, price, delivery_mode, fields_json ->> '$[0].key', per_user_limit, low_stock, icon";
    assert_eq!(
        rows("products", products).await?,
        json!([
            [1, "حساب", 250_000, "stock", "email", 2, 5, "https://example.org/p.png"],
            [2, "راهنما", 50_000, "unlimited", null, null, 5, null],
        ])
    );
    let open = async |from: &str| -> laravel::Result<Value> {
        let sealed = rows(from, "sealed").await?[0][0].clone();
        assert!(!sealed.as_str().unwrap().contains("example"));
        Ok(Value::Object(products::open(sealed.as_str())))
    };
    let guide = open("(SELECT unlimited_sealed AS sealed FROM products WHERE id = 2)").await?;
    assert_eq!(guide, json!({"link": "https://example.org/video"}));
    let free = open("(SELECT sealed_data AS sealed FROM product_items WHERE status = 0)").await?;
    assert_eq!(free, json!({"email": "دو"}));
    let given = open("(SELECT sealed_data AS sealed FROM product_deliveries WHERE order_id = 104)").await?;
    assert_eq!(given, json!({"email": "یک"}));
    assert_eq!(rows("product_deliveries", "note").await?, json!([["خوش آمدید"]]));
    let told = "موجودی محصولات: 1 مورد اطلاعاتش با APP_KEY داخل فایل باز نشد (3)";
    assert!(report.text().contains(told), "{}", report.text());
    assert_eq!(rows("orders", "name, amount").await?, json!([["حساب", 250_000]]));

    let android = "راهنمای اندروید\n\nکانال\nhttps://t.me/x";
    assert_eq!(
        rows("bot_texts", "platform, body, download_url").await?,
        json!([
            ["android", android, "https://example.org/a.apk"],
            ["ios", "راهنمای آیفون", null]
        ])
    );
    assert_eq!(settings::get("smartbot_text_help").await?.as_deref(), Some("کمک"));
    assert_eq!(
        rows("bot_channels", "chat_id, title, invite_link, enabled").await?,
        json!([["@irb", "کانال", "https://t.me/irb", 1], ["-100123", "", "", 0]])
    );
    assert_eq!(
        rows("telegram_bot_states", "telegram_id, test_count").await?,
        json!([[77, 2]])
    );

    assert_eq!(
        rows(
            "app_catalog_items",
            "slug, category, category_title, name, icon, download_url, urls_json, sort"
        )
        .await?,
        json!([
            [
                "v2rayng",
                "android",
                "اندروید",
                "v2rayNG",
                "/app-files/i/1.png",
                "/app-files/f/1.apk",
                "{\"arm64\":\"/app-files/f/1a.apk\"}",
                2
            ],
            [
                "v2rayng-2",
                "android",
                "اندروید",
                "the same id",
                null,
                "https://example.org/b.apk",
                "{}",
                99
            ],
        ])
    );
    assert_eq!(
        rows("app_banners", "title, image_url, link_url, show").await?,
        json!([["تخفیف", "https://example.org/b.png", "https://example.org", 1]])
    );
    assert_eq!(
        rows(
            "music_tracks",
            "id, title, artist, hash, size, duration, bitrate, stream_url, play_count, like_count, download_count"
        )
        .await?,
        json!([
            [1, "ترانه", "خواننده", song, 5_000_000, 215_000, 186, null, 50, 1, 7],
            [2, "Song", "", other, 0, 0, 0, "https://cdn.example.org/2.mp3", 0, 0, 0],
        ])
    );
    assert_eq!(
        rows("music_days", "track_id, day, plays, downloads").await?,
        json!([[1, 20_261_231, 4, 1]])
    );
    assert_eq!(
        rows("music_sections", "id, name, icon, image").await?,
        json!([[1, "تازه", "star", "c/1.jpg"]])
    );
    assert_eq!(
        rows("music_section_tracks", "track_id, sort").await?,
        json!([[2, 0], [1, 1]])
    );
    assert_eq!(
        rows("music_downloads", "user_id, track_id, day").await?,
        json!([[3, 1, 20_261_231]])
    );
    assert_eq!(
        rows("agent_sources", "id, kind, address, every, options_json").await?,
        json!([[1, "music", "https://music.example.org", 360, "{\"section\":1}"]])
    );
    assert_eq!(
        rows("agent_items", "source_id, url, state, score, published_ref").await?,
        json!([[1, "https://music.example.org/a.mp3", "accepted", 88, "track:1"]])
    );

    assert_eq!(
        rows("daily_stats", "day, order_count, paid_total, transfer_used_total").await?,
        json!([[day, 3, 5, 123_456_789_012_i64]])
    );
    assert_eq!(
        rows("traffic_logs", "user_id, day, rate, uploaded, downloaded").await?,
        json!([[3, day, "1.00", 100, 200], [3, day, "2.50", 10, 21]])
    );
    assert_eq!(
        rows("stat_user_devices", "day, peak, total_count, samples").await?,
        json!([[day, 3, 30, 20]])
    );
    assert_eq!(
        rows("user_groups", "user_id, group_id, is_paid, unbilled_bytes, expired_at").await?,
        json!([[3, 1, 1, 55, null]])
    );
    assert_eq!(
        rows("user_group_usages", "day, bytes, charged").await?,
        json!([[day, 3000, 75]])
    );
    assert_eq!(
        rows("user_networks", "device_hash, mnc, asn, seen_at").await?,
        json!([["0123456789abcdef", "43211", "197207", 9]])
    );
    assert_eq!(
        rows("device_bans", "hash, banned_user_ids, prior_banned_ids, admin_user_id").await?,
        json!([["hwid:c", "[3,999]", "[999]", 1]])
    );
    assert_eq!(
        rows("audit_logs", "title, level, uri").await?,
        json!([["t", "ERROR", "/x"]])
    );
    assert_eq!(
        rows("mail_logs", "template, error").await?,
        json!([["mail.default.verify", "550"]])
    );
    assert!(report.text().contains("آموزش‌های قدیمی: 1 مورد در نسخهٔ تازه جایی ندارد"));
    Ok(())
}

#[laravel::test]
async fn settings_mean_here_what_they_meant(app: Application) -> laravel::Result<()> {
    let packages =
        r#"{"version": 1, "generation": "ab12", "configuration": {"enabled": false, "classifications": []}}"#;
    let dump = Export::new(
        &json!({
            "config": {"app_name": "پنل من", "app_url": "https://panel.example.org", "try_out_plan_id": 2,
                "commission_rate": "12", "register_limit_by_ip_enable": 1, "email_whitelist_suffix": ["gmail.com", "x.org"],
                "deposit_bounus": ["100000:10000"], "server_token": "0123456789abcdef", "frontend_theme": "v2board",
                "telegram_bot_token": "1:x", "subscribe_path": "/my/links", "stop_register": null},
            "env": {"APP_KEY": APP_KEY, "MAIL_HOST": "mail.example.org", "MAIL_PORT": "465", "MAIL_USERNAME": "me",
                "MAIL_PASSWORD": "pw", "MAIL_ENCRYPTION": "ssl", "MAIL_FROM_ADDRESS": "me@example.org",
                "MAIL_FROM_NAME": "null", "GOOGLE_ID": "gid", "GOOGLE_SECRET": "gs",
                "GOOGLE_REDIRECT_URI": "https://example.org/back", "MIRROR_SYNC_SECRET": "m"},
            "themes": {"v2board": {"custom_html": "<b>x</b>"}}
        }),
        &json!({
            "v2_bot_settings": [{"key": "test_volume", "value": "750"}, {"key": "custom_plan_pricing", "value": packages},
                {"key": "bot_pw:3", "value": "x"}, {"key": "tgfile:a", "value": "x"}],
            "v2_music_setting": [{"name": "daily_limit", "value": "4"}],
            "v2_agent_setting": [{"name": "notify", "value": "0"}, {"name": "last_run", "value": "1"}],
        }),
    );
    let report = dump.bring(FOR_GOOD).await?;
    // 1,790,000,000 is when the file was made.
    let day = calendar::day_start(1_790_000_000).to_string();
    for (key, value) in [
        ("app_name", "پنل من"),
        ("app_url", "https://panel.example.org"),
        ("try_out_plan_id", "2"),
        ("commission_rate", "12"),
        ("register_limit_by_ip_enable", "1"),
        ("server_token", "0123456789abcdef"),
        ("subscribe_path", "/my/links"),
        ("email_host", "mail.example.org"),
        ("email_port", "465"),
        ("email_password", "pw"),
        ("email_from_address", "me@example.org"),
        ("google_client_id", "gid"),
        ("google_client_secret", "gs"),
        ("google_redirect_uri", "https://example.org/back"),
        ("mirror_secret", "m"),
        ("test_volume", "750"),
        ("custom_plan_pricing", packages),
        ("music_daily_limit", "4"),
        ("agent_notify", "0"),
        ("frontend_theme", "default"),
        ("theme_config:v2board", r#"{"custom_html":"<b>x</b>"}"#),
        // What PHP Irboard does without the setting.
        ("currency", "CNY"),
        ("test_duration", "1"),
        ("bot_enabled", "0"),
        // `hash('crc32b', APP_KEY)`
        ("secure_path", "d92c1e36"),
        // PHP has started the traffic of that day's accounts anew: it must not happen twice.
        ("traffic_reset_day", day.as_str()),
    ] {
        assert_eq!(settings::get(key).await?.as_deref(), Some(value), "{key}");
    }
    assert!(settings::get("bot_pw:3").await?.is_none() && settings::get("agent_last_run").await?.is_none());
    for told in [
        "نشانی پنل مدیریت همان /d92c1e36 است.",
        "وب‌هوک ربات تلگرام را پس از انتقال دامنه",
    ] {
        assert!(report.text().contains(told), "{}", report.text());
    }
    // The address of the admin panel works, and nothing else says there is one.
    app.get("/d92c1e36").await.assert_ok();
    Ok(())
}

/// A trial does all of it and leaves nothing, so what it does not complain about will work.
#[laravel::test]
async fn a_trial_leaves_nothing(_app: Application) -> laravel::Result<()> {
    let tables =
        db::query!("SELECT group_concat(name) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%'");
    let tables = tables.scalar::<String>().await?.unwrap();
    let count = async || -> laravel::Result<Vec<u64>> {
        let mut all = Vec::new();
        for table in tables.split(',') {
            all.push(db::table(table).count().await? as u64);
        }
        Ok(all)
    };
    let before = count().await?;
    let dump = Export::new(
        &json!({"config": {"app_name": "x"}}),
        &json!({"v2_plan": [{"id": 2, "name": "پلن", "transfer_enable": 100}], "v2_user": [account(5, &json!({}))]}),
    );
    let trial = dump
        .bring(Options {
            dry_run: true,
            replace: false,
        })
        .await?;
    assert_eq!((trial.count("v2_user"), count().await?), (1, before.clone()));
    // The numbers are free again as well.
    assert_eq!(next("users").await?, 1);
    dump.bring(FOR_GOOD).await?;
    assert_ne!(count().await?, before);
    assert_eq!(next("users").await?, 6);
    Ok(())
}
