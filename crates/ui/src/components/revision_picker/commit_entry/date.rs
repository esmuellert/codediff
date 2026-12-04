//! Smart local-timezone date and relative-age formatting for commit entries.

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, TimeZone, Timelike};

pub(super) fn now_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(super) fn short_date(date: &str) -> &str {
    let bytes = date.as_bytes();
    if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        &date[5..]
    } else {
        date
    }
}

pub(super) fn format_smart_date(timestamp: i64, fallback: &str, now_ts: i64) -> String {
    if timestamp <= 0 || now_ts <= 0 {
        return fallback.to_owned();
    }
    let (Some(dt), Some(now)) = (
        Local.timestamp_opt(timestamp, 0).single(),
        Local.timestamp_opt(now_ts, 0).single(),
    ) else {
        return fallback.to_owned();
    };
    if (dt.year(), dt.month(), dt.day()) == (now.year(), now.month(), now.day()) {
        format!("{:02}:{:02}", dt.hour(), dt.minute())
    } else if dt.year() == now.year() {
        format!("{} {:02}", month_abbr(dt.month() as u8), dt.day())
    } else {
        format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
    }
}

pub(super) fn format_relative_age(timestamp: i64, fallback: &str, now_ts: i64) -> String {
    if timestamp <= 0 || now_ts <= 0 {
        return short_date(fallback).to_owned();
    }
    let diff = now_ts.saturating_sub(timestamp);
    if diff < 60 {
        "now".to_owned()
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3600)
    } else if diff < 30 * 86_400 {
        format!("{}d", diff / 86_400)
    } else if diff < 365 * 86_400 {
        format!("{}M", (diff / (30 * 86_400)).max(1))
    } else {
        format!("{}y", diff / (365 * 86_400))
    }
}

fn month_abbr(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_smart_date_uses_local_timezone_for_day_year_and_older() {
        let now = Local
            .with_ymd_and_hms(2026, 12, 3, 18, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let same_day = Local
            .with_ymd_and_hms(2026, 12, 3, 9, 5, 0)
            .single()
            .unwrap()
            .timestamp();
        let same_year = Local
            .with_ymd_and_hms(2026, 9, 14, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let older_year = Local
            .with_ymd_and_hms(2025, 8, 21, 23, 30, 0)
            .single()
            .unwrap()
            .timestamp();

        assert_eq!(format_smart_date(same_day, "fallback", now), "09:05");
        assert_eq!(format_smart_date(same_year, "fallback", now), "Sep 14");
        assert_eq!(format_smart_date(older_year, "fallback", now), "2025-08-21");
        assert_eq!(format_smart_date(0, "2026-12-03", now), "2026-12-03");
    }
}
