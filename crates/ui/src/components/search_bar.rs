//! Shared search input bar, shortcut pill, and text-editing helper.

use std::rc::Rc;

use crokey::crossterm::event::{KeyCode, KeyModifiers, MouseButton};
use crokey::{KeyCombination, OneToThree};
use loom::{
    Basis, Bubble, Canvas, CanvasProps, Layout, Listeners, Node, Paint, Scope, component, rsx,
    use_context,
};
use ratatui::style::Color;

use super::context::Ui;
use super::pill::{Pill, PillFill, PillProps, PillSegment};
use super::revision::format::text::{cell_width, head_fitting_cells, tail_fitting_cells};
use crate::theme::{Rgb, blend};

/// Result of applying one key event to a search query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInput {
    Ignored,
    Consumed,
    Changed(String),
}

/// Applies plain text insertion, `Backspace`, `Ctrl+U`, and `Ctrl+W` to `text`.
pub fn apply_text_input(text: &str, pressed: KeyCombination) -> TextInput {
    let KeyCombination {
        codes: OneToThree::One(code),
        modifiers,
    } = pressed
    else {
        return TextInput::Ignored;
    };
    if modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) {
        return TextInput::Ignored;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        return match code {
            KeyCode::Char(c) if c.eq_ignore_ascii_case(&'u') => {
                if text.is_empty() {
                    TextInput::Consumed
                } else {
                    TextInput::Changed(String::new())
                }
            }
            KeyCode::Char(c) if c.eq_ignore_ascii_case(&'w') => {
                if text.is_empty() {
                    return TextInput::Consumed;
                }
                let trimmed = text.trim_end_matches(char::is_whitespace);
                let end = trimmed.rfind(char::is_whitespace).map_or(0, |idx| {
                    idx + trimmed[idx..].chars().next().map_or(0, char::len_utf8)
                });
                TextInput::Changed(text[..end].to_owned())
            }
            _ => TextInput::Ignored,
        };
    }
    match code {
        KeyCode::Backspace if text.is_empty() => TextInput::Consumed,
        KeyCode::Backspace => {
            let mut next = text.to_owned();
            next.pop();
            TextInput::Changed(next)
        }
        KeyCode::Char(ch) => TextInput::Changed(format!("{text}{ch}")),
        _ => TextInput::Ignored,
    }
}

/// Sanitizes `pasted` for a single-line search bar and appends it to `text`.
pub fn apply_paste(text: &str, pasted: &str) -> TextInput {
    let trimmed = pasted
        .trim_matches(|ch: char| matches!(ch, '\r' | '\n') || (ch.is_control() && ch != '\t'));
    let mut sanitized = String::with_capacity(trimmed.len());
    let mut pending_space = false;
    for ch in trimmed.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            pending_space = true;
        } else if !ch.is_control() {
            if pending_space {
                sanitized.push(' ');
                pending_space = false;
            }
            sanitized.push(ch);
        }
    }
    if pending_space {
        sanitized.push(' ');
    }
    if sanitized.is_empty() {
        TextInput::Consumed
    } else {
        TextInput::Changed(format!("{text}{sanitized}"))
    }
}

/// One-line search input pill with active editing cursor and locked navigation states.
#[component]
pub fn SearchBar(
    scope: &mut Scope,
    text: Rc<str>,
    hint: &'static str,
    editing: bool,
    status: Option<Rc<str>>,
    on_click: Option<Rc<dyn Fn()>>,
) -> Node {
    let theme = *use_context::<Ui>(scope).theme;
    let editing = *editing;
    let listeners = on_click.as_ref().map_or_else(Listeners::default, |cb| {
        let cb = Rc::clone(cb);
        Listeners::new().on_mouse_down(move |mouse| {
            if mouse.button == Some(MouseButton::Left) {
                cb();
                Bubble::Stop
            } else {
                Bubble::Continue
            }
        })
    });
    let text = Rc::clone(text);
    let hint = *hint;
    let status = status.as_ref().map(Rc::clone);

    let paint = Rc::new(move |paint: &mut Paint<'_>| {
        let area = paint.area();
        if area.height == 0 || area.width == 0 {
            return;
        }
        for x in area.x..area.right() {
            paint.set(x, area.y, " ", theme.normal);
        }
        if area.width < 6 {
            return;
        }

        let accent = theme.border_focused.fg.unwrap_or(theme.tree.heading);
        let pill_bg = match (editing, accent, theme.surface.bg) {
            (true, Color::Rgb(ar, ag, ab), Some(Color::Rgb(sr, sg, sb))) => {
                Some(Color::from(blend(Rgb(ar, ag, ab), Rgb(sr, sg, sb), 16)))
            }
            _ => theme.surface.bg,
        };
        let bracket_fg = if editing { accent } else { theme.tree.count };
        let interior = Pill::paint_box(
            paint,
            area.x + 1,
            area.y,
            area.width - 2,
            PillFill::Solid(pill_bg),
            theme.normal.patch(theme.surface).fg(bracket_fg),
            theme.normal.bg,
        );

        let content_x = area.x + 3;
        let content_w = area.width.saturating_sub(6);
        if content_w < 2 {
            return;
        }

        let count_style = interior.fg(theme.tree.count);
        let cursor_style = interior.fg(accent);
        let icon_style = if editing { cursor_style } else { count_style };
        paint.write(content_x, area.y, "\u{f422} ", icon_style);

        let badge = match status.as_deref().filter(|s| !s.is_empty()) {
            Some(st) => {
                let width = cell_width(st);
                (content_w > width.saturating_add(4)).then_some((st, width))
            }
            None => (content_w >= 24).then(|| {
                let label = if editing { "↵ lock" } else { "/ edit" };
                (label, cell_width(label))
            }),
        };
        let right_reserved = badge.map_or(0, |(label, width)| {
            paint.write(content_x + content_w - width, area.y, label, count_style);
            width.saturating_add(1)
        });

        let body_x = content_x + 2;
        let body_w = content_w.saturating_sub(2 + right_reserved);
        let text_style = interior.fg(theme.tree.name);
        if text.is_empty() && editing && body_w >= 1 {
            paint.set(body_x, area.y, "▏", cursor_style);
            paint.write(
                body_x + 1,
                area.y,
                head_fitting_cells(hint, body_w - 1),
                count_style,
            );
        } else if text.is_empty() {
            paint.write(
                body_x,
                area.y,
                head_fitting_cells(hint, body_w),
                count_style,
            );
        } else if editing && body_w >= 1 {
            let written = paint.write(
                body_x,
                area.y,
                tail_fitting_cells(&text, body_w - 1),
                text_style,
            );
            paint.set(body_x + written, area.y, "▏", cursor_style);
        } else if !editing {
            paint.write(
                body_x,
                area.y,
                head_fitting_cells(&text, body_w),
                text_style,
            );
        }
    });

    rsx! {
        Canvas {
            listeners,
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                clip: true,
                fill: Some(theme.normal),
                ..Default::default()
            },
            paint,
            ..
        }
    }
}

/// Header pill that opens or closes a search bar.
#[component]
pub fn SearchPill(scope: &mut Scope, open: bool, on_click: Option<Rc<dyn Fn()>>) -> Node {
    let theme = *use_context::<Ui>(scope).theme;
    let open = *open;
    let (key, label) = if open {
        ("Esc ", "close")
    } else {
        ("/ ", "search")
    };
    let segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new(key, theme.change.modified),
        PillSegment::new(label, theme.tree.name),
    ]);

    rsx! {
        Pill {
            segments,
            active: open,
            on_click: on_click.clone(),
        }
    }
}
