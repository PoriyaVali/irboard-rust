//! What came over and what did not, in the words of the administrator who runs the import.

use std::{collections::BTreeMap, fmt::Display};

/// So many are named of those something happened to; the rest is a number.
const NAMED: usize = 20;

#[derive(Debug, Default)]
pub struct Report {
    tables: BTreeMap<String, Count>,
    notes: Vec<String>,
}

#[derive(Debug, Default)]
struct Count {
    came: usize,
    /// Came over, but not as they were.
    changed: BTreeMap<&'static str, Cases>,
    left: BTreeMap<&'static str, Cases>,
}

#[derive(Debug, Default)]
struct Cases {
    rows: usize,
    names: Vec<String>,
}

impl Cases {
    fn add(&mut self, which: impl Display) {
        self.rows += 1;
        if self.names.len() < NAMED {
            let name = which.to_string();
            if !name.is_empty() && !self.names.contains(&name) {
                self.names.push(name);
            }
        }
    }

    fn names(&self) -> String {
        let more = if self.rows > self.names.len() { "، …" } else { "" };
        if self.names.is_empty() {
            String::new()
        } else {
            format!(" ({}{more})", self.names.join("، "))
        }
    }
}

impl Report {
    fn table(&mut self, table: &str) -> &mut Count {
        self.tables.entry(table.to_owned()).or_default()
    }

    /// So many rows of a PHP table are in the new panel.
    pub fn came(&mut self, table: &str, rows: usize) {
        self.table(table).came += rows;
    }

    /// A row that came over, but not as it was.
    pub fn changed(&mut self, table: &str, how: &'static str, which: impl Display) {
        self.table(table).changed.entry(how).or_default().add(which);
    }

    /// A row that did not come over.
    pub fn left(&mut self, table: &str, why: &'static str, which: impl Display) {
        self.table(table).left.entry(why).or_default().add(which);
    }

    /// Something the administrator has to know or to do.
    pub fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    /// Rows of a PHP table that came over.
    pub fn count(&self, table: &str) -> usize {
        self.tables.get(table).map_or(0, |count| count.came)
    }

    /// Rows of a PHP table that did not.
    pub fn missing(&self, table: &str) -> usize {
        self.tables
            .get(table)
            .map_or(0, |count| count.left.values().map(|some| some.rows).sum())
    }

    /// Holds the count against the file: what no part of the import has looked at is left out as well.
    pub fn close(&mut self, table: &str, rows: usize) {
        let seen = self.count(table) + self.missing(table);
        for _ in seen..rows {
            self.left(table, "در نسخهٔ تازه جایی ندارد", "");
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec!["منتقل شد:".to_owned()];
        lines.extend(
            self.tables
                .iter()
                .filter(|(_, count)| count.came > 0)
                .map(|(table, count)| format!("  {}: {}", name(table), count.came)),
        );
        let mut told = |title: &str, which: fn(&Count) -> &BTreeMap<&'static str, Cases>| {
            let rows: Vec<String> = self
                .tables
                .iter()
                .flat_map(|(table, count)| which(count).iter().map(move |some| (table, some)))
                .map(|(table, (why, some))| format!("  {}: {} مورد {why}{}", name(table), some.rows, some.names()))
                .collect();
            if !rows.is_empty() {
                lines.push(title.to_owned());
                lines.extend(rows);
            }
        };
        told("با تغییر منتقل شد:", |count| &count.changed);
        told("منتقل نشد:", |count| &count.left);
        if !self.notes.is_empty() {
            lines.push("توجه:".to_owned());
            lines.extend(self.notes.iter().map(|note| format!("  • {note}")));
        }
        lines
    }

    pub fn text(&self) -> String {
        self.lines().join("\n")
    }
}

