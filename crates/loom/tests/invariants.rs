//! Invariant tests for rendering, state, layout, and effects.

use std::cell::RefCell;
use std::rc::Rc;

use loom::testing::Harness;
use loom::{
    Basis, Bubble, Canvas, CanvasProps, Column, ColumnProps, Layout, Listeners, Node, Row,
    RowProps, Scope, Text, TextProps, component, rsx, use_effect, use_exit, use_memo, use_ref,
    use_state,
};

#[component]
fn Hello(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! { "hello" }
}

#[test]
fn a_component_paints_its_text() {
    let mut screen = Harness::new::<Hello>(HelloProps {}, 10, 1);
    assert_eq!(screen.screen_line(0), "hello");
}

#[component]
fn Two(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Row {
            Text { text: "ab".into(), layout: Layout { basis: Basis::Length(2), ..Default::default() }, .. }
            Text { text: "cd".into(), layout: Layout { basis: Basis::Length(2), ..Default::default() }, .. }
        }
    }
}

#[test]
fn a_horizontal_flex_container_places_its_children_across() {
    let mut screen = Harness::new::<Two>(TwoProps {}, 10, 1);
    assert_eq!(screen.screen_line(0), "abcd");
}

#[component]
fn Stacked(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Column {
            "top"
            "bottom"
        }
    }
}

#[test]
fn a_column_places_its_children_down() {
    let mut screen = Harness::new::<Stacked>(StackedProps {}, 10, 2);
    assert_eq!(screen.screen(), vec!["top", "bottom"]);
}

/// A component that counts up when a key arrives, so a test can drive it.
/// The canvas asks for one terminal line, because a canvas measures as nothing.
#[component]
fn Counter(scope: &mut Scope) -> Node {
    let (n, set) = use_state(scope, || 0u32);
    let text: Rc<str> = format!("n={n}").into();
    rsx! {
        Canvas {
            layout: Layout { basis: Basis::Length(1), ..Default::default() },
            focusable: true,
            listeners: Listeners::new().on_key(move |_| {
                set(&|n| n + 1);
                Bubble::Stop
            }),
            paint: {
                let text = text.clone();
                Rc::new(move |brush: &mut loom::Paint<'_>| {
                    let area = brush.area();
                    brush.write(area.x, area.y, &text, Default::default());
                })
            },
            ..
        }
    }
}

#[test]
fn a_component_reads_its_own_state() {
    let mut screen = Harness::new::<Counter>(CounterProps {}, 10, 1);
    assert_eq!(screen.screen_line(0), "n=0");
}

/// Repeated draws are stable.
#[test]
fn two_draws_with_nothing_between_them_agree() {
    let mut screen = Harness::new::<Counter>(CounterProps {}, 10, 1);
    let first = screen.screen();
    let second = screen.force_draw().screen();
    assert_eq!(first, second);
}

#[test]
fn a_key_reaches_the_focused_node_and_state_moves() {
    let mut screen = Harness::new::<Counter>(CounterProps {}, 10, 1);
    screen.draw();
    screen.click(0, 0);
    screen.press(crokey::key!(a));
    assert_eq!(screen.screen_line(0), "n=1");
    screen.press(crokey::key!(a));
    assert_eq!(screen.screen_line(0), "n=2");
}

/// Child state survives a parent re-render.
#[component]
fn Parent(scope: &mut Scope, tag: u32) -> Node {
    let _ = scope;
    let text: Rc<str> = format!("tag={tag}").into();
    rsx! {
        Column {
            Text { text, .. }
            Counter {}
        }
    }
}

#[test]
fn a_component_at_the_same_place_keeps_its_state() {
    let mut screen = Harness::new::<Parent>(ParentProps { tag: 1 }, 12, 2);
    screen.draw();
    screen.click(0, 1);
    screen.press(crokey::key!(a));
    assert_eq!(screen.screen_line(1), "n=1");

    // The parent renders again with new props; the child's state stands.
    screen.set_props::<Parent>(ParentProps { tag: 2 });
    assert_eq!(screen.screen_line(0), "tag=2");
    assert_eq!(screen.screen_line(1), "n=1");
}

