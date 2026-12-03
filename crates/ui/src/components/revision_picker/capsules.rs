//! Ref/PR pill capsules, middle-ellipsis, subject prefix splitting, and smart dates.

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, TimeZone, Timelike};
use loom::Paint;
use ratatui::style::{Color, Modifier, Style};

use crate::Commit;
use crate::theme::{Rgb, Theme, blend};

pub(super) const SPOTLIGHT_DIM_ALPHA: u32 = 30;
const PILL_BG_ALPHA: u32 = 22;
const PILL_DIM_BG_ALPHA: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CapsuleKind {
    HeadBranch,
    LocalBranch,
    RemoteBranch,
    Tag,
    Overflow,
    Pr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Capsule {
    pub label: String,
    pub kind: CapsuleKind,
}

impl Capsule {
    pub(super) fn color(&self, theme: &Theme) -> Color {
        match self.kind {
            CapsuleKind::HeadBranch => theme.change.gained,
            CapsuleKind::LocalBranch => theme.tree.directory,
            CapsuleKind::RemoteBranch => theme.code.constant,
            CapsuleKind::Tag => theme.change.modified,
            CapsuleKind::Overflow => theme.tree.count,
            CapsuleKind::Pr => theme.code.keyword,
        }
    }
}

pub(super) fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

pub(super) fn truncate(text: &str, cells: u16) -> String {
    let line = line_index::LineIndex::new(text, 1);
    if (line.width().0 as u16) <= cells {
        return text.to_owned();
    }
    if cells == 0 {
        return String::new();
    }
    let end = line
        .cell_to_byte(line_index::CellCol(u32::from(cells - 1)))
        .0 as usize;
    format!("{}…", &text[..end])
}

pub(super) fn middle_ellipsis(text: &str, max_cells: u16) -> String {
    if cell_width(text) <= max_cells {
        return text.to_owned();
    }
    if max_cells <= 3 {
        return truncate(text, max_cells);
    }

    if let Some(slash) = text.find('/') {
        let prefix = &text[..=slash];
        let prefix_w = cell_width(prefix);
        if prefix_w + 3 <= max_cells {
            let tail_budget = max_cells - prefix_w - 1;
            let tail = tail_fitting_cells(&text[slash + 1..], tail_budget);
            if !tail.is_empty() {
                return format!("{prefix}…{tail}");
            }
        }
    }

    let head_budget = (max_cells - 1) / 2;
    let tail_budget = max_cells - 1 - head_budget;
    let head = head_fitting_cells(text, head_budget);
    let tail = tail_fitting_cells(text, tail_budget);
    format!("{head}…{tail}")
}

fn head_fitting_cells(text: &str, budget: u16) -> &str {
    let line = line_index::LineIndex::new(text, 1);
    let end = line
        .cell_to_byte(line_index::CellCol(u32::from(budget)))
        .0 as usize;
    &text[..end]
}

fn tail_fitting_cells(text: &str, budget: u16) -> String {
    let mut chars: Vec<char> = Vec::new();
    let mut used = 0u16;
    for ch in text.chars().rev() {
        let mut buf = [0u8; 4];
        let w = cell_width(ch.encode_utf8(&mut buf));
        if used + w > budget {
            break;
        }
        used += w;
        chars.push(ch);
    }
    chars.into_iter().rev().collect()
}

pub(super) fn deduplicated_refs(commit: &Commit) -> Vec<Capsule> {
    let mut capsules = Vec::new();
    let mut consumed_remotes: Vec<String> = Vec::new();

    if commit.current {
        if let Some(first) = commit.branches.first() {
            let remote_name = format!("origin/{first}");
            let label = if commit.remotes.iter().any(|r| r == &remote_name) {
                consumed_remotes.push(remote_name);
                format!("⇅ {first}")
            } else {
                first.clone()
            };
            capsules.push(Capsule {
                label,
                kind: CapsuleKind::HeadBranch,
            });
        } else {
            capsules.push(Capsule {
                label: "HEAD".to_owned(),
                kind: CapsuleKind::HeadBranch,
            });
        }
    }

    let skip_first = usize::from(commit.current && !commit.branches.is_empty());
    for branch in commit.branches.iter().skip(skip_first) {
        let remote_name = format!("origin/{branch}");
        let label = if commit.remotes.iter().any(|r| r == &remote_name) {
            consumed_remotes.push(remote_name);
            format!("⇅ {branch}")
        } else {
            branch.clone()
        };
        capsules.push(Capsule {
            label,
            kind: CapsuleKind::LocalBranch,
        });
    }

    for remote in &commit.remotes {
        if !consumed_remotes.iter().any(|c| c == remote) {
            capsules.push(Capsule {
                label: remote.clone(),
                kind: CapsuleKind::RemoteBranch,
            });
        }
    }

    let mut ordered_tags: Vec<&str> = commit.tags.iter().map(String::as_str).collect();
    if ordered_tags.len() > 1
        && let Some(best_idx) = ordered_tags
            .iter()
            .enumerate()
            .min_by_key(|(idx, tag)| (tag_priority(tag), *idx))
            .map(|(idx, _)| idx)
    {
        let best = ordered_tags.remove(best_idx);
        ordered_tags.insert(0, best);
    }
    for tag in ordered_tags {
        capsules.push(Capsule {
            label: tag.to_owned(),
            kind: CapsuleKind::Tag,
        });
    }

    capsules
}

fn tag_priority(tag: &str) -> u8 {
    let is_semver = tag
        .strip_prefix('v')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    if is_semver && !tag.contains('@') && !tag.contains('/') {
        0
    } else if !tag.contains('@') && !tag.contains('/') {
        1
    } else {
        2
    }
}

pub(super) fn inline_ref_capsules(commit: &Commit) -> Vec<Capsule> {
    let all = deduplicated_refs(commit);
    if all.is_empty() {
        return all;
    }

    let mut inline = Vec::new();
    if let Some(branch) = all.iter().find(|c| {
        matches!(
            c.kind,
            CapsuleKind::HeadBranch | CapsuleKind::LocalBranch | CapsuleKind::RemoteBranch
        )
    }) {
        inline.push(branch.clone());
    }
    if let Some(tag) = all.iter().find(|c| c.kind == CapsuleKind::Tag) {
        inline.push(tag.clone());
    }

    let remaining = all.len().saturating_sub(inline.len());
    if remaining > 0 {
        inline.push(Capsule {
            label: format!("+{remaining}"),
            kind: CapsuleKind::Overflow,
        });
    }
    inline
}

pub(super) fn extract_pr_and_subject(subject: &str) -> (Option<String>, &str) {
    if let Some(after_prefix) = subject.strip_prefix("Merged PR ") {
        let digits_len = after_prefix
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits_len > 0 && after_prefix[digits_len..].starts_with(':') {
            let pr = format!("#{}", &after_prefix[..digits_len]);
            let rest = after_prefix[digits_len + 1..].trim_start();
            return (Some(pr), rest);
        }
    }

    if let Some(after_prefix) = subject.strip_prefix("Merge pull request #") {
        let digits_len = after_prefix
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        if digits_len > 0 {
            let pr = format!("#{}", &after_prefix[..digits_len]);
            let rest = after_prefix[digits_len..].trim_start();
            return (Some(pr), rest);
        }
    }

    if let Some(without_paren) = subject.strip_suffix(')')
        && let Some(open) = without_paren.rfind(" (#")
    {
        let digits = &without_paren[open + 3..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return (Some(format!("#{digits}")), subject[..open].trim_end());
        }
    }

    (None, subject)
}

pub(super) fn split_subject_prefix(subject: &str) -> Option<(&str, &str)> {
    if subject.starts_with('[')
        && let Some(close) = subject[1..].find(']')
    {
        let end = close + 2;
        if end <= 25 && close > 0 {
            let split_at = if subject[end..].starts_with(' ') {
                end + 1
            } else {
                end
            };
            return Some((&subject[..split_at], &subject[split_at..]));
        }
    }

    let colon = subject.find(':')?;
    if colon == 0 || colon > 24 {
        return None;
    }
    let head = &subject[..colon];
    let valid_cc = match head.find('(') {
        Some(open) => {
            head.ends_with(')')
                && open > 0
                && open + 1 < head.len() - 1
                && is_cc_type(&head[..open])
                && !head[open + 1..head.len() - 1].contains(char::is_whitespace)
        }
        None => is_cc_type(head),
    };
    if !valid_cc {
        return None;
    }
    let after = &subject[colon + 1..];
    if after.is_empty() || after.starts_with(' ') {
        let split_at = colon + 1 + usize::from(after.starts_with(' '));
        return Some((&subject[..split_at], &subject[split_at..]));
    }
    None
}

fn is_cc_type(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn fg_style(base: Style, fg: Color, dimmed: bool) -> Style {
    if !dimmed {
        return base.fg(fg);
    }
    match (fg, base.bg) {
        (Color::Rgb(fr, fg_g, fb), Some(Color::Rgb(br, bg_g, bb))) => {
            let blended = blend(Rgb(fr, fg_g, fb), Rgb(br, bg_g, bb), SPOTLIGHT_DIM_ALPHA);
            base.fg(Color::from(blended))
        }
        _ => base.fg(fg).add_modifier(Modifier::DIM),
    }
}

pub(super) fn paint_capsule(
    paint: &mut Paint<'_>,
    x: u16,
    y: u16,
    capsule: &Capsule,
    theme: &Theme,
    base: Style,
    dimmed: bool,
    branch_drawing: bool,
) -> u16 {
    let fg_color = capsule.color(theme);
    let label_w = cell_width(&capsule.label);
    if branch_drawing
        && let (Some(Color::Rgb(fr, fg_g, fb)), Some(Color::Rgb(br, bg_g, bb))) =
            (Some(fg_color), base.bg.or(theme.normal.bg))
    {
        let fg_rgb = Rgb(fr, fg_g, fb);
        let bg_rgb = Rgb(br, bg_g, bb);
        let pill_fg = if dimmed {
            Color::from(blend(fg_rgb, bg_rgb, SPOTLIGHT_DIM_ALPHA))
        } else {
            fg_color
        };
        let pill_bg = Color::from(blend(
            fg_rgb,
            bg_rgb,
            if dimmed {
                PILL_DIM_BG_ALPHA
            } else {
                PILL_BG_ALPHA
            },
        ));
        let cap_style = Style::new().fg(pill_bg).bg(Color::from(bg_rgb));
        let text_style = Style::new().fg(pill_fg).bg(pill_bg);
        paint.set(x, y, "\u{e0b6}", cap_style);
        paint.write(x + 1, y, &capsule.label, text_style);
        paint.set(x + 1 + label_w, y, "\u{e0b4}", cap_style);
        return label_w + 2;
    }

    let style = fg_style(base, fg_color, dimmed);
    paint.write(x, y, &format!("[{}]", capsule.label), style)
}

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
