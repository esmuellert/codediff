//! Right-hand commit entry rendering for [`super::RevisionPicker`].

use std::rc::Rc;

use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Paint, Scope, component, rsx, use_context,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::commit_graph::{GraphCell, GraphColor, paint_graph_cells};
use crate::components::commit_format::author::{
    author_color, author_initials, author_seed, compact_author_name, seed_color,
};
pub(super) use crate::components::commit_format::capsule::{Capsule, CapsuleType};
pub(super) use crate::components::commit_format::text::cell_width;
use crate::components::commit_format::text::{extract_pr_and_subject, truncate};
use crate::theme::{Rgb, blend};

const SPOTLIGHT_DIM_ALPHA: u32 = 30;
use crate::components::commit_format::date::{
    format_relative_age, format_smart_date, now_unix_timestamp,
};

pub(super) fn author_graph_color(raw: &str) -> GraphColor {
    GraphColor::Author(author_seed(raw))
}

pub(super) fn graph_color_to_ratatui(color: GraphColor, theme: &Theme) -> Color {
    match color {
        GraphColor::Default => theme.tree.marker,
        GraphColor::Author(seed) => seed_color(seed, theme),
    }
}
use crate::Commit;
use crate::components::context::Ui;
use crate::theme::Theme;

#[derive(Debug, Clone, Copy)]
struct ColumnLayout {
    text_x: u16,
    text_width: u16,
    author_x: u16,
    author_width: u16,
    date_x: u16,
    date_width: u16,
    hash_x: u16,
    hash_width: u16,
    compact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ColumnWidths {
    pub(super) author: u16,
    pub(super) date: u16,
}

impl ColumnWidths {
    pub(super) fn from_commits(commits: &[Commit]) -> Self {
        if commits.is_empty() {
            return Self { author: 8, date: 6 };
        }
        let now_ts = now_unix_timestamp();
        let author = commits
            .iter()
            .map(|c| cell_width(&compact_author_name(&c.author, 12)))
            .max()
            .unwrap_or(8)
            .clamp(4, 12);
        let date = commits
            .iter()
            .map(|c| cell_width(&format_smart_date(c.timestamp, &c.date, now_ts)))
            .max()
            .unwrap_or(6)
            .clamp(5, 10);
        Self { author, date }
    }
}

fn entry_columns(
    area: Rect,
    graph_end: u16,
    has_graph: bool,
    column_widths: ColumnWidths,
) -> ColumnLayout {
    let right_edge = area.right();
    let text_x = graph_end
        .saturating_add(u16::from(has_graph))
        .min(right_edge);
    let available = right_edge.saturating_sub(text_x);

    if available < 36 {
        return ColumnLayout {
            text_x,
            text_width: available,
            author_x: right_edge,
            author_width: 0,
            date_x: right_edge,
            date_width: 0,
            hash_x: right_edge,
            hash_width: 0,
            compact: true,
        };
    }

    let compact = available < 76;
    let gap = if compact { 1u16 } else { 2u16 };
    let mut right = right_edge;
    let mut take = |width: u16| -> (u16, u16) {
        if width == 0 || right.saturating_sub(text_x) < width {
            return (right, 0);
        }
        right -= width;
        let x = right;
        right = right.saturating_sub(gap);
        (x, width)
    };

    let (hash_x, hash_width) = if compact { (right_edge, 0) } else { take(7) };
    let (date_x, date_width) = take(if compact { 4 } else { column_widths.date });
    let (author_x, author_width) = take(if compact { 2 } else { column_widths.author });

    ColumnLayout {
        text_x,
        text_width: right.saturating_sub(text_x),
        author_x,
        author_width,
        date_x,
        date_width,
        hash_x,
        hash_width,
        compact,
    }
}

pub(super) fn overflow_capsule_hit(
    local_x: u16,
    pane_width: u16,
    commit: &Commit,
    graph_end: u16,
    has_graph: bool,
    column_widths: ColumnWidths,
) -> bool {
    if pane_width <= 1 {
        return false;
    }
    let cols = entry_columns(
        Rect::new(0, 0, pane_width, 1),
        graph_end,
        has_graph,
        column_widths,
    );
    let Some(rel_x) = local_x.checked_sub(cols.text_x) else {
        return false;
    };
    overflow_capsule_at(commit, cols.text_width, rel_x)
}

fn fill_line_background(paint: &mut Paint<'_>, area: Rect, style: Style) {
    for x in area.x..area.right() {
        paint.set(x, area.y, " ", style);
    }
}

fn split_subject_prefix(subject: &str) -> Option<(&str, &str)> {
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

fn paint_refs_and_subject(
    paint: &mut Paint<'_>,
    area: Rect,
    commit: &Commit,
    theme: &Theme,
    base: Style,
    dimmed: bool,
) {
    let (x, y, budget) = (area.x, area.y, area.width);
    if budget == 0 {
        return;
    }

    let (ref_capsules, pr_number, clean_subject) = entry_capsules_and_subject(commit, budget);

    let mut col = x;
    let mut used = 0u16;

    if !ref_capsules.is_empty() {
        for (index, capsule) in ref_capsules.iter().enumerate() {
            let cap_w = 2 + cell_width(&capsule.label);
            let gap = u16::from(index > 0);
            if used + gap + cap_w > budget {
                break;
            }
            if gap > 0 {
                col += paint.write(col, y, " ", base);
                used += 1;
            }
            let written = capsule.paint(paint, Rect::new(col, y, cap_w, 1), theme, base, dimmed);
            col += written;
            used += written;
        }
    }

    if let Some(pr_label) = pr_number {
        let pr_capsule = Capsule {
            label: pr_label,
            capsule_type: CapsuleType::Pr,
        };
        let cap_w = 2 + cell_width(&pr_capsule.label);
        let gap = u16::from(used > 0);
        if used + gap + cap_w <= budget {
            if gap > 0 {
                col += paint.write(col, y, " ", base);
                used += 1;
            }
            let written = pr_capsule.paint(paint, Rect::new(col, y, cap_w, 1), theme, base, dimmed);
            col += written;
            used += written;
        }
    }

    let remaining = budget.saturating_sub(used);
    if !clean_subject.is_empty() && remaining > u16::from(used > 0) {
        if used > 0 {
            col += paint.write(col, y, " ", base);
        }
        let subject_budget = budget.saturating_sub(used + u16::from(used > 0));
        paint_styled_subject(
            paint,
            Rect::new(col, y, subject_budget, 1),
            clean_subject,
            theme,
            base,
            dimmed,
        );
    }
}

fn paint_styled_subject(
    paint: &mut Paint<'_>,
    area: Rect,
    subject: &str,
    theme: &Theme,
    base: Style,
    dimmed: bool,
) {
    let (x, y, budget) = (area.x, area.y, area.width);
    if budget == 0 || subject.is_empty() {
        return;
    }
    if let Some((prefix, body)) = split_subject_prefix(subject) {
        let prefix_trunc = truncate(prefix, budget);
        let written = paint.write(
            x,
            y,
            &prefix_trunc,
            fg_style(base, theme.tree.heading, dimmed),
        );
        let left = budget.saturating_sub(written);
        if left > 0 && !body.is_empty() && cell_width(prefix) <= budget {
            paint.write(
                x + written,
                y,
                &truncate(body, left),
                fg_style(base, theme.tree.name, dimmed),
            );
        }
    } else {
        paint.write(
            x,
            y,
            &truncate(subject, budget),
            fg_style(base, theme.tree.name, dimmed),
        );
    }
}

#[derive(Clone, Copy)]
struct EntryStyle {
    base: Style,
    dimmed: bool,
}

fn paint_commit_line(
    paint: &mut Paint<'_>,
    area: Rect,
    commit: &Commit,
    cells: &[GraphCell],
    theme: &Theme,
    style: EntryStyle,
    column_widths: ColumnWidths,
) {
    let EntryStyle { base, dimmed } = style;
    fill_line_background(paint, area, base);
    if area.width <= 1 {
        return;
    }
    let graph_end = paint_graph_cells(paint, area, cells, theme, base, graph_color_to_ratatui);
    let cols = entry_columns(area, graph_end, !cells.is_empty(), column_widths);
    paint_refs_and_subject(
        paint,
        Rect::new(cols.text_x, area.y, cols.text_width, 1),
        commit,
        theme,
        base,
        dimmed,
    );

    let now_ts = now_unix_timestamp();
    if cols.author_width > 0 {
        let author_text = if cols.compact {
            author_initials(&commit.author)
        } else {
            compact_author_name(&commit.author, cols.author_width)
        };
        paint.write(
            cols.author_x,
            area.y,
            &truncate(&author_text, cols.author_width),
            fg_style(base, author_color(&commit.author, theme), dimmed),
        );
    }

    if cols.date_width > 0 {
        let date_text = if cols.compact {
            format_relative_age(commit.timestamp, &commit.date, now_ts)
        } else {
            format_smart_date(commit.timestamp, &commit.date, now_ts)
        };
        paint.write(
            cols.date_x,
            area.y,
            &truncate(&date_text, cols.date_width),
            fg_style(base, theme.tree.previous, dimmed),
        );
    }

    if cols.hash_width > 0 {
        paint.write(
            cols.hash_x,
            area.y,
            &truncate(commit.hash.as_str(), cols.hash_width),
            fg_style(base, theme.tree.previous, dimmed),
        );
    }
}

fn paint_expanded_line(
    paint: &mut Paint<'_>,
    area: Rect,
    pass_through_cells: &[GraphCell],
    pills: &[Capsule],
    theme: &Theme,
    dimmed: bool,
) {
    let base = theme.normal;
    fill_line_background(paint, area, base);
    if area.width <= 1 {
        return;
    }
    let graph_end = paint_graph_cells(
        paint,
        area,
        pass_through_cells,
        theme,
        base,
        graph_color_to_ratatui,
    );
    let mut col = graph_end
        .saturating_add(u16::from(!pass_through_cells.is_empty()))
        .min(area.right());
    for (index, capsule) in pills.iter().enumerate() {
        let cap_w = 2 + cell_width(&capsule.label);
        let gap = u16::from(index > 0);
        if col + gap + cap_w > area.right() {
            break;
        }
        if gap > 0 {
            col += paint.write(col, area.y, " ", base);
        }
        col += capsule.paint(paint, Rect::new(col, area.y, cap_w, 1), theme, base, dimmed);
    }
}

#[component]
pub(super) fn CommitEntry(
    scope: &mut Scope,
    commit: Commit,
    cells: Rc<[GraphCell]>,
    pass_through_cells: Rc<[GraphCell]>,
    expanded_rows: Rc<[Vec<Capsule>]>,
    selected: bool,
    dimmed: bool,
    column_widths: ColumnWidths,
) -> LoomNode {
    let column_widths = *column_widths;
    let ctx = use_context::<Ui>(scope);
    let theme = Rc::clone(&ctx.theme);
    let base = if *selected {
        theme.normal.patch(theme.cursor_line)
    } else {
        theme.normal
    };
    let dimmed = *dimmed && !*selected;
    let total_lines = 1 + expanded_rows.len() as u16;
    let commit = commit.clone();
    let cells = Rc::clone(cells);
    let pass_through_cells = Rc::clone(pass_through_cells);
    let expanded_rows = Rc::clone(expanded_rows);
    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(total_lines),
                shrink: 0,
                fill: Some(base),
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                let (origin_x, origin_y) = paint.origin();
                let width = paint.content_area().width;
                let clip = paint.clip();
                if width == 0 || clip.width == 0 || clip.height == 0 {
                    return;
                }
                let x = origin_x.max(0) as u16;
                let clip_top = i64::from(clip.y);
                let clip_bottom = i64::from(clip.bottom());

                if origin_y >= clip_top && origin_y < clip_bottom {
                    let head_area = Rect::new(x, origin_y as u16, width, 1);
                    paint_commit_line(
                        paint,
                        head_area,
                        &commit,
                        &cells,
                        &theme,
                        EntryStyle { base, dimmed },
                        column_widths,
                    );
                }
                for (offset, pills) in expanded_rows.iter().enumerate() {
                    let sy = origin_y + 1 + offset as i64;
                    if sy < clip_top {
                        continue;
                    }
                    if sy >= clip_bottom {
                        break;
                    }
                    paint_expanded_line(
                        paint,
                        Rect::new(x, sy as u16, width, 1),
                        &pass_through_cells,
                        pills,
                        &theme,
                        dimmed,
                    );
                }
            }),
            ..
        }
    }
}