/// A different component at the same position starts fresh.
#[component]
fn Swap(scope: &mut Scope, other: bool) -> Node {
    let _ = scope;
    rsx! {
        if *other {
            Hello {}
        } else {
            Counter {}
        }
    }
}

#[test]
fn a_different_component_at_the_same_place_starts_fresh() {
    let mut screen = Harness::new::<Swap>(SwapProps { other: false }, 10, 1);
    screen.draw();
    screen.click(0, 0);
    screen.press(crokey::key!(a));
    assert_eq!(screen.screen_line(0), "n=1");

    screen.set_props::<Swap>(SwapProps { other: true });
    assert_eq!(screen.screen_line(0), "hello");

    // Back again: a fresh Counter, because Hello stood in its place.
    screen.set_props::<Swap>(SwapProps { other: false });
    assert_eq!(screen.screen_line(0), "n=0");
}

/// Effect cleanup runs before the next setup.
#[component]
fn Effecting(scope: &mut Scope, tag: u32, log: Rc<RefCell<Vec<String>>>) -> Node {
    let tag = *tag;
    let log = log.clone();
    use_effect(scope, tag, move || {
        log.borrow_mut().push(format!("setup {tag}"));
        move || log.borrow_mut().push(format!("cleanup {tag}"))
    });
    rsx! { "x" }
}

#[test]
fn a_cleanup_runs_before_the_next_setup() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut screen = Harness::new::<Effecting>(
        EffectingProps {
            tag: 1,
            log: log.clone(),
        },
        4,
        1,
    );
    screen.draw();
    assert_eq!(&*log.borrow(), &["setup 1"]);

    screen.set_props::<Effecting>(EffectingProps {
        tag: 2,
        log: log.clone(),
    });
    screen.draw();
    assert_eq!(&*log.borrow(), &["setup 1", "cleanup 1", "setup 2"]);
}

/// An effect with `()` deps runs once, however many frames pass.
#[component]
fn Once(scope: &mut Scope, log: Rc<RefCell<Vec<String>>>) -> Node {
    let log = log.clone();
    use_effect(scope, (), move || log.borrow_mut().push("once".into()));
    rsx! { "x" }
}

#[test]
fn an_effect_with_no_deps_runs_once() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut screen = Harness::new::<Once>(OnceProps { log: log.clone() }, 4, 1);
    screen.draw();
    screen.force_draw();
    screen.force_draw();
    assert_eq!(log.borrow().len(), 1);
}

/// A memo hands back the same `Rc` while its deps hold still.
#[component]
fn Memoing(scope: &mut Scope, tag: u32, seen: Rc<RefCell<Vec<usize>>>) -> Node {
    let value = use_memo(scope, *tag, || format!("computed {tag}"));
    seen.borrow_mut().push(Rc::as_ptr(&value) as usize);
    rsx! { "x" }
}

#[test]
fn a_memo_keeps_its_value_while_its_deps_hold_still() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut screen = Harness::new::<Memoing>(
        MemoingProps {
            tag: 1,
            seen: seen.clone(),
        },
        4,
        1,
    );
    screen.draw();
    screen.set_props::<Memoing>(MemoingProps {
        tag: 1,
        seen: seen.clone(),
    });
    screen.draw();
    let seen = seen.borrow();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1], "the same deps gave back the same Rc");
}

#[test]
fn a_memo_recomputes_when_its_deps_change() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut screen = Harness::new::<Memoing>(
        MemoingProps {
            tag: 1,
            seen: seen.clone(),
        },
        4,
        1,
    );
    screen.draw();
    screen.set_props::<Memoing>(MemoingProps {
        tag: 2,
        seen: seen.clone(),
    });
    screen.draw();
    let seen = seen.borrow();
    assert_ne!(seen[0], seen[1], "new deps gave back a new Rc");
}

/// A ref survives a render and does not cause one.
#[component]
fn Reffing(scope: &mut Scope, log: Rc<RefCell<Vec<u32>>>) -> Node {
    let held = use_ref(scope, || 0u32);
    *held.current() += 1;
    log.borrow_mut().push(*held.current());
    rsx! { "x" }
}

