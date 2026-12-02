//! Behavioral flex layout tests across `Row`, `Column`, `Stack`, and `too_small` fallbacks.

use std::cell::RefCell;
use std::rc::Rc;

use loom::ratatui::layout::Rect;
use loom::testing::Harness;
use loom::{
    Basis, Canvas, CanvasProps, Element, Layout, Node, Paint, Row, RowProps, Scope, Stack,
    StackProps, Text, TextProps, component, rsx,
};

fn probe_canvas(log: Rc<RefCell<Vec<Rect>>>, layout: Layout) -> Node {
    rsx! {
        Canvas {
            layout,
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                log.borrow_mut().push(paint.area());
            }),
            ..
        }
    }
}

#[component]
fn ProbeRow(
    scope: &mut Scope,
    gap: u16,
    layouts: Vec<Layout>,
    log: Rc<RefCell<Vec<Rect>>>,
) -> Node {
    let _ = scope;
    let gap = *gap;
    let children: Vec<Node> = layouts
        .iter()
        .enumerate()
        .map(|(index, layout)| {
            let log = Rc::clone(log);
            rsx! {
                Canvas {
                    key: index,
                    layout: *layout,
                    paint: Rc::new(move |paint: &mut Paint<'_>| {
                        log.borrow_mut().push(paint.area());
                    }),
                    ..
                }
            }
        })
        .collect();
    <Row as Element>::build(
        RowProps {
            layout: Layout {
                grow: 1,
                gap,
                ..Default::default()
            },
            children,
            ..Default::default()
        },
        None,
    )
}

fn measure_row(width: u16, height: u16, gap: u16, layouts: Vec<Layout>) -> Vec<Rect> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut h = Harness::new::<ProbeRow>(
        ProbeRowProps {
            gap,
            layouts,
            log: Rc::clone(&log),
        },
        width,
        height,
    );
    h.force_draw();
    log.borrow().clone()
}

fn across(width: u16, gap: u16, layouts: Vec<Layout>) -> Vec<u16> {
    measure_row(width, 10, gap, layouts)
        .into_iter()
        .map(|rect| rect.width)
        .collect()
}

#[test]
fn fixed_and_percent_children_resolve_exact_shares_and_gaps() {
    #[component]
    fn FixedOverContent(scope: &mut Scope, log: Rc<RefCell<Vec<Rect>>>) -> Node {
        let _ = scope;
        let log = Rc::clone(log);
        rsx! {
            Row {
                Text {
                    text: "a very long string far wider than twenty cells".into(),
                    layout: Layout {
                        basis: Basis::Length(20),
                        ..Default::default()
                    },
                    ..
                }
                {probe_canvas(log, Layout { grow: 1, ..Default::default() })}
            }
        }
    }

    let log = Rc::new(RefCell::new(Vec::new()));
    let mut h = Harness::new::<FixedOverContent>(
        FixedOverContentProps {
            log: Rc::clone(&log),
        },
        50,
        2,
    );
    h.force_draw();
    assert_eq!(log.borrow()[0].x, 20);
    assert_eq!(log.borrow()[0].width, 30);

    let pct = across(
        80,
        0,
        vec![Layout {
            basis: Basis::Percent(25),
            shrink: 0,
            ..Default::default()
        }],
    );
    assert_eq!(pct, vec![20]);

    let gapped = across(
        10,
        2,
        vec![
            Layout {
                grow: 1,
                basis: Basis::Length(0),
                ..Default::default()
            },
            Layout {
                grow: 1,
                basis: Basis::Length(0),
                ..Default::default()
            },
        ],
    );
    assert_eq!(gapped, vec![4, 4]);
}