fn fg_style(base: Style, fg: Color, dimmed: bool) -> Style {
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

fn split_inline_and_overflow_refs(commit: &Commit) -> (Vec<Capsule>, Vec<Capsule>) {
    let all = Capsule::from_commit(commit);
    if all.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let primary_branch_idx = all.iter().position(|c| c.capsule_type.is_branch());
    let primary_tag_idx = all.iter().position(|c| c.capsule_type == CapsuleType::Tag);

    let mut inline = Vec::new();
    if let Some(idx) = primary_branch_idx {
        inline.push(all[idx].clone());
    }
    if let Some(idx) = primary_tag_idx {
        inline.push(all[idx].clone());
    }
    let overflow = all
        .into_iter()
        .enumerate()
        .filter(|(idx, _)| Some(*idx) != primary_branch_idx && Some(*idx) != primary_tag_idx)
        .map(|(_, c)| c)
        .collect();
    (inline, overflow)
}

pub(super) fn has_overflow_refs(commit: &Commit) -> bool {
    !split_inline_and_overflow_refs(commit).1.is_empty()
}

pub(super) fn expanded_capsule_rows(commit: &Commit, wrap_budget: u16) -> Vec<Vec<Capsule>> {
    let (_, overflow_pills) = split_inline_and_overflow_refs(commit);
    Capsule::wrap_lines(&overflow_pills, wrap_budget)
}

fn entry_capsules_and_subject(
    commit: &Commit,
    budget: u16,
) -> (Vec<Capsule>, Option<String>, &str) {
    let (pr_number, clean_subject) = extract_pr_and_subject(&commit.subject);
    let (mut ref_capsules, overflow) = split_inline_and_overflow_refs(commit);
    if !overflow.is_empty() {
        ref_capsules.push(Capsule {
            label: format!("+{}", overflow.len()),
            capsule_type: CapsuleType::Overflow,
        });
    }
    if !ref_capsules.is_empty() {
        let pr_w = pr_number.as_ref().map_or(0, |pr| 1 + 2 + cell_width(pr));
        let subject_w = if clean_subject.is_empty() {
            0
        } else {
            1 + cell_width(clean_subject)
        };
        let min_subject_reserve = (pr_w + subject_w).min(36).min(budget / 2);
        Capsule::fit_within(
            &mut ref_capsules,
            budget.saturating_sub(min_subject_reserve),
        );
    }
    (ref_capsules, pr_number, clean_subject)
}

fn overflow_capsule_at(commit: &Commit, text_budget: u16, rel_x: u16) -> bool {
    if text_budget == 0 {
        return false;
    }
    let (ref_capsules, _, _) = entry_capsules_and_subject(commit, text_budget);
    let mut used = 0u16;
    for (index, capsule) in ref_capsules.iter().enumerate() {
        let cap_w = 2 + cell_width(&capsule.label);
        let gap = u16::from(index > 0);
        if used + gap + cap_w > text_budget {
            break;
        }
        used += gap;
        if capsule.capsule_type == CapsuleType::Overflow {
            return rel_x >= used && rel_x < used + cap_w;
        }
        used += cap_w;
    }
    false
}