#[test]
fn a_ref_survives_a_render() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut screen = Harness::new::<Reffing>(ReffingProps { log: log.clone() }, 4, 1);
    screen.draw();
    screen.set_props::<Reffing>(ReffingProps { log: log.clone() });
    screen.draw();
    assert_eq!(&*log.borrow(), &[1, 2]);
}

/// Child rectangles stay inside their parent.
#[component]
fn Overflowing(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Column {
            layout: Layout { pad: loom::Edges::all(1), ..Default::default() },
            ..,
            Row {
                // A minimum wider than the column has room for.
                layout: Layout { min_width: 40, ..Default::default() },
                ..,
                Text { text: "inner".into(), .. }
            }
        }
    }
}

#[test]
fn every_child_rectangle_is_inside_its_parent() {
    let mut screen = Harness::new::<Overflowing>(OverflowingProps {}, 20, 5);
    screen.draw();
    let text = screen.tree_text();
    // 20 wide less one cell of padding each side, whatever the layout asked for.
    assert!(text.contains("Row 18x1+1+1"), "{text}");
}

/// Child layout starts inside the parent's padding.
#[component]
fn Nested(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Column {
            layout: Layout { pad: loom::Edges::all(1), ..Default::default() },
            ..,
            Row {
                Text { text: "inner".into(), .. }
            }
        }
    }
}

#[test]
fn padding_comes_off_before_the_children() {
    let mut screen = Harness::new::<Nested>(NestedProps {}, 20, 5);
    screen.draw();
    let text = screen.tree_text();
    assert!(text.contains("Row 18x1+1+1"), "{text}");
}

/// Children tile the container in order.
#[test]
fn children_tile_the_container_in_order() {
    let mut screen = Harness::new::<Two>(TwoProps {}, 10, 1);
    assert_eq!(screen.screen_line(0), "abcd");
}

/// A key names a child wherever it moved to.
#[component]
fn Keyed(scope: &mut Scope, order: Vec<u32>) -> Node {
    let _ = scope;
    rsx! {
        Column {
            for n in order.clone() {
                Tagged { key: n, tag: n }
            }
        }
    }
}

#[component]
fn Tagged(scope: &mut Scope, tag: u32) -> Node {
    let (start, _) = use_state(scope, || *tag);
    let text: Rc<str> = format!("{tag}:{start}").into();
    rsx! { Text { text, .. } }
}

#[test]
fn a_keyed_child_keeps_its_state_when_the_list_reorders() {
    let mut screen = Harness::new::<Keyed>(
        KeyedProps {
            order: vec![1, 2, 3],
        },
        10,
        3,
    );
    assert_eq!(screen.screen(), vec!["1:1", "2:2", "3:3"]);

    screen.set_props::<Keyed>(KeyedProps {
        order: vec![3, 1, 2],
    });
    // Each line kept the state it mounted with, so the pairs still match.
    assert_eq!(screen.screen(), vec!["3:3", "1:1", "2:2"]);
}

#[component]
fn KeyedEntries(scope: &mut Scope, entries: Vec<(u32, u32)>) -> Node {
    let _ = scope;
    rsx! {
        Column {
            for (key, tag) in entries.clone() {
                Tagged { key, tag }
            }
        }
    }
}

#[test]
fn keyed_reconciliation_handles_insertions_deletions_and_duplicates() {
    let mut screen = Harness::new::<KeyedEntries>(
        KeyedEntriesProps {
            entries: vec![(1, 10), (2, 20), (3, 30)],
        },
        10,
        3,
    );
    assert_eq!(screen.screen(), vec!["10:10", "20:20", "30:30"]);

    screen.set_props::<KeyedEntries>(KeyedEntriesProps {
        entries: vec![(3, 31), (4, 40), (1, 11)],
    });
    assert_eq!(screen.screen(), vec!["31:30", "40:40", "11:10"]);

    screen.set_props::<KeyedEntries>(KeyedEntriesProps {
        entries: vec![(1, 50), (1, 60)],
    });
    assert_eq!(screen.screen(), vec!["50:10", "60:60", ""]);
}

