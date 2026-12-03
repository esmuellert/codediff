//! One commit entry in [`super::RevisionPicker`], painted onto cells.

use std::rc::Rc;

use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Paint, Scope, component, rsx, use_context,
};
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::author::{author_color, author_initials, compact_author_name, graph_color_to_ratatui};
use super::build::ListItem;
use super::capsules::{
    Capsule, CapsuleKind, cell_width, extract_pr_and_subject, fg_style, format_relative_age,
    format_smart_date, inline_ref_capsules, middle_ellipsis, now_unix_timestamp, paint_capsule,
    split_subject_prefix, truncate,
};
use super::commit_graph::{CommitGraph, GraphCell, GraphColor, Spotlight, SymbolSet};
use crate::Commit;
use crate::components::context::Ui;
use crate::theme::Theme;

fn fill_entry_background(paint: &mut Paint<'_>, area: Rect, style: Style) {
    for x in area.x..area.right() {
        paint.set(x, area.y, " ", style);
    }
}

fn pipe_style(theme: &Theme, base: Style, color: GraphColor, dimmed: bool) -> Style {
    fg_style(base, graph_color_to_ratatui(color, theme), dimmed)
}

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

fn entry_columns(area: Rect, graph_end: u16, has_graph: bool) -> ColumnLayout {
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
    let (date_x, date_width) = take(if compact { 4 } else { 10 });
    let (author_x, author_width) = take(if compact { 2 } else { 12 });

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

fn max_graph_width_for_pane(width: u16) -> u16 {
    if width >= 18 {
        width / 3
    } else {
        6.min(width.saturating_sub(1))
    }
}

pub(super) fn hovered_graph_lane(
    local_x: u16,
    pane_width: u16,
    symbol_set: SymbolSet,
    item: Option<&ListItem>,
    graph: &CommitGraph,
    commits: &[Commit],
) -> Option<usize> {
    if local_x < 1 {
        return None;
    }
    let max_graph_width = max_graph_width_for_pane(pane_width);
    let right = 1u16.saturating_add(max_graph_width);
    if local_x >= right {
        return None;
    }
    let (cells, is_drawer, graph_idx) = match item {
        Some(ListItem::Commit {
            graph_index: Some(graph_idx),
            ..
        }) => (
            graph.clipped_cells(
                *graph_idx,
                commits,
                pane_width,
                &Spotlight::NONE,
                symbol_set,
            ),
            false,
            *graph_idx,
        ),
        Some(ListItem::RefDrawer {
            graph_index: Some(graph_idx),
            ..
        }) => (
            graph.pass_through_cells(*graph_idx, pane_width, &Spotlight::NONE, symbol_set),
            true,
            *graph_idx,
        ),
        _ => return None,
    };
    let offset = local_x - 1;
    let lane = usize::from(offset / 2);
    let cell = cells.get(lane)?;
    if !is_drawer && cell.node == symbol_set.fade_glyph() {
        return graph.commit_lane(graph_idx).filter(|&cl| cl >= lane);
    }
    let on_glyph = if offset.is_multiple_of(2) {
        cell.node != " "
    } else {
        cell.link != " "
    };
    on_glyph.then_some(lane)
}

fn graph_end_x(area_x: u16, pane_width: u16, cells: &[GraphCell]) -> u16 {
    let max_graph_width = max_graph_width_for_pane(pane_width);
    let start_x = area_x.saturating_add(1);
    let right = start_x
        .saturating_add(max_graph_width)
        .min(area_x.saturating_add(pane_width));
    let mut last_drawn_end = start_x;
    for (index, cell) in cells.iter().enumerate() {
        let x = start_x.saturating_add((index as u16).saturating_mul(2));
        if x >= right {
            break;
        }
        if cell.node != " " {
            last_drawn_end = x.saturating_add(1);
        }
        if x.saturating_add(1) < right && cell.link != " " {
            last_drawn_end = x.saturating_add(2);
        }
    }
    last_drawn_end.min(right)
}

fn paint_git_graph(
    paint: &mut Paint<'_>,
    area: Rect,
    cells: &[GraphCell],
    theme: &Theme,
    base: Style,
) -> u16 {
    let max_graph_width = max_graph_width_for_pane(area.width);
    let start_x = area.x.saturating_add(1);
    let right = start_x.saturating_add(max_graph_width).min(area.right());
    for (index, cell) in cells.iter().enumerate() {
        let x = start_x.saturating_add((index as u16).saturating_mul(2));
        if x >= right {
            break;
        }
        if cell.node != " " {
            paint.set(
                x,
                area.y,
                cell.node,
                pipe_style(theme, base, cell.node_color, cell.node_dimmed),
            );
        }
        if x.saturating_add(1) < right && cell.link != " " {
            paint.set(
                x + 1,
                area.y,
                cell.link,
                pipe_style(theme, base, cell.link_color, cell.link_dimmed),
            );
        }
    }
    graph_end_x(area.x, area.width, cells)
}

fn fit_ref_capsules(capsules: &mut [Capsule], budget: u16) {
    let count = capsules.len();
    if count == 0 {
        return;
    }
    let sep_total = (count as u16).saturating_sub(1);
    let overflow_w: u16 = capsules
        .iter()
        .filter(|c| c.kind == CapsuleKind::Overflow)
        .map(|c| 2 + cell_width(&c.label))
        .sum();
    let adjustable_indices: Vec<usize> = capsules
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind != CapsuleKind::Overflow)
        .map(|(idx, _)| idx)
        .collect();
    if adjustable_indices.is_empty() {
        return;
    }
    let available_for_refs = budget.saturating_sub(sep_total + overflow_w);
    let total_needed: u16 = adjustable_indices
        .iter()
        .map(|&idx| 2 + cell_width(&capsules[idx].label))
        .sum();
    if total_needed <= available_for_refs {
        return;
    }

    let mut remaining_budget = available_for_refs;
    let mut unsettled = adjustable_indices;
    loop {
        if unsettled.is_empty() {
            return;
        }
        let fair = remaining_budget / (unsettled.len() as u16);
        let mut progressed = false;
        unsettled.retain(|&idx| {
            let cap_w = 2 + cell_width(&capsules[idx].label);
            if cap_w <= fair {
                remaining_budget = remaining_budget.saturating_sub(cap_w);
                progressed = true;
                false
            } else {
                true
            }
        });
        if !progressed {
            break;
        }
    }

    if unsettled.is_empty() {
        return;
    }
    let per_capsule_budget = (remaining_budget / (unsettled.len() as u16)).saturating_sub(2);
    if per_capsule_budget < 3 {
        return;
    }
    for idx in unsettled {
        let current_w = cell_width(&capsules[idx].label);
        if current_w > per_capsule_budget {
            capsules[idx].label = middle_ellipsis(&capsules[idx].label, per_capsule_budget);
        }
    }
}

