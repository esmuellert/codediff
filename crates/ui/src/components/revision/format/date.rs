//! Smart local-timezone date and relative-age formatting for commit entries.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, TimeZone, Timelike};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateOrder {
    Mdy,
    Dmy,
    Ymd,
}

static CACHED_DATE_ORDER: OnceLock<DateOrder> = OnceLock::new();

pub(crate) fn cached_date_order() -> DateOrder {
    *CACHED_DATE_ORDER.get_or_init(detect_date_order)
}

fn detect_date_order() -> DateOrder {
    for key in ["LC_ALL", "LC_TIME", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !is_c_or_posix_locale(trimmed) {
                return parse_date_order(Some(trimmed));
            }
        }
    }
    parse_date_order(sys_locale::get_locale().as_deref())
}

fn is_c_or_posix_locale(tag: &str) -> bool {
    let base = tag.split(['.', '@']).next().unwrap_or("");
    base.eq_ignore_ascii_case("c") || base.eq_ignore_ascii_case("posix")
}

pub(crate) fn parse_date_order(tag: Option<&str>) -> DateOrder {
    let Some(raw) = tag else {
        return DateOrder::Ymd;
    };
    let base = raw.trim().split(['.', '@']).next().unwrap_or("");
    if base.is_empty() {
        return DateOrder::Ymd;
    }
    let norm = base.replace('_', "-").to_ascii_lowercase();
    if norm == "c" || norm == "posix" {
        return DateOrder::Ymd;
    }

    let mut parts = norm.split('-');
    let lang = parts.next().unwrap_or("");
    let region =
        parts.rfind(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()));

    if matches!(lang, "zh" | "ja" | "ko" | "sv" | "hu" | "lt") {
        return DateOrder::Ymd;
    }

    if lang == "en" {
        return match region {
            Some("ca") => DateOrder::Ymd,
            Some("us" | "ph") | None => DateOrder::Mdy,
            Some(_) => DateOrder::Dmy,
        };
    }

    if region == Some("us") {
        return DateOrder::Mdy;
    }

    if matches!(
        lang,
        "de" | "fr"
            | "es"
            | "it"
            | "pt"
            | "nl"
            | "pl"
            | "cs"
            | "da"
            | "no"
            | "nb"
            | "nn"
            | "fi"
            | "ru"
            | "uk"
            | "tr"
            | "el"
            | "ro"
            | "id"
            | "vi"
            | "th"
            | "hi"
            | "ar"
            | "he"
    ) {
        return DateOrder::Dmy;
    }

    DateOrder::Ymd
}

pub(crate) fn now_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn short_date(date: &str) -> &str {
    let bytes = date.as_bytes();
    if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        &date[5..]
    } else {
        date
    }
}

pub(crate) fn format_smart_date(timestamp: i64, fallback: &str, now_ts: i64) -> String {
    format_smart_date_with_order(timestamp, fallback, now_ts, cached_date_order())
}

pub(crate) fn format_smart_date_with_order(
    timestamp: i64,
    fallback: &str,
    now_ts: i64,
    order: DateOrder,
) -> String {
    if timestamp <= 0 || now_ts <= 0 {
        return fallback.to_owned();
    }
    let (Some(dt), Some(now)) = (
        Local.timestamp_opt(timestamp, 0).single(),
        Local.timestamp_opt(now_ts, 0).single(),
    ) else {
        return fallback.to_owned();
    };

    let days_ago = now
        .date_naive()
        .signed_duration_since(dt.date_naive())
        .num_days();
    let elapsed_secs = now_ts.saturating_sub(timestamp);

    if days_ago <= 0 {
        format!("{:02}:{:02}", dt.hour(), dt.minute())
    } else if days_ago == 1 {
        if elapsed_secs < 86_400 {
            format!("{}h ago", (elapsed_secs / 3600).max(1))
        } else {
            "1d ago".to_owned()
        }
    } else if (2..=6).contains(&days_ago) {
        format!("{days_ago}d ago")
    } else if dt.year() == now.year() {
        let month = month_abbr(dt.month() as u8);
        match order {
            DateOrder::Mdy => format!("{month} {}", dt.day()),
            DateOrder::Dmy => format!("{} {month}", dt.day()),
            DateOrder::Ymd => format!("{:02}-{:02}", dt.month(), dt.day()),
        }
    } else {
        let month = month_abbr(dt.month() as u8);
        match order {
            DateOrder::Mdy => format!("{month} {}, {:02}", dt.day(), dt.year().rem_euclid(100)),
            DateOrder::Dmy => format!("{} {month} {:02}", dt.day(), dt.year().rem_euclid(100)),
            DateOrder::Ymd => format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day()),
        }
    }
}

pub(crate) fn format_local_datetime(timestamp: i64, fallback: &str) -> String {
    format_local_datetime_with_order(timestamp, fallback, cached_date_order())
}

pub(crate) fn format_local_datetime_with_order(
    timestamp: i64,
    fallback: &str,
    order: DateOrder,
) -> String {
    if timestamp <= 0 {
        return fallback.to_owned();
    }
    let Some(dt) = Local.timestamp_opt(timestamp, 0).single() else {
        return fallback.to_owned();
    };
    let month = month_abbr(dt.month() as u8);
    match order {
        DateOrder::Ymd => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute()
        ),
        DateOrder::Mdy => format!(
            "{month} {}, {:04} {:02}:{:02}",
            dt.day(),
            dt.year(),
            dt.hour(),
            dt.minute()
        ),
        DateOrder::Dmy => format!(
            "{} {month} {:04} {:02}:{:02}",
            dt.day(),
            dt.year(),
            dt.hour(),
            dt.minute()
        ),
    }
}