#[test]
fn a_large_keyed_sibling_list_reuses_scopes_after_a_rotation() {
    let entries = (0..2_000).map(|n| (n, n)).collect::<Vec<_>>();
    let mut screen = Harness::new::<KeyedEntries>(
        KeyedEntriesProps {
            entries: entries.clone(),
        },
        12,
        2_000,
    );
    assert_eq!(screen.screen_line(0), "0:0");

    let mut rotated = entries;
    rotated.rotate_right(1);
    screen.set_props::<KeyedEntries>(KeyedEntriesProps { entries: rotated });
    assert_eq!(screen.screen_line(0), "1999:1999");
}

#[component]
fn KeyedTypeA(scope: &mut Scope) -> Node {
    let (state, _) = use_state(scope, || "A");
    rsx! { Text { text: (*state).into(), .. } }
}

#[component]
fn KeyedTypeB(scope: &mut Scope) -> Node {
    let (state, _) = use_state(scope, || "B");
    rsx! { Text { text: (*state).into(), .. } }
}

#[component]
fn KeyedType(scope: &mut Scope, first: bool) -> Node {
    let _ = scope;
    if *first {
        rsx! { KeyedTypeA { key: 1u32 } }
    } else {
        rsx! { KeyedTypeB { key: 1u32 } }
    }
}

#[test]
fn a_keyed_type_change_does_not_reuse_the_old_scope() {
    let mut screen = Harness::new::<KeyedType>(KeyedTypeProps { first: true }, 4, 1);
    assert_eq!(screen.screen_line(0), "A");
    screen.set_props::<KeyedType>(KeyedTypeProps { first: false });
    assert_eq!(screen.screen_line(0), "B");
}

/// A child state update reaches the screen through clean ancestors.
#[component]
fn Quiet(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Column {
            Deep {}
        }
    }
}

#[component]
fn Deep(scope: &mut Scope) -> Node {
    let (n, set) = use_state(scope, || 0u32);
    // The first frame's effect writes state; the second must show it.
    use_effect(scope, (), move || set(&|_| 42));
    let text: Rc<str> = format!("n={n}").into();
    rsx! { Text { text, .. } }
}

#[test]
fn a_write_below_a_clean_parent_still_reaches_the_screen() {
    let mut screen = Harness::new::<Quiet>(QuietProps {}, 10, 1);
    assert_eq!(screen.screen_line(0), "n=0");
    // The effect ran after that paint; the next draw shows what it wrote.
    screen.draw();
    assert_eq!(screen.screen_line(0), "n=42");
}

/// A too-small condition reaches the nearest fallback.
#[component]
fn Cramped(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Column {
            too_small: Some(rsx! { Text { text: "too small".into(), .. } }),
            ..,
            Row {
                // No message of its own, so the column above answers.
                Row { layout: Layout { min_width: 40, ..Default::default() }, .. }
            }
        }
    }
}

#[test]
fn too_small_climbs_until_someone_answers_for_it() {
    let mut wide = Harness::new::<Cramped>(CrampedProps {}, 50, 1);
    assert_eq!(wide.screen_line(0), "");

    let mut narrow = Harness::new::<Cramped>(CrampedProps {}, 20, 1);
    assert_eq!(narrow.screen_line(0), "too small");
}

/// A component asks the loop to stop, and the flag the loop reads is set.
#[component]
fn Quits(scope: &mut Scope) -> Node {
    let exit = use_exit(scope);
    let keys = Listeners::new().on_key(move |_| {
        exit();
        Bubble::Stop
    });
    rsx! {
        Column { listeners: keys, .., Text { text: "press q".into(), .. } }
    }
}

#[test]
fn a_component_can_stop_the_loop() {
    let mut screen = Harness::new::<Quits>(QuitsProps {}, 20, 1);
    screen.draw();
    assert!(!screen.exiting(), "nothing has asked to stop yet");

    screen.press(crokey::key!(q));
    assert!(screen.exiting(), "the key handler called exit");
}

/// An observer delivered from outside the tree updates state.
#[component]
fn ObserverReceiver(
    scope: &mut Scope,
    sender: Rc<RefCell<Option<loom::Observer<String>>>>,
) -> Node {
    let (text, set_text) = use_state(scope, || "waiting".to_string());
    let send = Rc::clone(sender);
    use_effect(scope, (), move || {
        let (observer, responses) = loom::observable();
        *send.borrow_mut() = Some(observer);
        responses.subscribe(move |msg: String| set_text(&move |_| msg.clone()));
    });
    rsx! { Text { text: text.into(), .. } }
}