fn layout_entry_refs(commit: &Commit, budget: u16) -> (Vec<Capsule>, Option<String>, &str) {
    let (pr_number, clean_subject) = extract_pr_and_subject(&commit.subject);
    let mut ref_capsules = inline_ref_capsules(commit);
    if !ref_capsules.is_empty() {
        let pr_w = pr_number.as_ref().map_or(0, |pr| 1 + 2 + cell_width(pr));
        let subject_w = if clean_subject.is_empty() {
            0
        } else {
            1 + cell_width(clean_subject)
        };
        let pr_and_subject_w = pr_w + subject_w;
        let min_subject_reserve = pr_and_subject_w.min(36).min(budget / 2);
        let ref_budget = budget.saturating_sub(min_subject_reserve);
        fit_ref_capsules(&mut ref_capsules, ref_budget);
    }
    (ref_capsules, pr_number, clean_subject)
}

fn paint_refs_and_subject(
    paint: &mut Paint<'_>,
    area: Rect,
    commit: &Commit,
    theme: &Theme,
    base: Style,
    dimmed: bool,
    branch_drawing: bool,
) {
    let (x, y, budget) = (area.x, area.y, area.width);
    if budget == 0 {
        return;
    }

    let (ref_capsules, pr_number, clean_subject) = layout_entry_refs(commit, budget);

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
            let written = paint_capsule(
                paint,
                Rect::new(col, y, cap_w, 1),
                capsule,
                theme,
                base,
                dimmed,
                branch_drawing,
            );
            col += written;
            used += written;
        }
    }

    if let Some(pr_label) = pr_number {
        let pr_capsule = Capsule {
            label: pr_label,
            kind: CapsuleKind::Pr,
        };
        let cap_w = 2 + cell_width(&pr_capsule.label);
        let gap = u16::from(used > 0);
        if used + gap + cap_w <= budget {
            if gap > 0 {
                col += paint.write(col, y, " ", base);
                used += 1;
            }
            let written = paint_capsule(
                paint,
                Rect::new(col, y, cap_w, 1),
                &pr_capsule,
                theme,
                base,
                dimmed,
                branch_drawing,
            );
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

pub(super) fn overflow_capsule_hit(
    local_x: u16,
    pane_width: u16,
    commit: &Commit,
    cells: &[GraphCell],
) -> bool {
    if pane_width <= 1 {
        return false;
    }
    let graph_end = graph_end_x(0, pane_width, cells);
    let cols = entry_columns(Rect::new(0, 0, pane_width, 1), graph_end, !cells.is_empty());
    let budget = cols.text_width;
    if budget == 0 {
        return false;
    }

    let (ref_capsules, _, _) = layout_entry_refs(commit, budget);
    if ref_capsules.is_empty() {
        return false;
    }

    let mut col = cols.text_x;
    let mut used = 0u16;
    for (index, capsule) in ref_capsules.iter().enumerate() {
        let cap_w = 2 + cell_width(&capsule.label);
        let gap = u16::from(index > 0);
        if used + gap + cap_w > budget {
            break;
        }
        col += gap;
        used += gap;
        if capsule.kind == CapsuleKind::Overflow {
            return local_x >= col && local_x < col + cap_w;
        }
        col += cap_w;
        used += cap_w;
    }
    false
}

#[component]
pub(super) fn RefDrawerEntry(
    scope: &mut Scope,
    cells: Rc<[GraphCell]>,
    pills: Rc<[Capsule]>,
    dimmed: bool,
) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = ctx.theme;
    let branch_drawing = ctx.branch_drawing;
    let base = theme.normal;
    let cells = Rc::clone(cells);
    let pills = Rc::clone(pills);
    let dimmed = *dimmed;
    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                fill: Some(base),
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                let area = paint.area();
                if area.width == 0 || area.height == 0 {
                    return;
                }
                fill_entry_background(paint, area, base);
                if area.width <= 1 {
                    return;
                }
                let graph_end = paint_git_graph(paint, area, &cells, &theme, base);
                let mut col = graph_end
                    .saturating_add(u16::from(!cells.is_empty()))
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
                    col += paint_capsule(
                        paint,
                        Rect::new(col, area.y, cap_w, 1),
                        capsule,
                        &theme,
                        base,
                        dimmed,
                        branch_drawing,
                    );
                }
            }),
            ..
        }
    }
}

