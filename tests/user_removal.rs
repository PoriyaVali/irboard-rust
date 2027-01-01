//! An account is deleted together with everything only it could read. What others read stays.

use app::{
    models::{
        Administrator, CardPayment, CommissionLog, MusicUpload, Node, NodeExtra, Order, OrderExtra, Plan, Posting,
        Product, ProductItem, ResellerLog, ServerGroup, Subscription, TelegramBotState, TelegramLinkCode, Ticket,
        TicketMessage, TrafficLog, User, UserProfile,
    },
    services::{
        access, auth_api, content,
        payments::cards::{self, Claim},
        platform, products, protocols, user_removal,
    },
};
use axum::http::HeaderMap;
use laravel::{
    db::{self, AssertSqlSafe},
    hash::PasswordHash,
    model::{create, update},
    storage,
    testing::prelude::*,
};
use std::collections::BTreeMap;

/// Where a deleted account's number stays, and who still reads the row.
const STAYS: [(&str, &str); 14] = [
    // The panel's log, and what a ban of a device had done.
    ("audit_logs", "user_id"),
    ("device_bans", "admin_user_id"),
    // The admin's list of transfers; a receipt is not taken twice.
    ("card_payments", "user_id"),
    ("payment_tracks", "user_id"),
    // What the inviter earned, and the statistics of what was paid out.
    ("commission_logs", "invite_user_id"),
    ("commission_logs", "user_id"),
    ("order_extras", "invite_user_id"),
    // The code of a gift belongs to whoever has it.
    ("coupons", "owner_user_id"),
    // What was handed out, sold, answered, used and charged.
    ("product_deliveries", "user_id"),
    ("reseller_logs", "staff_id"),
    ("reseller_logs", "user_id"),
    ("ticket_messages", "user_id"),
    ("traffic_logs", "user_id"),
    ("user_group_usages", "user_id"),
];

#[derive(db::FromRow, Clone)]
struct Column {
    table_name: String,
    name: String,
    kind: String,
    required: bool,
    parent: Option<String>,
}

/// The columns of every table, with the table a foreign key leads to.
async fn columns() -> laravel::Result<BTreeMap<String, Vec<Column>>> {
    let found: Vec<Column> = db::query!(
        "SELECT t.name AS table_name, c.name AS name, lower(c.type) AS kind, \
             c.\"notnull\" = 1 AND c.dflt_value IS NULL \
                 AND NOT (c.pk = 1 AND lower(c.type) = 'integer') AS required, \
             (SELECT f.\"table\" FROM pragma_foreign_key_list(t.name) AS f WHERE f.\"from\" = c.name) AS parent \
         FROM sqlite_master AS t JOIN pragma_table_info(t.name) AS c \
         WHERE t.type = 'table' AND t.name NOT LIKE 'sqlite_%' AND t.name <> 'users' ORDER BY t.name, c.cid"
    )
    .select_as()
    .await?;
    let mut tables: BTreeMap<String, Vec<Column>> = BTreeMap::new();
    for column in found {
        tables.entry(column.table_name.clone()).or_default().push(column);
    }
    Ok(tables)
}

fn names_an_account(column: &Column) -> bool {
    column.parent.as_deref() == Some("users")
        || matches!(
            column.name.as_str(),
            "user_id" | "invite_user_id" | "owner_user_id" | "staff_id" | "admin_user_id"
        )
}

async fn run(sql: String) -> laravel::Result<()> {
    db::default_connection()?.query(AssertSqlSafe(sql)).statement().await?;
    Ok(())
}

async fn count(table: &str, column: &str, id: u64) -> laravel::Result<i64> {
    let sql = AssertSqlSafe(format!("SELECT count(*) FROM {table} WHERE {column} = {id}"));
    let found = db::default_connection()?.query(sql).scalar::<i64>().await?;
    Ok(found.unwrap_or(0))
}

