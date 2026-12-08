//! Tests for the shared `SearchBar`, `SearchPill`, and `apply_text_input` primitives.

use std::cell::Cell;
use std::rc::Rc;

use loom::crokey::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use loom::crokey::{KeyCombination, key};
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx};
use ratatui::style::Color;
use ui::Theme;
use ui::components::{
    Context, SearchBar, SearchBarProps, SearchPill, SearchPillProps, TextInput, Ui, UiProps,
    apply_paste, apply_text_input,
};
use ui::theme::{Rgb, blend};

#[component]
fn SearchBarHost(
    scope: &mut Scope,
    theme: Rc<Theme>,
    text: Rc<str>,
    hint: &'static str,
    editing: bool,
    status: Option<Rc<str>>,
    clicks: Rc<Cell<usize>>,
) -> Node {
    let _ = scope;
    let clicks = Rc::clone(clicks);
    let context = Context {
        theme: Rc::clone(theme),
        ..Context::default()
    };
    rsx! {
        Ui {
            value: context,
            SearchBar {
                text: Rc::clone(text),
                hint,
                editing: *editing,
                status: status.clone(),
                on_click: Some(Rc::new(move || {
                    clicks.set(clicks.get() + 1);
                })),
            }
        }
    }
}

#[component]
fn SearchPillHost(
    scope: &mut Scope,
    theme: Rc<Theme>,
    open: bool,
    clicks: Rc<Cell<usize>>,
) -> Node {
    let _ = scope;
    let clicks = Rc::clone(clicks);
    let context = Context {
        theme: Rc::clone(theme),
        ..Context::default()
    };
    rsx! {
        Ui {
            value: context,
            SearchPill {
                open: *open,
                on_click: Some(Rc::new(move || {
                    clicks.set(clicks.get() + 1);
                })),
            }
        }
    }
}

fn editing_pill_bg(theme: &Theme) -> Color {
    let (Some(Color::Rgb(ar, ag, ab)), Some(Color::Rgb(sr, sg, sb))) = (
        Some(theme.border_focused.fg.unwrap_or(theme.tree.heading)),
        theme.surface.bg,
    ) else {
        panic!("expected RGB theme");
    };
    Color::from(blend(Rgb(ar, ag, ab), Rgb(sr, sg, sb), 16))
}

#[test]
fn search_bar_empty_editing_renders_inset_rounded_pill_with_tinted_bg_and_hint() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));
    let mut h = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from(""),
            hint: "Search revisions…",
            editing: true,
            status: None,
            clicks,
        },
        40,
        1,
    );

    assert_eq!(
        h.screen_line(0),
        " \u{e0b6} \u{f422} ▏Search revisions…        ↵ lock \u{e0b4}"
    );

    let pill_bg = editing_pill_bg(&theme);
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.heading);
    assert_eq!(h.style_at(0, 0).bg, theme.normal.bg);
    assert_eq!(h.style_at(1, 0).fg, Some(pill_bg));
    assert_eq!(h.style_at(1, 0).bg, theme.normal.bg);
    assert_eq!(h.style_at(3, 0).fg, Some(accent));
    assert_eq!(h.style_at(3, 0).bg, Some(pill_bg));
    assert_eq!(h.style_at(5, 0).fg, Some(accent));
    assert_eq!(h.style_at(5, 0).bg, Some(pill_bg));
    assert_eq!(h.style_at(6, 0).fg, Some(theme.tree.count));
    assert_eq!(h.style_at(6, 0).bg, Some(pill_bg));
    assert_eq!(h.style_at(31, 0).fg, Some(theme.tree.count));
    assert_eq!(h.style_at(31, 0).bg, Some(pill_bg));
    assert_eq!(h.style_at(38, 0).fg, Some(pill_bg));
    assert_eq!(h.style_at(38, 0).bg, theme.normal.bg);
    assert_eq!(h.style_at(39, 0).bg, theme.normal.bg);
}

#[test]
fn search_bar_non_empty_editing_hides_default_badge_when_narrow_and_clips_tail() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));
    let mut h = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from("v0.28"),
            hint: "Search revisions…",
            editing: true,
            status: None,
            clicks: Rc::clone(&clicks),
        },
        40,
        1,
    );

    assert_eq!(
        h.screen_line(0),
        " \u{e0b6} \u{f422} v0.28▏                    ↵ lock \u{e0b4}"
    );
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.heading);
    let pill_bg = editing_pill_bg(&theme);
    assert_eq!(h.style_at(5, 0).fg, Some(theme.tree.name));
    assert_eq!(h.style_at(5, 0).bg, Some(pill_bg));
    assert_eq!(h.style_at(10, 0).fg, Some(accent));
    assert_eq!(h.style_at(10, 0).bg, Some(pill_bg));

    // Width 18 -> ix=1, iw=16, content_w=12 (< 24 so default badge hides), body_w=10 (9 text + 1 cursor).
    let mut overflow = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from("alpha/beta/搜索"),
            hint: "Filter files…",
            editing: true,
            status: None,
            clicks,
        },
        18,
        1,
    );
    assert_eq!(
        overflow.screen_line(0),
        " \u{e0b6} \u{f422} beta/搜索▏ \u{e0b4}"
    );
    assert_eq!(overflow.style_at(14, 0).fg, Some(accent));
}