#[test]
fn growing_and_shrinking_children_split_space_deterministically() {
    let grown = across(
        100,
        0,
        vec![
            Layout {
                basis: Basis::Length(40),
                grow: 0,
                shrink: 0,
                ..Default::default()
            },
            Layout {
                grow: 1,
                basis: Basis::Length(0),
                ..Default::default()
            },
            Layout {
                grow: 1,
                basis: Basis::Length(0),
                ..Default::default()
            },
        ],
    );
    assert_eq!(grown, vec![40, 30, 30]);

    let shrunk = across(
        60,
        0,
        vec![
            Layout {
                basis: Basis::Length(80),
                shrink: 1,
                ..Default::default()
            },
            Layout {
                basis: Basis::Length(20),
                shrink: 1,
                ..Default::default()
            },
        ],
    );
    assert_eq!(shrunk.iter().sum::<u16>(), 60);
    assert!(80 - shrunk[0] > 20 - shrunk[1]);

    let three_way = || {
        across(
            100,
            0,
            vec![
                Layout {
                    grow: 1,
                    basis: Basis::Length(0),
                    ..Default::default()
                };
                3
            ],
        )
    };
    assert_eq!(three_way(), vec![34, 33, 33]);
    assert_eq!(three_way(), three_way());
}

#[test]
fn explorer_divider_viewer_split_preserves_minimums_and_cross_axis_bounds() {
    let split = |width| {
        across(
            width,
            0,
            vec![
                Layout {
                    basis: Basis::Length(40),
                    shrink: 1,
                    min_width: 8,
                    ..Default::default()
                },
                Layout {
                    basis: Basis::Length(1),
                    shrink: 0,
                    grow: 0,
                    ..Default::default()
                },
                Layout {
                    grow: 1,
                    basis: Basis::Length(0),
                    shrink: 0,
                    min_width: 20,
                    ..Default::default()
                },
            ],
        )
    };
    assert_eq!(split(80), vec![40, 1, 39]);
    assert_eq!(split(50), vec![29, 1, 20]);
    assert_eq!(split(29), vec![8, 1, 20]);

    let row_rects = measure_row(
        10,
        7,
        0,
        vec![Layout {
            grow: 1,
            ..Default::default()
        }],
    );
    assert_eq!(row_rects[0].height, 7);

    #[component]
    fn ProbeStack(scope: &mut Scope, log: Rc<RefCell<Vec<Rect>>>) -> Node {
        let _ = scope;
        let a = Rc::clone(log);
        let b = Rc::clone(log);
        rsx! {
            Stack {
                layout: Layout {
                    grow: 1,
                    ..Default::default()
                },
                ..
                {probe_canvas(a, Layout::default())}
                {probe_canvas(b, Layout::default())}
            }
        }
    }

    let stack_log = Rc::new(RefCell::new(Vec::new()));
    let mut stack_h = Harness::new::<ProbeStack>(
        ProbeStackProps {
            log: Rc::clone(&stack_log),
        },
        10,
        4,
    );
    stack_h.force_draw();
    let expected = Rect {
        x: 0,
        y: 0,
        width: 10,
        height: 4,
    };
    assert_eq!(*stack_log.borrow(), vec![expected, expected]);
}

#[test]
fn too_small_fallback_is_monotonic_as_screen_widens() {
    #[component]
    fn GuardedSplit(scope: &mut Scope) -> Node {
        let _ = scope;
        rsx! {
            Row {
                layout: Layout {
                    grow: 1,
                    ..Default::default()
                },
                too_small: Some(rsx! { "TOO_SMALL" }),
                ..
                Text {
                    text: "left".into(),
                    layout: Layout {
                        basis: Basis::Length(40),
                        shrink: 1,
                        min_width: 8,
                        ..Default::default()
                    },
                    ..
                }
                Text {
                    text: "right".into(),
                    layout: Layout {
                        grow: 1,
                        basis: Basis::Length(0),
                        min_width: 20,
                        ..Default::default()
                    },
                    ..
                }
            }
        }
    }

    let fits = |width: u16| {
        let mut h = Harness::new::<GuardedSplit>(GuardedSplitProps {}, width, 4);
        h.screen_line(0).contains("left") && h.screen_line(0).contains("right")
    };
    assert!(!fits(10));
    assert!(!fits(27));
    assert!(fits(28));
    for width in 1..120u16 {
        if fits(width) {
            assert!(fits(width + 1), "fits at {width} but not at {}", width + 1);
        }
    }
}