#[component]
pub(super) fn ContinuationEntry(scope: &mut Scope, cells: Rc<[GraphCell]>) -> LoomNode {
    let theme = use_context::<Ui>(scope).theme;
    let cells = Rc::clone(cells);
    let base = theme.normal;
    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                fill: Some(base),
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                let area = paint.area();
                if area.width > 0 && area.height > 0 {
                    fill_entry_background(paint, area, base);
                    if area.width > 1 {
                        paint_git_graph(paint, area, &cells, &theme, base);
                    }
                }
            }),
            ..
        }
    }
}

fn paint_entry(
    paint: &mut Paint<'_>,
    commit: &Commit,
    cells: &[GraphCell],
    theme: &Theme,
    base: Style,
    dimmed: bool,
    branch_drawing: bool,
) {
    let area = paint.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    fill_entry_background(paint, area, base);
    if area.width <= 1 {
        return;
    }

    let graph_end = paint_git_graph(paint, area, cells, theme, base);
    let cols = entry_columns(area, graph_end, !cells.is_empty());
    paint_refs_and_subject(
        paint,
        Rect::new(cols.text_x, area.y, cols.text_width, 1),
        commit,
        theme,
        base,
        dimmed,
        branch_drawing,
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

#[component]
pub(super) fn Entry(
    scope: &mut Scope,
    commit: Commit,
    cells: Rc<[GraphCell]>,
    selected: bool,
    dimmed: bool,
) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = ctx.theme;
    let branch_drawing = ctx.branch_drawing;
    let base = if *selected {
        theme.normal.patch(theme.cursor_line)
    } else {
        theme.normal
    };
    let dimmed = *dimmed && !*selected;
    let commit = commit.clone();
    let cells = Rc::clone(cells);
    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                fill: Some(base),
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                paint_entry(paint, &commit, &cells, &theme, base, dimmed, branch_drawing);
            }),
            ..
        }
    }
}