#[test]
fn search_bar_locked_uses_surface_bg_shows_edit_hint_and_forwards_left_click() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));
    let mut h = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from("v0.28"),
            hint: "Search revisions…",
            editing: false,
            status: None,
            clicks: Rc::clone(&clicks),
        },
        40,
        1,
    );

    assert_eq!(
        h.screen_line(0),
        " \u{e0b6} \u{f422} v0.28                     / edit \u{e0b4}"
    );
    assert_eq!(h.style_at(1, 0).fg, theme.surface.bg);
    assert_eq!(h.style_at(3, 0).fg, Some(theme.tree.count));
    assert_eq!(h.style_at(3, 0).bg, theme.surface.bg);
    assert_eq!(h.style_at(5, 0).fg, Some(theme.tree.name));
    assert_eq!(h.style_at(5, 0).bg, theme.surface.bg);

    h.click(5, 0);
    assert_eq!(clicks.get(), 1);
}

#[test]
fn search_bar_basic_dark_falls_back_to_square_brackets_without_rgb() {
    let theme = Rc::new(Theme::named("basic-dark").expect("basic-dark theme"));
    let clicks = Rc::new(Cell::new(0));
    let mut editing = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from(""),
            hint: "Search revisions…",
            editing: true,
            status: None,
            clicks: Rc::clone(&clicks),
        },
        40,
        1,
    );
    assert_eq!(
        editing.screen_line(0),
        " [ \u{f422} ▏Search revisions…        ↵ lock ]"
    );
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.heading);
    let interior_bg = theme.normal.patch(theme.surface).bg;
    assert_eq!(editing.style_at(1, 0).fg, Some(accent));
    assert_eq!(editing.style_at(1, 0).bg, interior_bg);
    assert_eq!(editing.style_at(38, 0).fg, Some(accent));

    let mut locked = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from("v0.28"),
            hint: "Search revisions…",
            editing: false,
            status: None,
            clicks,
        },
        40,
        1,
    );
    assert_eq!(
        locked.screen_line(0),
        " [ \u{f422} v0.28                     / edit ]"
    );
    assert_eq!(locked.style_at(1, 0).fg, Some(theme.tree.count));

    for x in 0..40 {
        let style = locked.style_at(x, 0);
        assert!(!matches!(style.fg, Some(Color::Rgb(..))));
        assert!(!matches!(style.bg, Some(Color::Rgb(..))));
    }
}

#[test]
fn search_bar_renders_explicit_status_instead_of_default_hint_and_clips_long_query() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));

    let mut empty = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from(""),
            hint: "Find in diff…",
            editing: false,
            status: Some(Rc::from("3/12")),
            clicks: Rc::clone(&clicks),
        },
        40,
        1,
    );
    assert_eq!(
        empty.screen_line(0),
        " \u{e0b6} \u{f422} Find in diff…               3/12 \u{e0b4}"
    );

    // Narrow width 24: iw=22, content_w=18 (> 4+4=8 so "3/12" stays visible), body_w=11 (10 text + 1 cursor).
    let mut h = Harness::new::<SearchBarHost>(
        SearchBarHostProps {
            theme: Rc::clone(&theme),
            text: Rc::from("find-in-diff-very-long-query-string"),
            hint: "Find in diff…",
            editing: true,
            status: Some(Rc::from("3/12")),
            clicks,
        },
        24,
        1,
    );

    let line = h.screen_line(0);
    assert_eq!(line, " \u{e0b6} \u{f422} ery-string▏ 3/12 \u{e0b4}");
    let pill_bg = editing_pill_bg(&theme);
    assert_eq!(h.style_at(17, 0).fg, Some(theme.tree.count));
    assert_eq!(h.style_at(17, 0).bg, Some(pill_bg));
}