/// Write a row of `table` whose `about` names the account `who`; every other column that must be
/// filled names an account of its own, a row of the table it refers to (one not taken yet, if there
/// is one), or something nobody else has.
async fn fill(table: &str, columns: &[Column], about: &str, who: u64) -> laravel::Result<()> {
    let mut names = Vec::new();
    let mut values = Vec::new();
    for column in columns {
        let value = if column.name == about {
            who.to_string()
        } else if matches!(column.name.as_str(), "created_at" | "updated_at") {
            "CURRENT_TIMESTAMP".into()
        } else if !column.required {
            continue;
        } else if names_an_account(column) {
            User::factory().create().await?.id.to_string()
        } else if let Some(parent) = &column.parent {
            let taken = format!("SELECT {} FROM {table}", column.name);
            format!("(SELECT id FROM {parent} ORDER BY id IN ({taken}), id LIMIT 1)")
        } else if column.kind.contains("int") {
            who.to_string()
        } else {
            format!("'{table}-{about}-{}-{who}'", column.name)
        };
        names.push(format!("\"{}\"", column.name));
        values.push(value);
    }
    run(format!(
        "INSERT INTO {table} ({}) VALUES ({})",
        names.join(", "),
        values.join(", ")
    ))
    .await
}

#[laravel::test]
async fn every_table_that_names_an_account_is_dealt_with(_app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let gone = User::factory().create().await?;
    let stays = User::factory().create().await?;
    let tables = columns().await?;

    // The rows others refer to come first.
    for table in [
        "plans",
        "server_groups",
        "products",
        "coupons",
        "giftcards",
        "music_tracks",
    ] {
        fill(table, &tables[table], "", 0).await?;
    }
    for table in ["nodes", "orders", "orders", "tickets"] {
        fill(table, &tables[table], "", 0).await?;
    }
    let named: Vec<(&String, &Column)> = tables
        .iter()
        .flat_map(|(table, columns)| columns.iter().map(move |column| (table, column)))
        .filter(|(_, column)| names_an_account(column))
        .collect();
    assert!(named.len() >= 40, "{} columns name an account", named.len());
    for (table, column) in &named {
        for who in [gone.id, stays.id] {
            if count(table, &column.name, who).await? == 0 {
                fill(table, &tables[*table], &column.name, who).await?;
            }
        }
    }

    user_removal::delete_user(admin.id, gone.id).await?;

    assert!(User::find(gone.id).await?.is_none());
    for (table, column) in &named {
        let place = (table.as_str(), column.name.as_str());
        let left = count(table, &column.name, gone.id).await?;
        assert_eq!(left > 0, STAYS.contains(&place), "{place:?}: {left} rows name it");
        let others = count(table, &column.name, stays.id).await?;
        assert!(others > 0, "{place:?} lost another account's row");
    }
    Ok(())
}

/// A hash of nothing in particular: making a thousand of them would take a while.
const HASHED: &str = "$2y$04$aaaaaaaaaaaaaaaaaaaaaeaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Account {
    id: u64,
    jwt: String,
}

async fn account(email: &str) -> laravel::Result<Account> {
    let user = create!(User {
        name: email,
        email,
        password: PasswordHash::from(HASHED),
    })
    .await?;
    auth_api::ensure_profile(user.id).await?;
    auth_api::ensure_access_key(user.id).await?;
    Ok(Account {
        id: user.id,
        jwt: auth_api::issue_session(&user, &HeaderMap::new()).await?.0,
    })
}

/// An order of `amount` for the product or, without one, the plan.
async fn order(
    user_id: u64,
    plan: &Plan,
    product: Option<&Product>,
    status: &str,
    amount: i64,
) -> laravel::Result<Order> {
    let order = create!(Order {
        user_id,
        plan_id: plan.id,
        name: "سفارش",
        amount,
        status,
    })
    .await?;
    create!(OrderExtra {
        order_id: order.id,
        trade_no: &format!("T{user_id}-{}", order.id),
        period: if product.is_some() { "product" } else { "month_price" },
        order_type: if product.is_some() { 10_i32 } else { 1_i32 },
        discount_amount: 0_i64,
        balance_amount: 0_i64,
        surplus_amount: 0_i64,
        refund_amount: 0_i64,
        loyalty_points: 0_i64,
        loyalty_amount: 0_i64,
        is_gift: false,
        product_id: product.map(|product| product.id as i64),
        exchange_rate: 0_i64,
        source: "web",
        commission_status: 0_i32,
        commission_balance: 0_i64,
    })
    .await?;
    Ok(order)
}