#[test]
fn an_observer_delivered_from_outside_updates_the_screen() {
    let sender: Rc<RefCell<Option<loom::Observer<String>>>> = Rc::new(RefCell::new(None));
    let mut h = Harness::new::<ObserverReceiver>(
        ObserverReceiverProps {
            sender: Rc::clone(&sender),
        },
        20,
        1,
    );
    h.draw();
    assert_eq!(h.screen_line(0), "waiting");

    // Deliver from outside — simulating what the event loop does.
    if let Some(obs) = sender.borrow().as_ref() {
        obs.next("arrived".to_string());
    }
    h.draw();
    assert_eq!(h.screen_line(0), "arrived");
}

#[component]
fn TabStopPane(
    scope: &mut Scope,
    label: &'static str,
    auto_focus: bool,
    with_inner_non_tab_stop: bool,
) -> Node {
    let (pane_focused, set_pane_focused) = use_state(scope, || false);
    let (inner_focused, set_inner_focused) = use_state(scope, || false);
    let inner = if *with_inner_non_tab_stop {
        let marker = if inner_focused { "*" } else { " " };
        rsx! {
            Column {
                focusable: true,
                tab_stop: false,
                listeners: Listeners::new()
                    .on_focus(move |_| {
                        set_inner_focused.set(true);
                        Bubble::Stop
                    })
                    .on_blur(move |_| {
                        set_inner_focused.set(false);
                        Bubble::Stop
                    }),
                layout: Layout { basis: Basis::Length(1), ..Default::default() },
                ..,
                Text { text: format!("{marker}inner").into(), .. }
            }
        }
    } else {
        Node::Empty
    };
    let marker = if pane_focused { "*" } else { " " };
    rsx! {
        Column {
            focusable: true,
            auto_focus: *auto_focus,
            listeners: Listeners::new()
                .on_focus(move |_| {
                    set_pane_focused.set(true);
                    Bubble::Stop
                })
                .on_blur(move |_| {
                    set_pane_focused.set(false);
                    Bubble::Stop
                }),
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Text { text: format!("{marker}{label}").into(), .. }
            { inner }
        }
    }
}

#[component]
fn TwoPaneWithNonTabStopChild(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! {
        Row {
            listeners: Listeners::new().on_key(|k| {
                if k == crokey::key!(tab) {
                    loom::focus_next();
                    Bubble::Stop
                } else if k == crokey::key!(backtab) {
                    loom::focus_previous();
                    Bubble::Stop
                } else {
                    Bubble::Continue
                }
            }),
            ..,
            TabStopPane { label: "left", auto_focus: true, with_inner_non_tab_stop: false }
            TabStopPane { label: "right", auto_focus: false, with_inner_non_tab_stop: true }
        }
    }
}

#[test]
fn tab_stop_false_accepts_click_focus_is_skipped_by_tab_and_steps_from_ancestor() {
    let mut h =
        Harness::new::<TwoPaneWithNonTabStopChild>(TwoPaneWithNonTabStopChildProps {}, 20, 4);
    h.force_draw();
    assert!(h.screen_line(0).starts_with("*left"));
    assert!(h.screen_line(0).contains(" right"));
    assert!(h.screen_line(1).contains(" inner"));

    // Tab cycles strictly between `left` and `right`, skipping `inner`.
    h.press(crokey::key!(tab)).force_draw();
    assert!(h.screen_line(0).starts_with(" left"));
    assert!(h.screen_line(0).contains("*right"));
    assert!(h.screen_line(1).contains(" inner"));

    h.press(crokey::key!(tab)).force_draw();
    assert!(h.screen_line(0).starts_with("*left"));
    assert!(h.screen_line(0).contains(" right"));

    // Clicking `inner` focuses `inner` and blurs `left` (and `right` stays blurred).
    h.click(12, 1).force_draw();
    assert!(h.screen_line(0).starts_with(" left"));
    assert!(h.screen_line(0).contains(" right"));
    assert!(h.screen_line(1).contains("*inner"));

    // Stepping focus from `inner` advances from its enclosing `right` tab_stop ancestor:
    // `focus_next` wraps to `left`, and `focus_previous` steps back to `left` too.
    h.press(crokey::key!(tab)).force_draw();
    assert!(h.screen_line(0).starts_with("*left"));
    assert!(h.screen_line(1).contains(" inner"));

    h.click(12, 1).force_draw();
    assert!(h.screen_line(1).contains("*inner"));
    h.press(crokey::key!(backtab)).force_draw();
    assert!(h.screen_line(0).starts_with("*left"));
    assert!(h.screen_line(1).contains(" inner"));
}