#[test]
fn search_pill_renders_closed_and_open_states_and_handles_click() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));
    let mut closed = Harness::new::<SearchPillHost>(
        SearchPillHostProps {
            theme: Rc::clone(&theme),
            open: false,
            clicks: Rc::clone(&clicks),
        },
        16,
        1,
    );
    assert_eq!(closed.screen_line(0), "\u{e0b6}/ search\u{e0b4}");
    assert_eq!(closed.style_at(1, 0).fg, Some(theme.change.modified));
    assert_eq!(closed.style_at(3, 0).fg, Some(theme.tree.name));
    assert_eq!(closed.style_at(1, 0).bg, theme.surface.bg);

    closed.click(3, 0);
    assert_eq!(clicks.get(), 1);

    let mut open = Harness::new::<SearchPillHost>(
        SearchPillHostProps {
            theme: Rc::clone(&theme),
            open: true,
            clicks: Rc::clone(&clicks),
        },
        16,
        1,
    );
    assert_eq!(open.screen_line(0), "\u{e0b6}Esc close\u{e0b4}");
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.name);
    let (Some(Color::Rgb(ar, ag, ab)), Some(Color::Rgb(br, bg_g, bb))) =
        (Some(accent), theme.normal.bg)
    else {
        panic!("expected RGB theme");
    };
    let expected_bg = Color::from(blend(Rgb(ar, ag, ab), Rgb(br, bg_g, bb), 24));
    assert_eq!(open.style_at(1, 0).fg, Some(accent));
    assert_eq!(open.style_at(1, 0).bg, Some(expected_bg));

    open.click(3, 0);
    assert_eq!(clicks.get(), 2);
}

#[test]
fn apply_text_input_handles_insertion_backspace_ctrl_u_ctrl_w_and_ignored_keys() {
    // Plain ASCII, Shift, CJK, and emoji insertion.
    assert_eq!(
        apply_text_input("v0.", KeyCombination::from(KeyCode::Char('2'))),
        TextInput::Changed("v0.2".to_owned())
    );
    let shift_a = KeyCombination::from(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
    assert_eq!(
        apply_text_input("", shift_a),
        TextInput::Changed("A".to_owned())
    );
    assert_eq!(
        apply_text_input("搜索", KeyCombination::from(KeyCode::Char('🦀'))),
        TextInput::Changed("搜索🦀".to_owned())
    );

    // Backspace on multi-byte UTF-8 and on empty string.
    assert_eq!(
        apply_text_input("搜索🦀", key!(backspace)),
        TextInput::Changed("搜索".to_owned())
    );
    assert_eq!(apply_text_input("", key!(backspace)), TextInput::Consumed);

    // Ctrl+U clears the line or consumes when already empty.
    assert_eq!(
        apply_text_input("foo bar", key!(ctrl - u)),
        TextInput::Changed(String::new())
    );
    assert_eq!(apply_text_input("", key!(ctrl - u)), TextInput::Consumed);

    // Ctrl+W deletes the previous word (including trailing whitespace before it).
    assert_eq!(
        apply_text_input("foo bar  ", key!(ctrl - w)),
        TextInput::Changed("foo ".to_owned())
    );
    assert_eq!(
        apply_text_input("foo bar", key!(ctrl - w)),
        TextInput::Changed("foo ".to_owned())
    );
    assert_eq!(
        apply_text_input("foo", key!(ctrl - w)),
        TextInput::Changed(String::new())
    );
    assert_eq!(
        apply_text_input("搜索 过滤", key!(ctrl - w)),
        TextInput::Changed("搜索 ".to_owned())
    );
    assert_eq!(
        apply_text_input("搜索🦀", key!(ctrl - w)),
        TextInput::Changed(String::new())
    );
    assert_eq!(apply_text_input("", key!(ctrl - w)), TextInput::Consumed);

    // Non-text control and navigation keys are ignored.
    for ignored in [
        key!(esc),
        key!(enter),
        key!(tab),
        key!(up),
        key!(down),
        key!(left),
        key!(right),
        key!(ctrl - c),
        key!(alt - x),
    ] {
        assert_eq!(
            apply_text_input("abc", ignored),
            TextInput::Ignored,
            "expected {ignored:?} to be Ignored"
        );
    }
}

#[test]
fn apply_paste_sanitizes_newlines_tabs_control_chars_and_preserves_unicode() {
    // Copied 40-char commit SHA with trailing newline trims cleanly.
    assert_eq!(
        apply_paste("", "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678\n"),
        TextInput::Changed("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned())
    );
    assert_eq!(
        apply_paste("prefix ", "\r\na1b2c3d4e5f\r\n"),
        TextInput::Changed("prefix a1b2c3d4e5f".to_owned())
    );

    // Internal newlines, carriage returns, and tabs collapse into single spaces.
    assert_eq!(
        apply_paste("", "feat:\t\tfix\r\n\nsearch"),
        TextInput::Changed("feat: fix search".to_owned())
    );

    // Non-whitespace control characters are stripped while Unicode/CJK/emoji remain intact.
    assert_eq!(
        apply_paste("hi ", "\x1b[200~搜索\x07 🦀\x00"),
        TextInput::Changed("hi [200~搜索 🦀".to_owned())
    );

    // Empty or control-only paste returns Consumed without changing text.
    for empty in ["", "\n", "\r\n", "\x00\x07\x1b"] {
        assert_eq!(apply_paste("existing", empty), TextInput::Consumed);
    }
    assert_eq!(apply_paste("", "\t\t"), TextInput::Changed(" ".to_owned()));
}
