use app::{
    models::{Plan, PlanExtra, Setting, Subscription, User, UserProfile},
    services::{
        access, billing, commerce,
        delivery::{self, Lasts, Terms},
        php_import::{self, Options, Report},
        protocols,
    },
};
use laravel::testing::prelude::*;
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
    assert_eq!(protocols::eligible_users_for_node(&node).await?.len(), 1);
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
        why.contains("این پنل خالی نیست (users: 1)") && why.contains("--replace"),
        "{why}"
    );
    assert_eq!(Plan::query().count().await?, 0);

    // Emptied first, when that is asked for; a dry run empties nothing.
    let replace = |dry_run| Options { dry_run, replace: true };
    dump.bring(replace(true)).await?;
    assert_eq!((User::query().count().await?, Plan::query().count().await?), (1, 0));
    let report = dump.bring(replace(false)).await?;
    assert!(report.text().contains("users: 1"), "{}", report.text());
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
        let users = protocols::eligible_users_for_node(&node).await?;
        assert_eq!(users.len(), usize::from(node.node.name == "Override"));
        protocols::record_node_push(&node, None, &reports).await?;
    }
    assert_eq!(Subscription::find_or_fail(sub.id).await?.used_bytes, 50);
    Ok(())
}