/// What a PHP table holds.
fn name(table: &str) -> String {
    let known = match table {
        "config" => "تنظیمات پنل",
        "payment_tracks" => "شناسه‌های پرداخت زیبال",
        "rules" => "قالب‌های اختصاصی کلاینت‌ها",
        "settings" => "نشانه‌های داخلی پنل",
        "sms_logs" | "v2_sms_log" => "گزارش پیامک‌ها",
        "store" => "برنامه‌ها و بنرهای فروشگاه",
        "v2_agent_item" => "یافته‌های کارگزار",
        "v2_agent_setting" => "تنظیمات کارگزار",
        "v2_agent_source" => "منابع کارگزار",
        "v2_bot_channels" => "کانال‌های ربات",
        "v2_bot_panels" => "پنل‌های ربات",
        "v2_bot_settings" => "تنظیمات ربات",
        "v2_bot_texts" => "متن‌های ربات",
        "v2_card_payment_config" => "تنظیمات قدیمی کارت‌به‌کارت",
        "v2_card_payments" => "پرداخت‌های کارت‌به‌کارت",
        "v2_commission_log" => "پورسانت‌ها",
        "v2_coupon" => "کدهای تخفیف",
        "v2_device_ban" => "مسدودی دستگاه‌ها",
        "v2_giftcard" => "کارت‌های هدیه",
        "v2_invite_code" => "کدهای دعوت",
        "v2_knowledge" => "مقاله‌های راهنما",
        "v2_log" => "گزارش رویدادها",
        "v2_loyalty_log" => "گردش امتیاز وفاداری",
        "v2_mail_log" => "گزارش ایمیل‌ها",
        "v2_music_day" => "آمار روزانهٔ موسیقی",
        "v2_music_download" => "دانلودهای موسیقی",
        "v2_music_like" => "پسندهای موسیقی",
        "v2_music_section" => "بخش‌های موسیقی",
        "v2_music_section_track" => "آهنگ‌های بخش‌ها",
        "v2_music_setting" => "تنظیمات موسیقی",
        "v2_music_track" => "آهنگ‌ها",
        "v2_notice" => "اطلاعیه‌ها",
        "v2_order" => "سفارش‌ها",
        "v2_payment" => "روش‌های پرداخت",
        "v2_plan" => "پلن‌ها",
        "v2_plan_prices" => "قیمت‌های دلاری پلن‌ها",
        "v2_product" => "محصولات",
        "v2_product_delivery" => "تحویل محصولات",
        "v2_product_item" => "موجودی محصولات",
        "v2_reseller_log" => "فروش نمایندگان",
        "v2_reserved_plans" => "پلن‌های رزرو",
        "v2_server_group" => "گروه‌های سرور",
        "v2_server_route" => "قوانین مسیریابی",
        "v2_stat" => "آمار روزانهٔ پنل",
        "v2_stat_server" => "آمار روزانهٔ نودها",
        "v2_stat_user" => "مصرف روزانهٔ حساب‌ها",
        "v2_stat_user_device" => "دستگاه‌های روزانهٔ حساب‌ها",
        "v2_ticket" => "تیکت‌ها",
        "v2_ticket_message" => "پیام‌های تیکت‌ها",
        "v2_tunnel_map" => "تونل‌ها",
        "v2_tutorial" => "آموزش‌های قدیمی",
        "v2_user" => "حساب‌ها",
        "v2_user_banned_backup" => "پشتیبان مسدودی حساب‌ها",
        "v2_user_group" => "گروه‌های خریداری‌شده",
        "v2_user_group_usage" => "مصرف گروه‌های خریداری‌شده",
        "v2_user_network" => "شبکه‌های حساب‌ها",
        _ => "",
    };
    match table.strip_prefix("v2_server_") {
        _ if !known.is_empty() => known.to_owned(),
        Some(kind) => format!("نودهای {kind}"),
        None => table.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_of_the_file_is_told_of() {
        let mut report = Report::default();
        report.came("v2_user", 3);
        report.changed("v2_user", "UUID تکراری داشت", "b@example.org");
        for id in 1..=30 {
            report.left("v2_order", "حساب ندارد", id);
        }
        report.close("v2_user", 4);
        report.close("v2_order", 30);
        report.close("v2_something", 2);
        assert_eq!(
            (
                report.count("v2_user"),
                report.missing("v2_user"),
                report.missing("v2_order")
            ),
            (3, 1, 30)
        );
        let text = report.text();
        assert!(text.contains("حساب‌ها: 3\n"));
        assert!(text.contains("حساب‌ها: 1 مورد UUID تکراری داشت (b@example.org)"));
        assert!(text.contains("سفارش‌ها: 30 مورد حساب ندارد (1، 2،"));
        assert!(text.contains("20، …)"));
        assert!(text.contains("v2_something: 2 مورد در نسخهٔ تازه جایی ندارد\n"));
    }
}
