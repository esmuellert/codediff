//! A two-pane horizontal split with a draggable seam.

use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Row, RowProps, Scope, SetState,
    component, crossterm::event::MouseButton, rsx, use_ref,
};

use super::border::{Border, BorderProps};

const MIN_SIDEBAR_WIDTH: u16 = 16;
const MIN_CONTENT_OUTER_WIDTH: u16 = 28;

#[derive(Clone, Copy)]
struct Drag {
    origin_x: u16,
    origin_size: u16,
}

fn clamp_size(raw: i32, row_width: u16) -> u16 {
    let max_size = row_width
        .saturating_sub(MIN_CONTENT_OUTER_WIDTH)
        .saturating_sub(4)
        .max(MIN_SIDEBAR_WIDTH);
    raw.clamp(i32::from(MIN_SIDEBAR_WIDTH), i32::from(max_size)) as u16
}

#[component]
pub fn Split(
    scope: &mut Scope,
    size: u16,
    set_size: SetState<u16>,
    children: loom::Children,
) -> Node {
    assert_eq!(children.len(), 2, "Split requires exactly two children");
    let sidebar = children[0].clone();
    let content = children[1].clone();

    let drag = use_ref(scope, || None::<Drag>);
    let row_ref = use_ref(scope, || None::<loom::NodeHandle>);
    let sidebar_ref = use_ref(scope, || None::<loom::NodeHandle>);
    let set_size = *set_size;

    let listeners = Listeners::new()
        .on_mouse_down(move |mouse| {
            if mouse.button == Some(MouseButton::Left)
                && let Some(sidebar) = sidebar_ref.current().as_ref()
            {
                let area = sidebar.area();
                let seam_x = area.right();
                let in_seam_y =
                    mouse.at.y >= area.y.saturating_sub(1) && mouse.at.y <= area.bottom();
                if (mouse.at.x == seam_x || mouse.at.x == seam_x.saturating_add(1)) && in_seam_y {
                    let origin_size = area.width.saturating_add(2).saturating_sub(4);
                    *drag.current() = Some(Drag {
                        origin_x: mouse.at.x,
                        origin_size,
                    });
                    loom::capture_pointer();
                    return Bubble::Stop;
                }
            }
            Bubble::Continue
        })
        .on_mouse_move(move |mouse| {
            if mouse.button == Some(MouseButton::Left)
                && let Some(active) = *drag.current()
                && let Some(row) = row_ref.current().as_ref()
            {
                let dx = i32::from(mouse.at.x) - i32::from(active.origin_x);
                let next = clamp_size(i32::from(active.origin_size) + dx, row.area().width);
                set_size(&move |_| next);
                return Bubble::Stop;
            }
            Bubble::Continue
        })
        .on_mouse_up(move |_| {
            if drag.current().take().is_some() {
                loom::release_pointer();
                return Bubble::Stop;
            }
            Bubble::Continue
        });

    rsx! {
        Row {
            ref: Some(row_ref),
            listeners,
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Border {
                layout: Layout { basis: Basis::Length(*size), shrink: 1, ..Default::default() },
                Column {
                    ref: Some(sidebar_ref),
                    layout: Layout { grow: 1, ..Default::default() },
                    ..,
                    { sidebar }
                }
            }
            Border {
                layout: Layout { grow: 1, ..Default::default() },
                { content }
            }
        }
    }
}