#[component]
fn NonFocusableChromeAndUnmountHost(scope: &mut Scope) -> Node {
    let (show_child, set_show_child) = use_state(scope, || true);
    let (left_focused, set_left_focused) = use_state(scope, || false);
    let (right_focused, set_right_focused) = use_state(scope, || false);
    let (child_focused, set_child_focused) = use_state(scope, || false);

    let child = if show_child {
        let marker = if child_focused { "*" } else { " " };
        rsx! {
            Column {
                focusable: true,
                tab_stop: false,
                listeners: Listeners::new()
                    .on_focus(move |_| {
                        set_child_focused.set(true);
                        Bubble::Stop
                    })
                    .on_blur(move |_| {
                        set_child_focused.set(false);
                        Bubble::Stop
                    }),
                layout: Layout { basis: Basis::Length(1), ..Default::default() },
                ..,
                Text { text: format!("{marker}child").into(), .. }
            }
        }
    } else {
        Node::Empty
    };

    let left_mark = if left_focused { "*" } else { " " };
    let right_mark = if right_focused { "*" } else { " " };
    rsx! {
        Column {
            listeners: Listeners::new().on_key(move |k| {
                if k == crokey::key!(u) {
                    set_show_child.set(false);
                    Bubble::Stop
                } else {
                    Bubble::Continue
                }
            }),
            ..,
            Text { text: "chrome".into(), layout: Layout { basis: Basis::Length(1), ..Default::default() }, .. }
            Row {
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Column {
                    focusable: true,
                    auto_focus: true,
                    listeners: Listeners::new()
                        .on_focus(move |_| {
                            set_left_focused.set(true);
                            Bubble::Stop
                        })
                        .on_blur(move |_| {
                            set_left_focused.set(false);
                            Bubble::Stop
                        }),
                    layout: Layout { grow: 1, ..Default::default() },
                    ..,
                    Text { text: format!("{left_mark}left").into(), .. }
                }
                Column {
                    focusable: true,
                    listeners: Listeners::new()
                        .on_focus(move |_| {
                            set_right_focused.set(true);
                            Bubble::Stop
                        })
                        .on_blur(move |_| {
                            set_right_focused.set(false);
                            Bubble::Stop
                        }),
                    layout: Layout { grow: 1, ..Default::default() },
                    ..,
                    Text { text: format!("{right_mark}right").into(), .. }
                    { child }
                }
            }
        }
    }
}

#[test]
fn non_focusable_click_preserves_focus_and_unmounted_child_falls_back_to_ancestor() {
    let mut h = Harness::new::<NonFocusableChromeAndUnmountHost>(
        NonFocusableChromeAndUnmountHostProps {},
        20,
        4,
    );
    h.force_draw();
    assert!(h.screen_line(1).starts_with("*left"));

    // Click `right`, then click non-focusable `chrome` at row 0: focus stays on `right`.
    h.click(12, 1).force_draw();
    assert!(h.screen_line(1).starts_with(" left"));
    assert!(h.screen_line(1).contains("*right"));

    h.click(2, 0).force_draw();
    assert!(h.screen_line(1).starts_with(" left"));
    assert!(h.screen_line(1).contains("*right"));

    // Click `child` (`tab_stop: false`), then unmount it: focus falls back to `right`, not `left`.
    h.click(12, 2).force_draw();
    assert!(h.screen_line(1).contains(" right"));
    assert!(h.screen_line(2).contains("*child"));

    h.press(crokey::key!(u)).force_draw();
    assert!(h.screen_line(1).starts_with(" left"));
    assert!(h.screen_line(1).contains("*right"));
}
