//! Tests for bracketed paste routing across focus, bubbling, and unfocused fallback.

use std::cell::RefCell;
use std::rc::Rc;

use loom::testing::Harness;
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, Text, TextProps, component,
    rsx, use_state,
};

#[component]
fn PasteLeaf(
    scope: &mut Scope,
    label: &'static str,
    auto_focus: bool,
    stop: bool,
    log: Rc<RefCell<Vec<String>>>,
) -> Node {
    let (last, set_last) = use_state(scope, String::new);
    let label = *label;
    let stop = *stop;
    let log = Rc::clone(log);
    let text: Rc<str> = format!("{label}:{last}").into();
    rsx! {
        Column {
            focusable: true,
            auto_focus: *auto_focus,
            layout: Layout { basis: Basis::Length(1), ..Default::default() },
            listeners: Listeners::new().on_paste(move |pasted| {
                log.borrow_mut().push(format!("{label}:{pasted}"));
                set_last.set(pasted.to_owned());
                if stop {
                    Bubble::Stop
                } else {
                    Bubble::Continue
                }
            }),
            ..,
            Text { text, .. }
        }
    }
}

#[component]
fn PasteTree(scope: &mut Scope, focus_first: bool, child_stops: bool) -> Node {
    let _ = scope;
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let (parent_last, set_parent_last) = use_state(scope, String::new);
    let log_for_parent = Rc::clone(&log);
    let parent_text: Rc<str> = format!("parent:{parent_last}").into();
    rsx! {
        Column {
            listeners: Listeners::new().on_paste(move |pasted| {
                log_for_parent.borrow_mut().push(format!("parent:{pasted}"));
                set_parent_last.set(pasted.to_owned());
                Bubble::Stop
            }),
            ..,
            Text { text: parent_text, layout: Layout { basis: Basis::Length(1), ..Default::default() }, .. }
            PasteLeaf { label: "first", auto_focus: *focus_first, stop: *child_stops, log: Rc::clone(&log) }
            PasteLeaf { label: "second", auto_focus: false, stop: true, log }
        }
    }
}

#[test]
fn paste_routes_to_focused_node_and_stops_on_bubble_stop() {
    let mut h = Harness::new::<PasteTree>(
        PasteTreeProps {
            focus_first: true,
            child_stops: true,
        },
        30,
        3,
    );
    h.draw();
    h.paste("abc123");
    assert_eq!(h.screen_line(0), "parent:");
    assert_eq!(h.screen_line(1), "first:abc123");
    assert_eq!(h.screen_line(2), "second:");

    // Moving focus via click routes subsequent pastes to the newly focused sibling.
    h.click(0, 2);
    h.paste("xyz");
    assert_eq!(h.screen_line(1), "first:abc123");
    assert_eq!(h.screen_line(2), "second:xyz");
}

#[test]
fn paste_bubbles_upward_when_focused_child_returns_continue() {
    let mut h = Harness::new::<PasteTree>(
        PasteTreeProps {
            focus_first: true,
            child_stops: false,
        },
        30,
        3,
    );
    h.draw();
    h.paste("hello");
    assert_eq!(h.screen_line(0), "parent:hello");
    assert_eq!(h.screen_line(1), "first:hello");
}

#[test]
fn paste_falls_back_to_deepest_paste_listener_when_unfocused() {
    let mut h = Harness::new::<PasteTree>(
        PasteTreeProps {
            focus_first: false,
            child_stops: true,
        },
        30,
        3,
    );
    h.draw();
    assert_eq!(h.focused_name(), None);
    h.paste("fallback");
    assert_eq!(h.screen_line(0), "parent:");
    assert_eq!(h.screen_line(1), "first:");
    assert_eq!(h.screen_line(2), "second:fallback");
}
