use std::cell::Cell;
use std::rc::Rc;

use loom::testing::Harness;
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, Scroll, ScrollOffset,
    ScrollProps, Stack, StackProps, Text, TextProps, component, rsx, use_scroll,
};
use ratatui::style::Style;

#[component]
fn StickyCards(scope: &mut Scope, clicked: Rc<Cell<&'static str>>) -> Node {
    let (view, handle) = use_scroll(scope, || ScrollOffset::ZERO);
    let click_header = Rc::clone(clicked);
    let click_body = Rc::clone(clicked);

    rsx! {
        Scroll {
            view,
            handle: Some(handle),
            wheel_step: 1,
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Column {
                layout: Layout { gap: 0, ..Default::default() },
                ..,
                Column {
                    layout: Layout { basis: Basis::Length(5), shrink: 0, ..Default::default() },
                    ..,
                    Column {
                        listeners: Listeners::new().on_mouse_down(move |_| {
                            click_header.set("header");
                            Bubble::Stop
                        }),
                        layout: Layout {
                            basis: Basis::Length(1),
                            shrink: 0,
                            sticky: true,
                            fill: Some(Style::default()),
                            ..Default::default()
                        },
                        ..,
                        Text { text: "HDR1".into(), .. }
                    }
                    Column {
                        listeners: Listeners::new().on_mouse_down(move |_| {
                            click_body.set("body");
                            Bubble::Stop
                        }),
                        layout: Layout { basis: Basis::Length(4), shrink: 0, ..Default::default() },
                        ..,
                        Text { text: "row1_long".into(), .. }
                        Text { text: "row2_long".into(), .. }
                        Text { text: "row3_long".into(), .. }
                        Text { text: "END1".into(), .. }
                    }
                }
                Column {
                    layout: Layout { basis: Basis::Length(4), shrink: 0, ..Default::default() },
                    ..,
                    Column {
                        layout: Layout {
                            basis: Basis::Length(1),
                            shrink: 0,
                            sticky: true,
                            fill: Some(Style::default()),
                            ..Default::default()
                        },
                        ..,
                        Text { text: "HDR2".into(), .. }
                    }
                    Text { text: "two_a".into(), .. }
                    Text { text: "two_b".into(), .. }
                    Text { text: "two_c".into(), .. }
                }
            }
        }
    }
}

#[test]
fn sticky_pins_paints_above_siblings_pushes_off_at_parent_bottom_and_hit_tests() {
    let clicked = Rc::new(Cell::new("none"));
    let mut h = Harness::new::<StickyCards>(
        StickyCardsProps {
            clicked: Rc::clone(&clicked),
        },
        10,
        3,
    );
    h.force_draw().force_draw();
    assert_eq!(h.screen(), vec!["HDR1", "row1_long", "row2_long"]);

    // Scroll 1 row: HDR1 stays pinned at row 0 and clears trailing cells of `row1_long`.
    h.wheel(0, 0, 1).force_draw();
    assert_eq!(h.screen(), vec!["HDR1", "row2_long", "row3_long"]);

    // Hit-testing: row 0 hits the sticky header, row 1 hits the scrolling body underneath.
    h.click(1, 0).force_draw();
    assert_eq!(clicked.get(), "header");
    h.click(1, 1).force_draw();
    assert_eq!(clicked.get(), "body");

    // Scroll to y = 4 (last row of section 1): HDR1 sits at parent bottom (row 0), HDR2 enters at row 1.
    for _ in 0..3 {
        h.wheel(0, 0, 1).force_draw();
    }
    assert_eq!(h.screen(), vec!["HDR1", "HDR2", "two_a"]);

    // Scroll 1 more row (y = 5): section 1 pushed completely off, HDR2 takes over row 0.
    h.wheel(0, 0, 1).force_draw();
    assert_eq!(h.screen(), vec!["HDR2", "two_a", "two_b"]);
}

#[component]
fn StackOverlayOverStickyScroll(
    scope: &mut Scope,
    open: bool,
    clicked: Rc<Cell<&'static str>>,
) -> Node {
    let (view, handle) = use_scroll(scope, || ScrollOffset::ZERO);
    let click_header = Rc::clone(clicked);
    let click_overlay = Rc::clone(clicked);
    let overlay = if *open {
        rsx! {
            Column {
                key: 1u32,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Column {
                    listeners: Listeners::new().on_mouse_down(move |_| {
                        click_overlay.set("overlay");
                        Bubble::Stop
                    }),
                    layout: Layout {
                        basis: Basis::Length(2),
                        shrink: 0,
                        fill: Some(Style::default()),
                        ..Default::default()
                    },
                    ..,
                    Text { text: "MENU_ROW_0  ".into(), .. }
                    Text { text: "MENU_ROW_1  ".into(), .. }
                }
            }
        }
    } else {
        Node::Empty
    };

    rsx! {
        Stack {
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Scroll {
                key: 0u32,
                view,
                handle: Some(handle),
                wheel_step: 1,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Column {
                    layout: Layout { basis: Basis::Length(6), shrink: 0, ..Default::default() },
                    ..,
                    Column {
                        listeners: Listeners::new().on_mouse_down(move |_| {
                            click_header.set("sticky_header");
                            Bubble::Stop
                        }),
                        layout: Layout {
                            basis: Basis::Length(2),
                            shrink: 0,
                            sticky: true,
                            fill: Some(Style::default()),
                            ..Default::default()
                        },
                        ..,
                        Text { text: "STICKY_TOP__".into(), .. }
                        Text { text: "STICKY_HDR__".into(), .. }
                    }
                    Text { text: "body_line_1".into(), .. }
                    Text { text: "body_line_2".into(), .. }
                    Text { text: "body_line_3".into(), .. }
                    Text { text: "body_line_4".into(), .. }
                }
            }
            { overlay }
        }
    }
}

#[test]
fn an_outer_stack_overlay_paints_and_hits_above_sticky_scroll_children() {
    let clicked = Rc::new(Cell::new("none"));
    let mut h = Harness::new::<StackOverlayOverStickyScroll>(
        StackOverlayOverStickyScrollProps {
            open: false,
            clicked: Rc::clone(&clicked),
        },
        12,
        4,
    );
    h.force_draw().force_draw();

    // Scroll down first so the inner sticky header is actively pinned over `body_line_1`.
    h.wheel(0, 3, 1).force_draw();
    assert_eq!(
        h.screen(),
        vec!["STICKY_TOP__", "STICKY_HDR__", "body_line_2", "body_line_3"]
    );

    // Now open the outer `Stack` overlay (child 1): it must paint AND hit-test
    // above the actively pinned sticky header inside `Scroll` (child 0)!
    h.set_props::<StackOverlayOverStickyScroll>(StackOverlayOverStickyScrollProps {
        open: true,
        clicked: Rc::clone(&clicked),
    })
    .force_draw();
    assert_eq!(
        h.screen(),
        vec!["MENU_ROW_0", "MENU_ROW_1", "body_line_2", "body_line_3"]
    );

    h.click(2, 0).force_draw();
    assert_eq!(clicked.get(), "overlay");
    h.click(2, 1).force_draw();
    assert_eq!(clicked.get(), "overlay");
}
