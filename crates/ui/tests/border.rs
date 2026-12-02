//! Tests for the Border component.

use std::rc::Rc;

use loom::testing::Harness;
use loom::{
    Basis, Column, ColumnProps, Layout, Node, NodeHandle, Scope, Scroll, ScrollOffset, ScrollProps,
    Text, TextProps, component, rsx, use_layout_effect, use_ref, use_scroll,
};
use ui::Theme;
use ui::components::border::{Border, BorderProps};
use ui::components::{Context, Ui};

#[component]
fn Inner(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! { Text { text: "hi".into(), .. } }
}

/// A child that takes focus on mount.
#[component]
fn Focusable(scope: &mut Scope) -> Node {
    let self_ref = use_ref(scope, || None::<NodeHandle>);
    use_layout_effect(scope, (), move || {
        if let Some(node) = self_ref.current().as_ref() {
            node.focus();
        }
    });
    rsx! {
        Column {
            ref: Some(self_ref),
            focusable: true,
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Text { text: "hi".into(), .. }
        }
    }
}

fn ctx() -> Context {
    Context {
        theme: Rc::new(Theme::DARK),
        ..Context::default()
    }
}

#[test]
fn a_border_draws_rounded_corners() {
    let mut h = Harness::new::<Border>(
        BorderProps {
            layout: Layout {
                grow: 1,
                ..Default::default()
            },
            children: vec![rsx! { Inner {} }],
        },
        10,
        5,
    )
    .provide::<Ui>(ctx());
    h.draw();
    let top = h.screen_line(0);
    let bottom = h.screen_line(4);
    assert!(top.contains('╭'), "top left corner: {:?}", top);
    assert!(top.contains('╮'), "top right corner: {:?}", top);
    assert!(bottom.contains('╰'), "bottom left corner: {:?}", bottom);
    assert!(bottom.contains('╯'), "bottom right corner: {:?}", bottom);
}

#[component]
fn ScrolledBorder(scope: &mut Scope, sticky: bool) -> Node {
    let (view, handle) = use_scroll(scope, || ScrollOffset::ZERO);
    rsx! {
        Scroll {
            view,
            handle: Some(handle),
            wheel_step: 3,
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Border {
                layout: Layout {
                    basis: Basis::Length(7),
                    shrink: 0,
                    sticky: *sticky,
                    ..Default::default()
                },
                Column {
                    layout: Layout { grow: 1, ..Default::default() },
                    ..,
                    Text { text: "one".into(), .. }
                    Text { text: "two".into(), .. }
                    Text { text: "three".into(), .. }
                }
            }
        }
    }
}

#[test]
fn a_scrolled_border_does_not_draw_its_offscreen_top_edge() {
    let mut h = Harness::new::<ScrolledBorder>(ScrolledBorderProps { sticky: false }, 10, 4)
        .provide::<Ui>(ctx());
    h.force_draw().force_draw();
    assert!(h.screen_line(0).starts_with('╭'));

    h.wheel(1, 1, 1).force_draw();
    let top = h.screen_line(0);
    assert!(top.starts_with('│'), "{top:?}");
    assert!(top.ends_with('│'), "{top:?}");
}

#[test]
fn a_sticky_border_pins_its_top_edge_until_its_bottom_edge_pushes_it_off() {
    let mut h = Harness::new::<ScrolledBorder>(ScrolledBorderProps { sticky: true }, 10, 4)
        .provide::<Ui>(ctx());
    h.force_draw().force_draw();
    assert!(h.screen_line(0).starts_with('╭'));

    // `ScrolledBorder` has height 11 (`7 + 4`), `wheel_step: 3` -> at `scroll_y = 3`, `bottom = 7 >= 2`:
    // top edge stays pinned at row 0!
    h.wheel(1, 1, 1).force_draw();
    let top = h.screen_line(0);
    assert!(top.starts_with('╭') && top.ends_with('╮'), "{top:?}");

    // Resize viewport to 2 (`max_y = 9`) and scroll to `scroll_y = 9` (`bottom = 1`, right above `╰───╯` at row 1):
    // top edge pushes off to reveal `│...│`!
    h.resize(10, 2).force_draw();
    h.wheel(1, 1, 1).wheel(1, 1, 1).force_draw();
    let push_off_top = h.screen_line(0);
    let push_off_bottom = h.screen_line(1);
    assert!(
        push_off_top.starts_with('│') && push_off_top.ends_with('│'),
        "{push_off_top:?}"
    );
    assert!(
        push_off_bottom.starts_with('╰') && push_off_bottom.ends_with('╯'),
        "{push_off_bottom:?}"
    );
}

#[test]
fn a_focused_border_has_a_different_colour() {
    // A border with a focusable child that takes focus on mount.
    let mut focused = Harness::new::<Border>(
        BorderProps {
            layout: Layout {
                grow: 1,
                ..Default::default()
            },
            children: vec![rsx! { Focusable {} }],
        },
        10,
        5,
    )
    .provide::<Ui>(ctx());
    for _ in 0..4 {
        focused.force_draw();
    }

    // A border with no focusable child.
    let mut unfocused = Harness::new::<Border>(
        BorderProps {
            layout: Layout {
                grow: 1,
                ..Default::default()
            },
            children: vec![rsx! { Inner {} }],
        },
        10,
        5,
    )
    .provide::<Ui>(ctx());
    unfocused.draw();

    let focused_corner = focused.style_at(0, 0);
    let unfocused_corner = unfocused.style_at(0, 0);
    assert_ne!(
        focused_corner.fg, unfocused_corner.fg,
        "focused and unfocused borders have different colours"
    );
}

#[test]
fn focusing_an_inner_border_leaves_an_outer_border_unfocused() {
    let mut nested = Harness::new::<Border>(
        BorderProps {
            layout: Layout {
                grow: 1,
                ..Default::default()
            },
            children: vec![rsx! {
                Border {
                    layout: Layout { grow: 1, ..Default::default() },
                    Focusable {}
                }
            }],
        },
        14,
        7,
    )
    .provide::<Ui>(ctx());
    for _ in 0..4 {
        nested.force_draw();
    }

    let focused_fg = Theme::DARK.normal.patch(Theme::DARK.border_focused).fg;
    let unfocused_fg = Theme::DARK.normal.patch(Theme::DARK.border).fg;
    assert_eq!(nested.style_at(0, 0).fg, unfocused_fg);
    assert_eq!(nested.style_at(1, 1).fg, focused_fg);
}
