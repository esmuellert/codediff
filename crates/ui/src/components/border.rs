//! A rounded box around its children.
//!
//! Detects focus through loom's bubbling `on_focus` / `on_blur` — when
//! anything inside the box takes focus, the border brightens. When
//! `layout.sticky` is set inside a vertical `Scroll`, its top edge pins to the
//! top of the viewport until pushed off by the bottom edge.

use std::rc::Rc;

use loom::{
    Basis, Bubble, Canvas, CanvasProps, Column, ColumnProps, Edges, Layout, Listeners, Node, Scope,
    Stack, StackProps, component, crossterm::event::MouseButton, rsx, use_context, use_ref,
    use_state,
};
use ratatui::style::Style;

use super::context::Ui;

fn draw_one_border(paint: &mut loom::Paint<'_>, style: Style, include_top: bool) {
    let rect = paint.content_area();
    if rect.width < 2 || rect.height < 2 {
        return;
    }
    let (left, top) = paint.origin();
    let right = left.saturating_add(i64::from(rect.width) - 1);
    let bottom = top.saturating_add(i64::from(rect.height) - 1);
    if include_top {
        for x in left..=right {
            set_border_cell(paint, x, top, "─", style);
        }
    }
    for x in left..=right {
        set_border_cell(paint, x, bottom, "─", style);
    }
    let side_start = if include_top {
        top.saturating_add(1)
    } else {
        top
    };
    for y in side_start..bottom {
        set_border_cell(paint, left, y, "│", style);
        set_border_cell(paint, right, y, "│", style);
    }
    if include_top {
        set_border_cell(paint, left, top, "╭", style);
        set_border_cell(paint, right, top, "╮", style);
    }
    set_border_cell(paint, left, bottom, "╰", style);
    set_border_cell(paint, right, bottom, "╯", style);
}

fn draw_top_border(paint: &mut loom::Paint<'_>, style: Style) {
    let area = paint.area();
    if area.width < 2 || area.height == 0 {
        return;
    }
    let left = area.x;
    let right = area.right() - 1;
    for x in left..=right {
        paint.set(x, area.y, "─", style);
    }
    paint.set(left, area.y, "╭", style);
    paint.set(right, area.y, "╮", style);
}

fn set_border_cell(paint: &mut loom::Paint<'_>, x: i64, y: i64, symbol: &str, style: Style) {
    if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
        paint.set(x, y, symbol, style);
    }
}

#[component]
pub fn Border(scope: &mut Scope, layout: Layout, children: loom::Children) -> Node {
    let theme = use_context::<Ui>(scope).theme;

    let (focused, set_focused) = use_state(scope, || false);
    let border_ref = use_ref(scope, || None::<loom::NodeHandle>);
    let on = set_focused;
    let off = on;
    let listeners = Listeners::new()
        .on_focus(move |_| {
            on(&|_| true);
            Bubble::Stop
        })
        .on_blur(move |_| {
            off(&|_| false);
            Bubble::Stop
        })
        .on_mouse_down(move |mouse| {
            if mouse.button == Some(MouseButton::Left)
                && let Some(handle) = border_ref.current().as_ref()
            {
                let area = handle.area();
                let on_edge = mouse.local.x == 0
                    || mouse.local.y == 0
                    || mouse.local.x + 1 == area.width
                    || mouse.local.y + 1 == area.height;
                if on_edge {
                    handle.focus_tab_stop();
                    return Bubble::Continue;
                }
            }
            Bubble::Continue
        });

    let border_style = if focused {
        theme.normal.patch(theme.border_focused)
    } else {
        theme.normal.patch(theme.border)
    };
    let fill = theme.normal;

    let sticky = layout.sticky;
    let mut outer = *layout;
    outer.sticky = false;
    if let Basis::Length(w) = outer.basis {
        outer.basis = Basis::Length(w + 4);
    }
    outer.min_width = outer.min_width.max(3);
    outer.min_height = outer.min_height.max(3);
    if outer.fill.is_none() {
        outer.fill = Some(fill);
    }

    let sticky_top_node = if sticky {
        rsx! {
            Column {
                key: 1u32,
                layout: Layout {
                    grow: 1,
                    pad: Edges { top: 0, right: 0, bottom: 2, left: 0 },
                    ..Default::default()
                },
                ..,
                Canvas {
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        sticky: true,
                        fill: Some(fill),
                        ..Default::default()
                    },
                    paint: Rc::new(move |paint: &mut loom::Paint<'_>| {
                        draw_top_border(paint, border_style);
                    }),
                    ..
                }
            }
        }
    } else {
        Node::Empty
    };

    rsx! {
        Stack {
            ref: Some(border_ref),
            layout: outer,
            listeners,
            ..,
            Canvas {
                key: 0u32,
                layout: Layout { grow: 1, ..Default::default() },
                paint: Rc::new(move |paint: &mut loom::Paint<'_>| {
                    draw_one_border(paint, border_style, !sticky);
                }),
                ..
            }
            { sticky_top_node }
            Column {
                key: 2u32,
                layout: Layout { grow: 1, pad: Edges { top: 1, right: 1, bottom: 1, left: 1 }, ..Default::default() },
                ..,
                { children.clone() }
            }
        }
    }
}
