//! Commit times, short enough for a narrow column.

use std::time::{SystemTime, UNIX_EPOCH};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_secs()).ok())
        .unwrap_or_default()
}

/// Like `5m`, `3h` or `6d`, and a date for anything older than a month.
pub fn age(time: i64, now: i64) -> String {
    match now - time {
        ..MINUTE => "now".into(),
        age @ MINUTE..HOUR => format!("{}m", age / MINUTE),
        age @ HOUR..DAY => format!("{}h", age / HOUR),
        age if age < 2 * DAY => "yesterday".into(),
        age if age < 30 * DAY => format!("{}d", age / DAY),
        _ => day(time, now),
    }
}

/// The same inside a sentence: `5m ago`.
pub fn ago(time: i64) -> String {
    let now = now();
    match now - time {
        ..MINUTE => "just now".into(),
        MINUTE..DAY => format!("{} ago", age(time, now)),
        passed if (2 * DAY..30 * DAY).contains(&passed) => format!("{} ago", age(time, now)),
        _ => age(time, now),
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn month_name(month: i64) -> &'static str {
    let ix = usize::try_from(month - 1).unwrap_or_default();
    MONTHS.get(ix).copied().unwrap_or_default()
}

/// `Oct 31`, and `Oct 2025` in another year.
pub fn day(time: i64, now: i64) -> String {
    let (year, month, day) = civil(time);
    let name = short_month(month);
    if year == civil(now).0 {
        format!("{name} {day}")
    } else {
        format!("{name} {year}")
    }
}

/// `2026-12-22 14:05`, on the clock of the person who was there.
pub fn moment(time: i64, offset: i32) -> String {
    let time = time + i64::from(offset);
    let minutes = time.rem_euclid(DAY) / MINUTE;
    format!("{} {:02}:{:02}", date(time), minutes / 60, minutes % 60)
}

/// The day on somebody's clock, counted from the Unix epoch.
pub fn local_day(time: i64, offset: i32) -> i64 {
    (time + i64::from(offset)).div_euclid(DAY)
}

/// `14:05`, on the clock of the person who was there.
pub fn clock(time: i64, offset: i32) -> String {
    let minutes = (time + i64::from(offset)).rem_euclid(DAY) / MINUTE;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// `Today`, `Yesterday` or `Oct 31, 2026`, above what happened on that day.
pub fn heading(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => full_day(day),
    }
}

/// `December`, with the year unless it is this one.
pub fn month(time: i64, now: i64) -> String {
    let (year, month, _) = civil(time);
    if year == civil(now).0 {
        month_name(month).to_owned()
    } else {
        format!("{} {year}", month_name(month))
    }
}

/// `Oct 31, 2026`, from a day counted from the Unix epoch.
pub fn full_day(day: i64) -> String {
    let (year, month, day) = civil(day * DAY);
    format!("{} {day}, {year}", short_month(month))
}

/// Below a chart: `Oct 31`, or `Oct 2026` when it is about years.
pub fn tick(day: i64, has_years: bool) -> String {
    let (year, month, day) = civil(day * DAY);
    if has_years {
        format!("{} {year}", short_month(month))
    } else {
        format!("{} {day}", short_month(month))
    }
}

/// The name of the month that begins in the seven days from `day`.
pub fn new_month(day: i64) -> Option<String> {
    let begins = (day..day + 7).find(|day| civil(day * DAY).2 == 1)?;
    Some(short_month(civil(begins * DAY).1))
}

fn short_month(month: i64) -> String {
    month_name(month).chars().take(3).collect()
}

fn date(time: i64) -> String {
    let (year, month, day) = civil(time);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Year, month and day in UTC. Uses the civil calendar algorithm by Howard Hinnant.
fn civil(time: i64) -> (i64, i64, i64) {
    let days = time.div_euclid(DAY) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = (shifted_month + 2) % 12 + 1;
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_times_are_relative_and_old_ones_are_dates() {
        let now = 1_797_897_600; // 2026-12-22
        assert_eq!(age(now + 30, now), "now");
        assert_eq!(age(now - 5 * MINUTE, now), "5m");
        assert_eq!(age(now - 25 * HOUR, now), "yesterday");
        assert_eq!(age(now - 40 * DAY, now), "Nov 12");
        assert_eq!(month(now, now), "December");
        assert_eq!(moment(now, 5 * 3600 + 1800), "2026-12-22 05:30");
        assert_eq!(age(951_782_400, now), "Feb 2000");
        assert_eq!(age(0, now), "Jan 1970");
        assert_eq!(age(-DAY, now), "Dec 1969");
        assert_eq!(clock(now, 5 * 3600 + 1800), "05:30");
        assert_eq!(local_day(now - 1, 3600), now / DAY);
        assert_eq!(heading(now / DAY - 1, now / DAY), "Yesterday");
        assert_eq!(full_day(now / DAY), "Dec 22, 2026");
        assert_eq!(tick(now / DAY, true), "Dec 2026");
        assert_eq!(new_month(now / DAY), None);
        assert_eq!(new_month(now / DAY + 9).as_deref(), Some("Jan"));
    }
}
