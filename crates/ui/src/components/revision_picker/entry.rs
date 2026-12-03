//! One commit entry in [`super::RevisionPicker`], painted onto cells.

use std::rc::Rc;

use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Paint, Scope, component, rsx, use_context,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::build::ListItem;
use super::commit_graph::{CommitGraph, GraphCell, HIGHLIGHT_COLOR, Spotlight, SymbolSet};
use crate::Commit;
use crate::components::context::Ui;
use crate::theme::{Rgb, Theme, blend};

const SPOTLIGHT_DIM_ALPHA: u32 = 30;

fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

fn truncate(text: &str, cells: u16) -> String {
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

fn fill_entry_background(paint: &mut Paint<'_>, area: Rect, style: Style) {
    for x in area.x..area.right() {
        paint.set(x, area.y, " ", style);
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

fn pipe_style(theme: &Theme, base: Style, color_index: u8, dimmed: bool) -> Style {
    if color_index == HIGHLIGHT_COLOR {
        return base
            .fg(theme.line_number_current.fg.unwrap_or(theme.tree.name))
            .add_modifier(Modifier::BOLD);
    }
    let palette = [
        theme.border_focused.fg.unwrap_or(theme.tree.marker),
        theme.change.gained,
        theme.change.modified,
        theme.code.keyword,
        theme.code.property,
        theme.change.untracked,
    ];
    let fg = palette
        .get(usize::from(color_index))
        .copied()
        .unwrap_or(theme.tree.marker);
    fg_style(base, fg, dimmed)
}

fn short_author(author: &str) -> &str {
    if author.contains("github-actions") {
        "GitHub Actions"
    } else if author.contains("copilot") {
        "Copilot"
    } else {
        author
    }
}

fn short_date(date: &str) -> &str {
    let bytes = date.as_bytes();
    if bytes.len() == 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        &date[5..]
    } else {
        date
    }
}

fn ref_labels(commit: &Commit, theme: &Theme) -> Vec<(String, Color)> {
    let mut labels = Vec::new();
    let mut branches = commit.branches.iter();
    if commit.current {
        let head = branches
            .next()
            .map_or_else(|| "HEAD".to_owned(), |branch| format!("HEAD -> {branch}"));
        labels.push((head, theme.tree.heading));
    }
    labels.extend(
        branches
            .chain(&commit.remotes)
            .map(|name| (name.clone(), theme.tree.directory)),
    );
    labels.extend(
        commit
            .tags
            .iter()
            .map(|tag| (format!("tag: {tag}"), theme.code.constant)),
    );
    labels
}

fn entry_columns(area: Rect, graph_end: u16, has_graph: bool) -> (u16, u16, [(u16, u16); 3]) {
    let right_edge = area.right();
    let text_x = graph_end
        .saturating_add(u16::from(has_graph))
        .min(right_edge);
    let available = right_edge.saturating_sub(text_x);
    let mut right = right_edge;
    let mut take = |width: u16| -> (u16, u16) {
        if width == 0 || right.saturating_sub(text_x) < width {
            return (right, 0);
        }
        right -= width;
        let span = (right, width);
        right = right.saturating_sub(1);
        span
    };
    let hash = take(if available >= 25 { 7 } else { 0 });
    let date = take(if available >= 50 { 5 } else { 0 });
    let author = take(if available >= 58 {
        16
    } else if available >= 35 {
        10
    } else {
        0
    });
    (text_x, right.saturating_sub(text_x), [author, date, hash])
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
    let Some(ListItem::Commit {
        graph_index: Some(graph_idx),
        ..
    }) = item
    else {
        return None;
    };
    if local_x < 1 {
        return None;
    }
    let max_graph_width = max_graph_width_for_pane(pane_width);
    let right = 1u16.saturating_add(max_graph_width);
    if local_x >= right {
        return None;
    }
    let cells = graph.clipped_cells(
        *graph_idx,
        commits,
        pane_width,
        None,
        &Spotlight::NONE,
        symbol_set,
    );
    let offset = local_x - 1;
    let lane = usize::from(offset / 2);
    let cell = cells.get(lane)?;
    if cell.node == symbol_set.fade_glyph() {
        return graph.commit_lane(*graph_idx).filter(|&cl| cl >= lane);
    }
    let on_glyph = if offset.is_multiple_of(2) {
        cell.node != " "
    } else {
        cell.link != " "
    };
    on_glyph.then_some(lane)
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
    let mut last_drawn_end = start_x;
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
            last_drawn_end = x.saturating_add(1);
        }
        if x.saturating_add(1) < right && cell.link != " " {
            paint.set(
                x + 1,
                area.y,
                cell.link,
                pipe_style(theme, base, cell.link_color, cell.link_dimmed),
            );
            last_drawn_end = x.saturating_add(2);
        }
    }
    last_drawn_end.min(right)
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
    let labels = ref_labels(commit, theme);
    if labels.is_empty() {
        paint.write(
            x,
            y,
            &truncate(&commit.subject, budget),
            fg_style(base, theme.tree.name, dimmed),
        );
        return;
    }

    let total_refs: u16 = labels
        .iter()
        .enumerate()
        .map(|(index, (label, _))| (if index == 0 { 0 } else { 3 }) + cell_width(label))
        .sum();
    let refs_budget = if commit.subject.is_empty() || budget < 20 {
        budget
    } else if total_refs + 10 <= budget {
        total_refs
    } else {
        ((u32::from(budget) * 7) / 10)
            .max(12)
            .min(u32::from(budget - 10)) as u16
    };

    let mut col = x;
    let mut used = 0u16;
    let sep_style = fg_style(base, theme.tree.count, dimmed);
    for (index, (label, color)) in labels.iter().enumerate() {
        let remaining = refs_budget.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        if index > 0 {
            if remaining <= 3 {
                used += paint.write(col, y, &truncate(" · ", remaining), sep_style);
                break;
            }
            let written = paint.write(col, y, " · ", sep_style);
            col += written;
            used += written;
        }
        let remaining = refs_budget.saturating_sub(used);
        let written = paint.write(
            col,
            y,
            &truncate(label, remaining),
            fg_style(base, *color, dimmed),
        );
        col += written;
        used += written;
        if cell_width(label) > remaining {
            break;
        }
    }

    let after_refs = budget.saturating_sub(used);
    if after_refs > 2 && !commit.subject.is_empty() {
        col += paint.write(col, y, "  ", base);
        paint.write(
            col,
            y,
            &truncate(&commit.subject, after_refs - 2),
            fg_style(base, theme.tree.name, dimmed),
        );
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
    let (text_x, text_width, fields) = entry_columns(area, graph_end, !cells.is_empty());
    paint_refs_and_subject(
        paint,
        Rect::new(text_x, area.y, text_width, 1),
        commit,
        theme,
        base,
        dimmed,
    );

    let texts = [
        short_author(&commit.author),
        short_date(&commit.date),
        commit.hash.as_str(),
    ];
    let colors = [theme.tree.name, theme.tree.heading, theme.tree.previous];
    for index in 0..3 {
        let (field_x, field_width) = fields[index];
        if field_width > 0 {
            paint.write(
                field_x,
                area.y,
                &truncate(texts[index], field_width),
                fg_style(base, colors[index], dimmed),
            );
        }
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
    let theme = use_context::<Ui>(scope).theme;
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
                paint_entry(paint, &commit, &cells, &theme, base, dimmed);
            }),
            ..
        }
    }
}