pub(crate) fn format_relative_age(timestamp: i64, fallback: &str, now_ts: i64) -> String {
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
    fn parse_date_order_recognizes_mdy_dmy_ymd_and_fallbacks() {
        assert_eq!(parse_date_order(Some("en_US.UTF-8")), DateOrder::Mdy);
        assert_eq!(parse_date_order(Some("en-US")), DateOrder::Mdy);
        assert_eq!(parse_date_order(Some("en_PH.UTF-8")), DateOrder::Mdy);
        assert_eq!(parse_date_order(Some("es_US.UTF-8")), DateOrder::Mdy);

        assert_eq!(parse_date_order(Some("en_GB.UTF-8")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-AU")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-NZ")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-IE")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-IN")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-SG")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("en-ZA")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("de_DE.UTF-8")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("de_DE@euro")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("fr-FR")), DateOrder::Dmy);
        assert_eq!(parse_date_order(Some("es-ES")), DateOrder::Dmy);

        assert_eq!(parse_date_order(Some("zh_CN.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("zh-Hans-CN")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("ja_JP.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("ko_KR.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("sv_SE.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("hu_HU.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("lt_LT.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("en_CA.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("C")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("C.UTF-8")), DateOrder::Ymd);
        assert_eq!(parse_date_order(Some("POSIX")), DateOrder::Ymd);
        assert_eq!(parse_date_order(None), DateOrder::Ymd);
    }

    #[test]
    fn format_smart_date_with_order_covers_all_buckets_and_orders() {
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
        let slight_future = Local
            .with_ymd_and_hms(2026, 12, 3, 18, 5, 0)
            .single()
            .unwrap()
            .timestamp();
        let yesterday_recent = Local
            .with_ymd_and_hms(2026, 12, 2, 23, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let yesterday_old = Local
            .with_ymd_and_hms(2026, 12, 2, 10, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let three_days_ago = Local
            .with_ymd_and_hms(2026, 11, 30, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let same_year_single_digit_day = Local
            .with_ymd_and_hms(2026, 9, 4, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let older_year = Local
            .with_ymd_and_hms(2025, 8, 21, 23, 30, 0)
            .single()
            .unwrap()
            .timestamp();

        for order in [DateOrder::Mdy, DateOrder::Dmy, DateOrder::Ymd] {
            assert_eq!(
                format_smart_date_with_order(same_day, "fallback", now, order),
                "09:05"
            );
            assert_eq!(
                format_smart_date_with_order(slight_future, "fallback", now, order),
                "18:05"
            );
            assert_eq!(
                format_smart_date_with_order(yesterday_recent, "fallback", now, order),
                "19h ago"
            );
            assert_eq!(
                format_smart_date_with_order(yesterday_old, "fallback", now, order),
                "1d ago"
            );
            assert_eq!(
                format_smart_date_with_order(three_days_ago, "fallback", now, order),
                "3d ago"
            );
            assert_eq!(
                format_smart_date_with_order(0, "2026-12-03", now, order),
                "2026-12-03"
            );
        }

        assert_eq!(
            format_smart_date_with_order(
                same_year_single_digit_day,
                "fallback",
                now,
                DateOrder::Mdy
            ),
            "Sep 4"
        );
        assert_eq!(
            format_smart_date_with_order(
                same_year_single_digit_day,
                "fallback",
                now,
                DateOrder::Dmy
            ),
            "4 Sep"
        );
        assert_eq!(
            format_smart_date_with_order(
                same_year_single_digit_day,
                "fallback",
                now,
                DateOrder::Ymd
            ),
            "09-04"
        );

        assert_eq!(
            format_smart_date_with_order(older_year, "fallback", now, DateOrder::Mdy),
            "Aug 21, 25"
        );
        assert_eq!(
            format_smart_date_with_order(older_year, "fallback", now, DateOrder::Dmy),
            "21 Aug 25"
        );
        assert_eq!(
            format_smart_date_with_order(older_year, "fallback", now, DateOrder::Ymd),
            "2025-08-21"
        );
    }

    #[test]
    fn format_local_datetime_respects_date_order_and_falls_back_on_invalid_timestamp() {
        let ts = Local
            .with_ymd_and_hms(2026, 12, 3, 18, 42, 0)
            .single()
            .unwrap()
            .timestamp();

        assert_eq!(
            format_local_datetime_with_order(ts, "2026-12-03", DateOrder::Ymd),
            "2026-12-03 18:42"
        );
        assert_eq!(
            format_local_datetime_with_order(ts, "2026-12-03", DateOrder::Mdy),
            "Dec 3, 2026 18:42"
        );
        assert_eq!(
            format_local_datetime_with_order(ts, "2026-12-03", DateOrder::Dmy),
            "3 Dec 2026 18:42"
        );
        assert_eq!(
            format_local_datetime_with_order(0, "2026-12-03", DateOrder::Mdy),
            "2026-12-03"
        );
        assert_eq!(
            format_local_datetime_with_order(-5, "2026-12-03", DateOrder::Ymd),
            "2026-12-03"
        );
    }
}
