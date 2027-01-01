//! Accounts with everything `v2_user` says about them, and what belongs to an account alone.

use super::{
    Known, NO_ACCOUNT,
    dump::{Dump, Row},
    report::Report,
};
use crate::{
    models::{
        AccessKey, Administrator, DeviceBan, InviteCode, Plan, PlanExtra, Posting, TelegramBotState, User, UserGroup,
        UserNetwork, UserProfile,
    },
    services::{access, old_passwords},
};
use laravel::{
    db::{self, values},
    model::{create, row},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const USERS: &str = "v2_user";

pub async fn bring(dump: &Dump, known: &mut Known, report: &mut Report) -> laravel::Result<()> {
    let keepers = Keepers::find(dump, known.now)?;
    // Where the traffic of an account is booked says when it was last online, once the table has the column.
    let tells_online =
        db::query!("SELECT count(*) > 0 FROM pragma_table_info('subscriptions') WHERE name = 'online_at'")
            .scalar()
            .await?
            .unwrap_or(false);
    let mut plans_missing = HashSet::new();
    let mut without_plan = None;
    let mut rows = dump.rows(USERS)?;
    while let Some(batch) = rows.batch()? {
        let mut users = Vec::with_capacity(batch.len());
        let mut profiles = Vec::with_capacity(batch.len());
        let mut keys = Vec::with_capacity(batch.len());
        let mut subscriptions = Vec::new();
        let mut postings = Vec::new();
        let mut administrators = Vec::new();
        let mut talks = Vec::new();
        for account in &batch {
            let id = account.id("id");
            let (created_at, updated_at) = (account.stamp("created_at"), account.stamp("updated_at"));
            let mut email = email(account);
            if keepers.emails.get(&email) != Some(&id) {
                report.changed(USERS, "ایمیل تکراری یا خالی داشت و شماره‌اش جلوی ایمیل آمد", &email);
                email = format!("{id}-{email}");
            }
            known.users.insert(id);
            if let Some(inviter) = account.maybe_id("invite_user_id") {
                known.inviters.insert(id, inviter);
            }
            users.push(row!(User {
                id,
                name: name(&email),
                email: &email,
                email_verified_at: Some(created_at),
                password: old_passwords::keep(
                    &account.text("password_algo"),
                    &account.text("password_salt"),
                    &account.text("password"),
                ),
                created_at,
                updated_at,
            }));

            let telegram_id = account.maybe_int("telegram_id").filter(|chat| *chat != 0);
            let telegram_id = telegram_id.filter(|chat| {
                let first = keepers.telegram.get(chat) == Some(&id);
                if !first {
                    report.changed(USERS, "تلگرامش به حساب دیگری هم وصل بود و از این حساب جدا شد", &email);
                }
                first
            });
            profiles.push(profile(account, telegram_id));
            if let Some(telegram_id) = telegram_id
                && account.int("bot_test_count") > 0
            {
                talks.push(row!(TelegramBotState {
                    telegram_id,
                    user_id: Some(id as i64),
                    step: "",
                    data_json: "{}",
                    test_count: account.small("bot_test_count"),
                }));
            }

            let mut uuid = account.text("uuid");
            if keepers.uuids.get(&uuid.to_lowercase()).map(|keeper| keeper.id) != Some(id) {
                report.changed(
                    USERS,
                    "UUID تکراری یا خالی داشت و UUID تازه گرفت (باید لینک اشتراکش را به‌روز کند)",
                    &email,
                );
                uuid = Uuid::new_v4().to_string();
            }
            let mut token = account.text("token");
            if keepers.tokens.get(&token) != Some(&id) {
                report.changed(USERS, "لینک اشتراک تکراری یا خالی داشت و لینک تازه گرفت", &email);
                token = access::secret();
            }
            keys.push(row!(AccessKey {
                user_id: id,
                token,
                uuid,
                created_at,
                updated_at,
            }));

            match account.maybe_id("plan_id") {
                Some(plan_id) if known.plans.contains_key(&plan_id) => {
                    subscriptions.push(subscription(account, plan_id, tells_online));
                }
                plan => {
                    if let Some(plan) = plan
                        && plans_missing.insert(plan)
                    {
                        report.note(format!("پلن {plan} حذف شده است ولی هنوز حساب‌هایی آن را دارند."));
                    }
                    // Nodes let accounts in by their group: in PHP an account needs no plan for that.
                    if account.maybe_id("group_id").is_some() && has_traffic_and_time(account, known.now) {
                        let plan_id = match without_plan {
                            Some(id) => id,
                            None => *without_plan.insert(plan_of_those_without().await?),
                        };
                        subscriptions.push(subscription(account, plan_id, tells_online));
                        report.changed(
                            USERS,
                            "پلن نداشت ولی حجم و زمان داشت؛ با پلن پنهان «بدون پلن» آمد تا اتصالش برقرار بماند",
                            &email,
                        );
                    } else if account.int("u") + account.int("d") > 0 || account.int("transfer_enable") > 0 {
                        report.changed(USERS, "پلن و اتصال نداشت؛ مصرف و حجم پیشینش نیامد", &email);
                    }
                }
            }
            if account.int("balance") != 0 {
                postings.push(row!(Posting {
                    user_id: id,
                    amount: account.int("balance"),
                    reference: format!("migration:balance:{id}"),
                }));
            }
            if account.flag("is_admin") {
                administrators.push(row!(Administrator { user_id: id }));
            }
        }
        report.came(USERS, batch.len());
        User::insert(users).await?;
        UserProfile::insert(profiles).await?;
        AccessKey::insert(keys).await?;
        if !subscriptions.is_empty() {
            db::table("subscriptions").insert(subscriptions).await?;
        }
        Posting::insert(postings).await?;
        Administrator::insert(administrators).await?;
        TelegramBotState::insert(talks).await?;
    }
    Ok(())
}

/// Of several accounts with the same e-mail, UUID, token or Telegram: the one that keeps it.
#[derive(Default)]
struct Keepers {
    emails: HashMap<String, u64>,
    tokens: HashMap<String, u64>,
    telegram: HashMap<i64, u64>,
    uuids: HashMap<String, Keeper>,
}

struct Keeper {
    id: u64,
    connects: bool,
}

impl Keepers {
    /// PHP finds the first account with a token. With a UUID it is a matter of who connects: of two that do, the
    /// nodes know only one.
    fn find(dump: &Dump, now: i64) -> laravel::Result<Self> {
        let mut keepers = Self::default();
        for account in dump.rows(USERS)? {
            let account = account?;
            let id = account.id("id");
            if let Some(token) = account.maybe_text("token") {
                keepers.tokens.entry(token).or_insert(id);
            }
            if account.maybe_text("email").is_some() {
                keepers.emails.entry(email(&account)).or_insert(id);
            }
            if account.int("telegram_id") != 0 {
                keepers.telegram.entry(account.int("telegram_id")).or_insert(id);
            }
            if let Some(uuid) = account.maybe_text("uuid") {
                let connects = connects(&account, now);
                let keeper = keepers
                    .uuids
                    .entry(uuid.to_lowercase())
                    .or_insert(Keeper { id, connects });
                if connects && !keeper.connects {
                    *keeper = Keeper { id, connects };
                }
            }
        }
        Ok(keepers)
    }
}

/// Whether the nodes let the account in.
fn connects(account: &Row, now: i64) -> bool {
    !account.flag("banned") && has_traffic_and_time(account, now)
}

fn has_traffic_and_time(account: &Row, now: i64) -> bool {
    account.int("u") + account.int("d") < account.int("transfer_enable")
        && account.maybe_int("expired_at").is_none_or(|end| end > now)
}

fn email(account: &Row) -> String {
    account.text("email").trim().to_lowercase()
}

/// PHP Irboard knows no names; an account made without one is called like this here as well.
fn name(email: &str) -> &str {
    email
        .split('@')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("کاربر")
}

fn profile(account: &Row, telegram_id: Option<i64>) -> impl laravel::model::IntoRow<UserProfile> + use<> {
    row!(UserProfile {
        user_id: account.id("id"),
        banned: account.flag("banned"),
        is_staff: account.flag("is_staff"),
        discount: account.small("discount"),
        invite_user_id: account.maybe_id("invite_user_id").map(|id| id as i64),
        commission_type: account.maybe_small("commission_type"),
        commission_rate: account.maybe_small("commission_rate"),
        commission_balance: account.int("commission_balance"),
        telegram_id,
        google_id: account.maybe_text("google_id"),
        remarks: account.text("remarks"),
        device_limit: account.small("device_limit").max(0),
        speed_limit: account.small("speed_limit").max(0),
        auto_renewal: account.flag("auto_renewal"),
        remind_expire: account.flag("remind_expire"),
        remind_traffic: account.flag("remind_traffic"),
        loyalty_points: account.int("loyalty_points"),
        loyalty_streak: account.small("loyalty_streak"),
        loyalty_streak_order: account.int("loyalty_streak_order"),
        device_ids: account.list("device_ids"),
        device_count: account.small("device_count"),
        group_id: account.maybe_id("group_id").map(|id| id as i64),
        bot_step: None::<String>,
        bot_data: "{}",
        created_at: account.stamp("created_at"),
        updated_at: account.stamp("updated_at"),
    })
}

/// Traffic and time belong to a plan here. This one is for the accounts that have both without one: it cannot be seen,
/// bought or renewed, and never starts the traffic anew, as nothing does for them in PHP.
async fn plan_of_those_without() -> laravel::Result<u64> {
    const NEVER: i32 = 2;
    let plan = create!(Plan {
        name: "بدون پلن",
        quota_gib: 1_i64,
        months: 1_i32,
        price: 0_i64,
        enabled: false,
    })
    .await?;
    create!(PlanExtra {
        plan_id: plan.id,
        group_id: None::<i64>,
        content: "",
        sort: 9999_i32,
        capacity_limit: None::<i32>,
        speed_limit: None::<i32>,
        device_limit: None::<i32>,
        reset_traffic_method: Some(NEVER),
        renew: false,
        show: false,
        carry_over_days: false,
        month_price: None::<i64>,
        quarter_price: None::<i64>,
        half_year_price: None::<i64>,
        year_price: None::<i64>,
        two_year_price: None::<i64>,
        three_year_price: None::<i64>,
        onetime_price: None::<i64>,
        reset_price: None::<i64>,
        usd_prices_json: "{}",
        last_exchange_rate: 0_i64,
        custom_key: Some("without_plan".to_owned()),
    })
    .await?;
    Ok(plan.id)
}

fn subscription(account: &Row, plan_id: u64, tells_online: bool) -> db::Values {
    let uploaded = account.int("u").max(0);
    let subscription = values! {
        user_id: account.id("id"),
        plan_id: plan_id,
        // NULL is never in PHP and 0 is never here; a plan with an end long ago has ended.
        expires: account.maybe_int("expired_at").map_or(0, |end| end.max(1)),
        quota_bytes: account.int("transfer_enable"),
        used_bytes: uploaded + account.int("d").max(0),
        uploaded: uploaded,
        created_at: account.stamp("created_at"),
        updated_at: account.stamp("updated_at"),
    };
    if tells_online {
        subscription.set("online_at", account.int("t"))
    } else {
        subscription
    }
}

/// What belongs to one account: the groups it bought, its invite codes, its devices and networks.
pub async fn bring_belongings(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    copy!(dump, report, "v2_user_group", UserGroup, |grant| {
        let (user_id, group_id) = (grant.id("user_id"), grant.id("group_id"));
        if !known.users.contains(&user_id) {
            report.left("v2_user_group", NO_ACCOUNT, user_id);
            return None;
        }
        if !known.groups.contains(&group_id) {
            report.left("v2_user_group", "گروهش حذف شده است", group_id);
            return None;
        }
        Some(row!(UserGroup {
            user_id,
            group_id,
            is_paid: grant.flag("is_paid"),
            unbilled_bytes: grant.int("unbilled_bytes"),
            expired_at: grant.maybe_int("expired_at"),
            created_at: grant.stamp("created_at"),
            updated_at: grant.stamp("updated_at"),
        }))
    });
    let mut codes = HashSet::new();
    copy!(dump, report, "v2_invite_code", InviteCode, |invite| {
        let code = invite.text("code");
        if !known.users.contains(&invite.id("user_id")) {
            report.left("v2_invite_code", NO_ACCOUNT, &code);
            return None;
        }
        if !codes.insert(code.clone()) {
            report.left("v2_invite_code", "کدش تکراری است", &code);
            return None;
        }
        Some(row!(InviteCode {
            user_id: invite.id("user_id"),
            code,
            status: invite.small("status"),
            pv: invite.int("pv"),
            created_at: invite.stamp("created_at"),
            updated_at: invite.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_user_network", UserNetwork, |network| {
        if !known.users.contains(&network.id("user_id")) {
            report.left("v2_user_network", NO_ACCOUNT, network.id("user_id"));
            return None;
        }
        Some(row!(UserNetwork {
            user_id: network.id("user_id"),
            device_hash: network.text("device"),
            transport: network.text("transport"),
            operator: network.text("operator"),
            mnc: network.text("mccmnc"),
            asn: network.text("asn"),
            network_name: network.text("name"),
            seen_at: network.int("seen_at"),
            created_at: network.stamp("changed_at"),
            updated_at: network.stamp("seen_at"),
        }))
    });
    bring_bans(dump, report).await
}

/// PHP notes one row for every account a device was banned with, here one ban holds all of them. A ban is that of the
/// device: it stands when the accounts are gone.
async fn bring_bans(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const BANS: &str = "v2_device_ban";
    struct Ban {
        first: Row,
        banned: Vec<u64>,
        before: Vec<u64>,
    }
    let mut bans: Vec<Ban> = Vec::new();
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    for row in dump.rows(BANS)? {
        let row = row?;
        let account = row.id("user_id");
        report.came(BANS, 1);
        let place = *places.entry((row.text("batch"), row.text("hash"))).or_insert_with(|| {
            bans.push(Ban {
                first: row.clone(),
                banned: Vec::new(),
                before: Vec::new(),
            });
            bans.len() - 1
        });
        bans[place].banned.push(account);
        if row.flag("was_banned") {
            bans[place].before.push(account);
        }
    }
    let list = |ids: &[u64]| Value::from(ids.to_vec()).to_string();
    DeviceBan::insert(bans.iter().map(|ban| {
        row!(DeviceBan {
            hash: ban.first.text("hash"),
            batch_id: ban.first.text("batch"),
            reason: "",
            banned_user_ids: list(&ban.banned),
            prior_banned_ids: list(&ban.before),
            admin_user_id: ban.first.int("admin_id"),
            reverted_at: ban.first.maybe_int("reverted_at"),
            created_at: ban.first.stamp("created_at"),
            updated_at: ban.first.stamp("created_at"),
        })
    }))
    .await?;
    Ok(())
}
