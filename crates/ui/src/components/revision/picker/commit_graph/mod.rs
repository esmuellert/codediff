//! Topological commit graph lane layout and glyph cell routing.

mod jump;
mod lanes;
mod spotlight;
mod symbols;
mod trunk;

use std::rc::Rc;

use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Paint, Scope, component, rsx, use_context,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

pub(super) use jump::{JumpHistory, PendingJumpEvent, use_pending_jump};
pub use lanes::{CommitGraph, DEFAULT_MAX_EDGE_SPAN};
pub use spotlight::{Spotlight, SpotlightSelection, SpotlightTarget};
pub use symbols::{
    GraphCell, GraphColor, SymbolSet, format_cells, graph_end_x, max_graph_width_for_pane,
};

use crate::components::context::Ui;
use crate::theme::{Rgb, Theme, blend};

pub(super) fn paint_graph_cells(
    paint: &mut Paint<'_>,
    area: Rect,
    cells: &[GraphCell],
    theme: &Theme,
    base: Style,
    color_of: fn(GraphColor, &Theme) -> Color,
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
            let style = dim_style(base, color_of(cell.node_color, theme), cell.node_dimmed);
            paint.set(x, area.y, cell.node, style);
        }
        if x.saturating_add(1) < right && cell.link != " " {
            let style = dim_style(base, color_of(cell.link_color, theme), cell.link_dimmed);
            paint.set(x + 1, area.y, cell.link, style);
        }
    }
    graph_end_x(area.x, area.width, cells)
}

#[component]
pub(in crate::components::revision::picker) fn GraphTail(
    scope: &mut Scope,
    cells: Rc<[GraphCell]>,
    color_of: fn(GraphColor, &Theme) -> Color,
) -> LoomNode {
    let theme = use_context::<Ui>(scope).theme;
    let base = theme.normal;
    let cells = Rc::clone(cells);
    let color_of = *color_of;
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
                for x in area.x..area.right() {
                    paint.set(x, area.y, " ", base);
                }
                if area.width > 1 {
                    paint_graph_cells(paint, area, &cells, &theme, base, color_of);
                }
            }),
            ..
        }
    }
}

fn dim_style(base: Style, fg: Color, dimmed: bool) -> Style {
    if !dimmed {
        return base.fg(fg);
    }
    match (fg, base.bg) {
        (Color::Rgb(fr, fg_g, fb), Some(Color::Rgb(br, bg_g, bb))) => {
            base.fg(Color::from(blend(Rgb(fr, fg_g, fb), Rgb(br, bg_g, bb), 30)))
        }
        _ => base.fg(fg),
    }
}