/// A transfer for this order that its customer has reported.
async fn transferred(order: &Order, tracking_number: &str) -> laravel::Result<CardPayment> {
    let trade_no = OrderExtra::first_where(OrderExtra::order_id.eq(order.id))
        .await?
        .unwrap()
        .trade_no;
    create!(CardPayment {
        order_id: order.id as i64,
        user_id: order.user_id,
        trade_no: &trade_no,
        expected_amount: order.amount,
        card_number: "6037991122334455",
        card_holder: "Irboard",
        status: "pending",
        duplicate_warning: false,
        expires_at: laravel::now().timestamp().as_second() + 1800,
    })
    .await?;
    let claim = Claim {
        tracking_number: Some(tracking_number),
        ..Claim::default()
    };
    cards::claim(order.user_id, &trade_no, claim).await
}

#[laravel::test]
async fn a_customer_who_used_everything_can_be_deleted(app: Application) -> laravel::Result<()> {
    let admin = account("admin@example.com").await?;
    create!(Administrator { user_id: admin.id }).await?;
    let inviter = account("inviter@example.com").await?;
    let friend = account("friend@example.com").await?;
    let buyer = account("buyer@example.com").await?;
    let plan = create!(Plan {
        name: "Silver",
        quota_gib: 30_i64,
        months: 1_i32,
        price: 150_000_i64,
        enabled: true,
    })
    .await?;
    let day = laravel::now().timestamp().as_second().div_euclid(86_400) * 86_400;

    // Invited, inviting, and known to the bot under two of its tables.
    let mut profile = auth_api::ensure_profile(buyer.id).await?;
    update!(profile {
        invite_user_id: Some(inviter.id as i64),
        telegram_id: Some(7001_i64),
    })
    .await?;
    let mut invited = auth_api::ensure_profile(friend.id).await?;
    update!(invited {
        invite_user_id: Some(buyer.id as i64),
    })
    .await?;
    platform::issue_telegram_link_code(buyer.id).await?;
    create!(TelegramBotState {
        telegram_id: 7001_i64,
        user_id: Some(buyer.id as i64),
        step: "",
        data_json: "{}",
        test_count: 1_i32,
    })
    .await?;

    // On line at a node that was billed by its group, with traffic and a mirror's copy.
    create!(Subscription {
        user_id: buyer.id,
        plan_id: plan.id,
        expires: day + 30 * 86_400,
        quota_bytes: 30 * protocols::BYTES_PER_GB,
        used_bytes: 0_i64,
        uploaded: 0_i64,
    })
    .await?;
    let group = create!(ServerGroup {
        name: "VIP",
        addon_enabled: true,
        price_per_gb: 1_000_i64,
        addon_note: "",
    })
    .await?;
    let node = create!(Node {
        plan_id: plan.id,
        name: "DE",
        protocol: "vless",
        host: "de.example.com",
        port: 443_i32,
        secret_hash: &access::hash("de"),
        enabled: true,
        seen: 0_i64,
    })
    .await?;
    create!(NodeExtra {
        node_id: node.id,
        group_ids: &json!([group.id.to_string()]).to_string(),
        route_ids: "[]",
        rate: "1",
        tags: "[]",
        server_port: 443_i32,
        network: "tcp",
        network_settings: "{}",
        tls: 1_i32,
        tls_settings: "{}",
        encryption: "none",
        encryption_settings: "{}",
        flow: "",
        cipher: "",
        protocol_settings: "{}",
        sort: 0_i32,
        show: true,
        online_count: 0_i32,
        load_status: "{}",
        last_push_at: 0_i64,
        reporter_ip: "",
    })
    .await?;
    create!(app::models::UserGroup {
        user_id: buyer.id,
        group_id: group.id,
        is_paid: true,
        unbilled_bytes: 0_i64,
    })
    .await?;
    create!(Posting {
        user_id: buyer.id,
        amount: 500_000_i64,
        reference: "seed:buyer",
    })
    .await?;
    let online = BTreeMap::from([(buyer.id, vec!["203.0.113.7".to_owned()])]);
    protocols::record_node_alive(node.id, &online).await?;
    let full = protocols::load_full_nodes().await?.remove(0);
    let used = BTreeMap::from([(buyer.id, [protocols::BYTES_PER_GB, protocols::BYTES_PER_GB])]);
    protocols::record_node_push(&full, None, &used).await?;
    platform::build_mirror_snapshots().await?;

    // An upload that was never finished, a paid order with a receipt, and a product held for another.
    let upload = content::begin_music_upload(buyer.id, "song.mp3", "mp3", 1_000).await?;
    content::append_music_piece(&upload.upload_id, b"ID3").await?;
    let paid = order(buyer.id, &plan, None, "pending", 150_000).await?;
    let transfer = transferred(&paid, "12345678").await?;
    cards::verify_full(admin.id, transfer.id).await?;
    create!(CommissionLog {
        invite_user_id: inviter.id,
        user_id: buyer.id,
        trade_no: &transfer.trade_no,
        order_amount: 150_000_i64,
        get_amount: 15_000_i64,
        level: 1_i32,
    })
    .await?;
    let product = create!(Product {
        name: "Account",
        category: "AI",
        description: "",
        price: 90_000_i64,
        delivery_mode: "stock",
        fields_json: "[]",
        low_stock: 3_i32,
        show: true,
        sort: 0_i32,
    })
    .await?;
    let waiting = order(buyer.id, &plan, Some(&product), "pending", 90_000).await?;
    let held = create!(ProductItem {
        product_id: product.id,
        sealed_data: &products::seal([("account".into(), json!("a"))].into_iter().collect())?,
        status: 1_i32,
        order_id: Some(waiting.id as i64),
        reserved_at: Some(day),
    })
    .await?;
    let reported = transferred(&waiting, "87654321").await?;

    // Their ticket, their word in a customer's ticket, and what they were sold by a reseller.
    let ticket = create!(Ticket {
        user_id: buyer.id,
        subject: "Mine",
        level: 1_i32,
        closed: false,
    })
    .await?;
    let theirs = create!(Ticket {
        user_id: friend.id,
        subject: "Yours",
        level: 1_i32,
        closed: false,
    })
    .await?;
    for ticket_id in [ticket.id, theirs.id] {
        create!(TicketMessage {
            user_id: buyer.id,
            ticket_id,
            message: "سلام",
        })
        .await?;
    }
    create!(ResellerLog {
        staff_id: inviter.id,
        user_id: buyer.id,
        plan_id: plan.id as i64,
        period: "month_price",
        original_price: 150_000_i64,
        paid_price: 120_000_i64,
        discount_percent: 20_i32,
        action: "renew",
        note: "",
    })
    .await?;
    let earned = app
        .get("/api/v1/user/invite/fetch")
        .header("Authorization", &inviter.jwt)
        .await
        .json()["data"]["stat"][1]
        .clone();
    assert_eq!(earned, 15_000);

    app.post("/api/v1/admin/user/delUser")
        .header("Authorization", &admin.jwt)
        .json(json!({ "id": buyer.id }))
        .await
        .assert_ok();

    // Nothing of the account is left, and nobody can use what it had.
    assert!(User::find(buyer.id).await?.is_none());
    app.get("/api/v1/user/info")
        .header("Authorization", &buyer.jwt)
        .await
        .assert_status(403);
    assert!(
        Order::query()
            .filter(Order::user_id.eq(buyer.id))
            .first()
            .await?
            .is_none()
    );
    assert!(Ticket::find(ticket.id).await?.is_none());
    assert_eq!(
        TicketMessage::query()
            .filter(TicketMessage::ticket_id.eq(ticket.id))
            .count()
            .await?,
        0
    );
    assert_eq!(
        TelegramLinkCode::query().count().await? + TelegramBotState::query().count().await?,
        0
    );
    assert_eq!(MusicUpload::query().count().await?, 0);
    assert!(
        storage::get(&upload.temp_path).await.is_err(),
        "the unfinished upload is still stored"
    );
    assert_eq!(platform::mirror_export_page(0, 10).await?["total"], 0);
    let held = ProductItem::find(held.id).await?.unwrap();
    assert_eq!(
        (held.status, held.order_id),
        (0, None),
        "what they had not paid is for sale again"
    );
    let friends = UserProfile::first_where(UserProfile::user_id.eq(friend.id))
        .await?
        .unwrap();
    assert_eq!(friends.invite_user_id, None);

    // What others read is still there.
    let invited = app
        .get("/api/v1/user/invite/fetch")
        .header("Authorization", &inviter.jwt)
        .await
        .json();
    assert_eq!(invited["data"]["stat"][0], 0);
    assert_eq!(invited["data"]["stat"][1], 15_000);
    assert_eq!(TrafficLog::query().count().await?, 1);
    let thread = app
        .get(format!("/api/v1/user/ticket/fetch?id={}", theirs.id))
        .header("Authorization", &friend.jwt)
        .await;
    assert_eq!(thread.json()["data"]["message"].as_array().map(Vec::len), Some(1));
    let next = order(friend.id, &plan, None, "pending", 150_000).await?;
    let again = transferred(&next, "12345678").await.unwrap_err();
    assert!(again.to_string().contains("قبلاً استفاده شده"), "{again}");
    // A transfer still waiting for its decision can be closed, not credited to nobody.
    let decided = cards::verify_full(admin.id, reported.id).await.unwrap_err();
    assert!(decided.to_string().contains("حذف شده"), "{decided}");
    cards::reject(admin.id, reported.id, "").await?;

    // The node has not heard of it yet, and every list of the admin opens.
    protocols::record_node_alive(node.id, &online).await?;
    protocols::record_node_push(&full, None, &used).await?;
    for path in [
        "admin/user/fetch",
        "admin/order/fetch",
        "admin/ticket/fetch",
        "admin/card-payment/list",
        "admin/product/deliveries",
        "admin/group-pricing/fetch",
        "admin/group-pricing/usage",
        "admin/device-identity/fetch",
        "admin/device-identity/networks",
        "admin/staff/tree",
        "admin/stat/getOverride",
        "admin/stat/getUserTodayRank",
        "admin/stat/getUserLastRank",
        "staff/reseller/logs",
    ] {
        let page = app
            .get(format!("/api/v1/{path}"))
            .header("Authorization", &admin.jwt)
            .await;
        assert_eq!(page.status(), 200, "{path}: {}", page.text());
    }
    let admin_user = User::find_or_fail(admin.id).await?;
    app.get("/admin/react").acting_as(&admin_user).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn deleting_many_spares_administrators_and_everyone_else(app: Application) -> laravel::Result<()> {
    let admin = account("root@bulk.example.com").await?;
    let second = account("second@bulk.example.com").await?;
    for id in [admin.id, second.id] {
        create!(Administrator { user_id: id }).await?;
    }
    let customer = account("customer@example.com").await?;
    let plan = create!(Plan {
        name: "Silver",
        quota_gib: 30_i64,
        months: 1_i32,
        price: 150_000_i64,
        enabled: true,
    })
    .await?;
    let mut bulk = Vec::new();
    for number in 0..1_010 {
        let user = create!(User {
            name: "Bulk",
            email: &format!("u{number}@bulk.example.com"),
            password: PasswordHash::from(HASHED),
        })
        .await?;
        order(user.id, &plan, None, "paid", 1_000).await?;
        bulk.push(user.id);
    }
    order(customer.id, &plan, None, "paid", 1_000).await?;

    let answer = app
        .post("/api/v1/admin/user/allDel")
        .header("Authorization", &admin.jwt)
        .json(json!({ "filter": [{ "key": "email", "condition": "تقریبی", "value": "@bulk.example.com" }] }))
        .await;
    answer.assert_ok();
    assert_eq!(answer.json()["data"], 1_010);
    let mut left: Vec<u64> = User::query().pluck(User::id).await?;
    left.sort_unstable();
    assert_eq!(left, [admin.id, second.id, customer.id]);
    assert_eq!(Order::query().count().await?, 1);
    assert_eq!(OrderExtra::query().count().await?, 1);

    // Nobody deletes themselves, and the last administrator stays.
    let own = platform::drop_user(admin.id, admin.id).await.unwrap_err();
    assert!(own.to_string().contains("خودتان"), "{own}");
    user_removal::delete_user(admin.id, second.id).await?;
    let last = user_removal::delete_user(0, admin.id).await.unwrap_err();
    assert!(last.to_string().contains("آخرین مدیر"), "{last}");
    let nobody = user_removal::delete_user(admin.id, bulk[0]).await.unwrap_err();
    assert!(nobody.to_string().contains("یافت نشد"), "{nobody}");
    Ok(())
}
