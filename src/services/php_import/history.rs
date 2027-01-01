//! Statistics and logs.

use super::{
    Known, NO_ACCOUNT,
    dump::{Dump, Row},
    report::Report,
};
use crate::{
    models::{AuditLog, DailyStat, MailLog, StatUserDevice},
    services::protocols::normalize_protocol,
};
use laravel::{db, model::row, time::Timestamp};

const MONTHLY: &str = "آمار ماهانه است";

pub async fn bring_statistics(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const DAYS: &str = "v2_stat";
    const DEVICES: &str = "v2_stat_user_device";
    copy!(dump, report, DAYS, DailyStat, |day| {
        if !daily(day) {
            report.left(DAYS, MONTHLY, "");
            return None;
        }
        Some(row!(DailyStat {
            day: day.int("record_at"),
            order_count: day.int("order_count"),
            order_total: day.int("order_total"),
            commission_count: day.int("commission_count"),
            commission_total: day.int("commission_total"),
            paid_count: day.int("paid_count"),
            paid_total: day.int("paid_total"),
            register_count: day.int("register_count"),
            invite_count: day.int("invite_count"),
            transfer_used_total: day.int("transfer_used_total"),
            created_at: day.stamp("created_at"),
            updated_at: day.stamp("updated_at"),
        }))
    });
    copy!(dump, report, DEVICES, StatUserDevice, |day| {
        if !known.users.contains(&day.id("user_id")) {
            report.left(DEVICES, NO_ACCOUNT, "");
            return None;
        }
        Some(row!(StatUserDevice {
            user_id: day.id("user_id"),
            day: day.int("record_at"),
            peak: day.small("peak"),
            samples: day.small("samples"),
            total_count: day.int("total"),
            created_at: day.stamp("record_at"),
            updated_at: day.stamp("record_at"),
        }))
    });
    bring_node_traffic(dump, known, report).await?;
    bring_account_traffic(dump, report).await?;
    bring_bought_traffic(dump, known, report).await
}

/// Statistics of a day, not of a month: PHP Irboard has these tables from a panel that made both.
fn daily(row: &Row) -> bool {
    matches!(row.text("record_type").as_str(), "d" | "")
}

/// A day's traffic of somebody or something.
struct Used {
    of: u64,
    group: i64,
    protocol: String,
    day: i64,
    up: i64,
    down: i64,
    at: Timestamp,
}

async fn bring_node_traffic(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const TRAFFIC: &str = "v2_stat_server";
    let mut rows = dump.rows(TRAFFIC)?;
    while let Some(batch) = rows.batch()? {
        let mut days = Vec::with_capacity(batch.len());
        for row in &batch {
            let protocol = normalize_protocol(&row.text("server_type"));
            let Some(of) = known.node(&protocol, row.int("server_id")) else {
                report.left(TRAFFIC, "نودش حذف شده است", "");
                continue;
            };
            if !daily(row) {
                report.left(TRAFFIC, MONTHLY, "");
                continue;
            }
            days.push(Used {
                of,
                group: 0,
                protocol,
                day: row.int("record_at"),
                up: row.int("u"),
                down: row.int("d"),
                at: row.stamp("updated_at"),
            });
        }
        report.came(TRAFFIC, days.len());
        if !days.is_empty() {
            // `v2ray` was once the name of `vmess`: one node may have a day under both.
            db::query!(
                "INSERT INTO stat_servers (node_id, protocol, day, uploaded, downloaded, created_at, updated_at) \
                 VALUES {...days(of, protocol, day, up, down, at, at)} \
                 ON CONFLICT (node_id, day) DO UPDATE SET uploaded = uploaded + excluded.uploaded, \
                 downloaded = downloaded + excluded.downloaded"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

/// What an account used in a day at one rate.
struct AccountDay {
    user: u64,
    node: i64,
    day: i64,
    rate: String,
    up: i64,
    down: i64,
    at: Timestamp,
}

/// PHP notes what an account used in a day for every rate its nodes have, without naming a node. Here the day stands
/// under the number 0, that is no node.
async fn bring_account_traffic(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    const TRAFFIC: &str = "v2_stat_user";
    let mut rows = dump.rows(TRAFFIC)?;
    while let Some(batch) = rows.batch()? {
        let mut days = Vec::with_capacity(batch.len());
        for row in &batch {
            if !daily(row) {
                report.left(TRAFFIC, MONTHLY, "");
                continue;
            }
            let rate: f64 = row.text("server_rate").parse().unwrap_or(1.0);
            days.push(AccountDay {
                user: row.id("user_id"),
                node: 0,
                day: row.int("record_at"),
                rate: format!("{rate:.2}"),
                up: row.int("u"),
                down: row.int("d"),
                at: row.stamp("updated_at"),
            });
        }
        report.came(TRAFFIC, days.len());
        if !days.is_empty() {
            db::query!(
                "INSERT INTO traffic_logs (user_id, node_id, day, rate, uploaded, downloaded, created_at, updated_at) \
                 VALUES {...days(user, node, day, rate, up, down, at, at)} \
                 ON CONFLICT (user_id, node_id, day, rate) DO UPDATE SET uploaded = uploaded + excluded.uploaded, \
                 downloaded = downloaded + excluded.downloaded"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

/// What an account used through a group it bought, and what that cost it.
async fn bring_bought_traffic(dump: &Dump, known: &Known, report: &mut Report) -> laravel::Result<()> {
    const TRAFFIC: &str = "v2_user_group_usage";
    let mut rows = dump.rows(TRAFFIC)?;
    while let Some(batch) = rows.batch()? {
        let mut days = Vec::with_capacity(batch.len());
        for row in &batch {
            if !known.groups.contains(&row.id("group_id")) {
                report.left(TRAFFIC, "گروهش حذف شده است", row.int("group_id"));
                continue;
            }
            days.push(Used {
                of: row.id("user_id"),
                group: row.int("group_id"),
                protocol: String::new(),
                day: row.int("record_at"),
                up: row.int("u") + row.int("d"),
                down: row.int("amount"),
                at: row.stamp("created_at"),
            });
        }
        report.came(TRAFFIC, days.len());
        if !days.is_empty() {
            db::query!(
                "INSERT INTO user_group_usages (user_id, group_id, day, bytes, charged, created_at, updated_at) \
                 VALUES {...days(of, group, day, up, down, at, at)} \
                 ON CONFLICT (user_id, group_id, day) DO UPDATE SET bytes = bytes + excluded.bytes, \
                 charged = charged + excluded.charged"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

pub async fn bring_logs(dump: &Dump, report: &mut Report) -> laravel::Result<()> {
    copy!(dump, report, "v2_log", AuditLog, |entry| {
        Some(row!(AuditLog {
            user_id: None::<i64>,
            level: entry.maybe_text("level").unwrap_or_else(|| "INFO".into()),
            channel: "app",
            title: entry.text("title"),
            host: entry.text("host"),
            method: entry.text("method"),
            uri: entry.text("uri"),
            ip: entry.text("ip"),
            status: 0_i32,
            detail: "",
            data: entry.text("data"),
            context: entry.text("context"),
            created_at: entry.stamp("created_at"),
            updated_at: entry.stamp("updated_at"),
        }))
    });
    copy!(dump, report, "v2_mail_log", MailLog, |mail| {
        Some(row!(MailLog {
            email: mail.text("email"),
            subject: mail.text("subject"),
            template: mail.text("template_name"),
            error: mail.maybe_text("error"),
            created_at: mail.stamp("created_at"),
            updated_at: mail.stamp("updated_at"),
        }))
    });
    Ok(())
}
