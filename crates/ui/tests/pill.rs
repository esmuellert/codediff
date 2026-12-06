//! Tests for the shared rounded pill primitive (`paint_pill`, `pill_width`, `Pill`).

use std::cell::Cell;
use std::rc::Rc;

use loom::testing::Harness;
use loom::{Basis, Canvas, CanvasProps, Layout, Node, Row, RowProps, Scope, component, rsx};
use ratatui::style::Color;
use ui::Theme;
use ui::components::pill::{Pill, PillFill, PillProps, PillSegment};
use ui::components::{Context, Ui, UiProps};
use ui::theme::{Rgb, blend};

#[component]
fn PillHost(scope: &mut Scope, theme: Rc<Theme>, active: bool, clicks: Rc<Cell<usize>>) -> Node {
    let _ = scope;
    let clicks = Rc::clone(clicks);
    let segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new("View", theme.tree.name),
        PillSegment::new(" ▾", theme.tree.previous),
    ]);
    let context = Context {
        theme: Rc::clone(theme),
        ..Context::default()
    };
    rsx! {
        Ui {
            value: context,
            Row {
                layout: Layout {
                    basis: Basis::Length(1),
                    shrink: 0,
                    fill: Some(theme.normal),
                    ..Default::default()
                },
                ..,
                Pill {
                    key: 0u32,
                    segments,
                    active: *active,
                    on_click: Some(Rc::new(move || {
                        clicks.set(clicks.get() + 1);
                    })),
                }
            }
        }
    }
}

#[component]
fn PaintPillHost(scope: &mut Scope, outer_bg: Option<Color>, fill: PillFill) -> Node {
    let _ = scope;
    let outer_bg = *outer_bg;
    let fill = *fill;
    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut loom::Paint<'_>| {
                Pill::paint(
                    paint,
                    0,
                    0,
                    [("r ", Color::Yellow), ("smart", Color::White)],
                    fill,
                    outer_bg,
                );
            }),
            ..
        }
    }
}

#[test]
fn pill_width_matches_rendered_cells() {
    assert_eq!(Pill::width(["View", " ▾"]), 8);
    assert_eq!(Pill::width(["\u{ebcb} "]), 4);
    assert_eq!(Pill::width(["r ", "smart"]), 9);
    assert_eq!(Pill::width([]), 2);
}

#[test]
fn paint_pill_uses_nerd_caps_on_rgb_and_brackets_on_basic_fallback() {
    let mut rgb_harness = Harness::new::<PaintPillHost>(
        PaintPillHostProps {
            outer_bg: Some(Color::Rgb(30, 30, 46)),
            fill: PillFill::Solid(Some(Color::Rgb(49, 50, 68))),
        },
        16,
        1,
    );
    assert_eq!(rgb_harness.screen_line(0), "\u{e0b6}r smart\u{e0b4}");
    assert_eq!(rgb_harness.style_at(0, 0).fg, Some(Color::Rgb(49, 50, 68)));
    assert_eq!(rgb_harness.style_at(0, 0).bg, Some(Color::Rgb(30, 30, 46)));
    assert_eq!(rgb_harness.style_at(1, 0).bg, Some(Color::Rgb(49, 50, 68)));

    let mut tinted_harness = Harness::new::<PaintPillHost>(
        PaintPillHostProps {
            outer_bg: Some(Color::Rgb(30, 30, 46)),
            fill: PillFill::Tinted(Color::Rgb(137, 180, 250), 24),
        },
        16,
        1,
    );
    let expected_tinted = Color::from(blend(Rgb(137, 180, 250), Rgb(30, 30, 46), 24));
    assert_eq!(tinted_harness.screen_line(0), "\u{e0b6}r smart\u{e0b4}");
    assert_eq!(tinted_harness.style_at(0, 0).fg, Some(expected_tinted));
    assert_eq!(tinted_harness.style_at(1, 0).bg, Some(expected_tinted));

    let mut fallback_harness = Harness::new::<PaintPillHost>(
        PaintPillHostProps {
            outer_bg: None,
            fill: PillFill::Solid(Some(Color::Rgb(49, 50, 68))),
        },
        16,
        1,
    );
    assert_eq!(fallback_harness.screen_line(0), "[r smart]");
    assert_eq!(fallback_harness.style_at(0, 0).fg, Some(Color::Yellow));
    assert_eq!(fallback_harness.style_at(8, 0).fg, Some(Color::Yellow));
    assert_eq!(fallback_harness.style_at(1, 0).fg, Some(Color::Yellow));
    assert_eq!(fallback_harness.style_at(3, 0).fg, Some(Color::White));
}

#[test]
fn pill_component_renders_rgb_inactive_and_active_states_and_handles_click() {
    let theme = Rc::new(Theme::DARK);
    let clicks = Rc::new(Cell::new(0));
    let mut inactive = Harness::new::<PillHost>(
        PillHostProps {
            theme: Rc::clone(&theme),
            active: false,
            clicks: Rc::clone(&clicks),
        },
        16,
        1,
    );
    assert_eq!(inactive.screen_line(0), "\u{e0b6}View ▾\u{e0b4}");
    assert_eq!(inactive.style_at(1, 0).bg, theme.surface.bg);
    assert_eq!(inactive.style_at(1, 0).fg, Some(theme.tree.name));
    assert_eq!(inactive.style_at(6, 0).fg, Some(theme.tree.previous));

    inactive.click(2, 0);
    assert_eq!(clicks.get(), 1);

    let mut active = Harness::new::<PillHost>(
        PillHostProps {
            theme: Rc::clone(&theme),
            active: true,
            clicks,
        },
        16,
        1,
    );
    assert_eq!(active.screen_line(0), "\u{e0b6}View ▾\u{e0b4}");
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.name);
    let (Some(Color::Rgb(ar, ag, ab)), Some(Color::Rgb(br, bg_g, bb))) =
        (Some(accent), theme.normal.bg)
    else {
        panic!("expected RGB theme");
    };
    let expected_bg = Color::from(blend(Rgb(ar, ag, ab), Rgb(br, bg_g, bb), 24));
    let cell = active.style_at(1, 0);
    assert_eq!(cell.bg, Some(expected_bg));
    assert_eq!(cell.fg, Some(accent));
}

#[test]
fn pill_component_falls_back_to_brackets_on_basic_themes() {
    let theme = Rc::new(
        Theme::ALL
            .into_iter()
            .find(|t| t.name == "basic-dark")
            .unwrap(),
    );
    let clicks = Rc::new(Cell::new(0));
    let mut inactive = Harness::new::<PillHost>(
        PillHostProps {
            theme: Rc::clone(&theme),
            active: false,
            clicks: Rc::clone(&clicks),
        },
        16,
        1,
    );
    assert_eq!(inactive.screen_line(0), "[View ▾]");
    assert_eq!(inactive.style_at(0, 0).fg, Some(theme.tree.name));
    assert_eq!(inactive.style_at(1, 0).fg, Some(theme.tree.name));

    let mut active = Harness::new::<PillHost>(
        PillHostProps {
            theme: Rc::clone(&theme),
            active: true,
            clicks,
        },
        16,
        1,
    );
    assert_eq!(active.screen_line(0), "[View ▾]");
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.name);
    assert_eq!(active.style_at(0, 0).fg, Some(accent));
    assert_eq!(active.style_at(1, 0).fg, Some(accent));
}
