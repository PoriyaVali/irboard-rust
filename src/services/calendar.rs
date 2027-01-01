//! The panel's calendar.
//!
//! PHP Irboard runs in `config/app.php`'s time zone wherever its server stands: a day of the
//! statistics, the traffic reset and the last day of a plan all begin at midnight there. The
//! scheduler of this panel counts in UTC, where that is 16:00 of the day before.

use icu_calendar::{Date as IsoDate, cal::Persian};
use laravel::time::{Timestamp, civil::Date};

pub const ZONE: &str = "Asia/Shanghai";
/// What the zone is ahead of UTC. It has had no summer time since 1991.
const AHEAD: i64 = 8 * 3600;
pub const DAY: i64 = 86_400;

/// When the day of `at` began.
pub fn day_start(at: i64) -> i64 {
    at - (at + AHEAD).rem_euclid(DAY)
}

/// When today began.
pub fn today() -> i64 {
    day_start(laravel::now().timestamp().as_second())
}

pub fn date(at: i64) -> Option<Date> {
    Some(Timestamp::from_second(at).ok()?.in_tz(ZONE).ok()?.date())
}

/// When the month of `at` began.
pub fn month_start(at: i64) -> i64 {
    date(at)
        .and_then(|day| day.first_of_month().in_tz(ZONE).ok())
        .map_or(0, |first| first.timestamp().as_second())
}

/// `1405/10/10`, the day it is in Iran.
pub fn jalali(at: i64) -> String {
    Timestamp::from_second(at)
        .ok()
        .and_then(|at| at.in_tz("Asia/Tehran").ok())
        .and_then(|day| IsoDate::try_new_iso(day.year().into(), day.month() as u8, day.day() as u8).ok())
        .map(|day| {
            let day = day.to_calendar(Persian);
            format!(
                "{:04}/{:02}/{:02}",
                day.year().extended_year(),
                day.month().ordinal,
                day.day_of_month().0
            )
        })
        .unwrap_or_default()
}

/// `2026-12-31 12:50:00`, the time it is in Iran, for files people read.
pub fn date_time(at: i64) -> String {
    Timestamp::from_second(at)
        .ok()
        .and_then(|at| at.in_tz("Asia/Tehran").ok())
        .map(|at| at.strftime("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// `2026-12-31 17:20:00`, as PHP Irboard writes a time for an app.
pub fn date_and_time(at: i64) -> Option<String> {
    let at = Timestamp::from_second(at).ok()?.in_tz(ZONE).ok()?;
    Some(at.strftime("%Y-%m-%d %H:%M:%S").to_string())
}

/// `2026-12-31T17:20:00+08:00`
pub fn iso8601(at: i64) -> Option<String> {
    let at = Timestamp::from_second(at).ok()?.in_tz(ZONE).ok()?;
    Some(at.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string())
}

/// `2026-12-31T09:20:00.000000Z`, as PHP Irboard's models write a date for an app.
pub fn zulu(at: i64) -> Option<String> {
    let at = Timestamp::from_second(at).ok()?;
    Some(at.strftime("%Y-%m-%dT%H:%M:%S.000000Z").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_begins_at_the_zones_midnight() {
        // 2026-12-31 15:59:59 and 16:00:00 UTC are two days in the panel.
        let last_second = 1_798_732_799;
        assert_eq!(iso8601(last_second).as_deref(), Some("2026-12-31T23:59:59+08:00"));
        assert_eq!(iso8601(last_second + 1).as_deref(), Some("2027-01-01T00:00:00+08:00"));
        assert_eq!(zulu(last_second).as_deref(), Some("2026-12-31T15:59:59.000000Z"));
        assert_eq!(day_start(last_second), last_second + 1 - DAY);
        assert_eq!(day_start(last_second + 1), last_second + 1);
        assert_eq!(
            iso8601(month_start(last_second)).as_deref(),
            Some("2026-12-01T00:00:00+08:00")
        );
        assert_eq!(month_start(last_second + 1), last_second + 1);
        for at in [0, 1_000_000_007, last_second, 2_147_483_647] {
            let start = date(at).unwrap().in_tz(ZONE).unwrap().timestamp().as_second();
            assert_eq!(day_start(at), start);
        }
    }
}
