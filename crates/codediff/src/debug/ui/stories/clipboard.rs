//! Interactive `clipboard/osc52` story for manual and PTY OSC 52 verification.

use std::rc::Rc;

use anyhow::Result;
use loom::crokey::key;
use loom::crossterm::event::{KeyCode, KeyEvent, MouseButton};
use loom::{
    Basis, Bubble, Column, ColumnProps, Divider, DividerProps, Gap, GapProps, Layout, Listeners,
    Node, Row, RowProps, Scope, Text, TextProps, component, rsx, use_clipboard, use_context,
    use_state,
};
use ui::components::border::{Border, BorderProps};
use ui::components::pill::{Pill, PillProps, PillSegment};
use ui::components::{SearchBar, SearchBarProps, TextInput, Ui, apply_text_input};

use super::super::definition::{StoryComponent, StoryDefinition, StoryFixture};

pub const STORIES: &[StoryDefinition] = &[StoryDefinition {
    id: "clipboard/osc52",
    description: "Interactive OSC 52 terminal clipboard probe with presets and custom input",
    component: StoryComponent::Clipboard,
    compact: false,
    snapshot_size: (100, 24),
    initial_keys: &[],
    make_fixture: clipboard_fixture,
}];

fn clipboard_fixture() -> Result<StoryFixture> {
    Ok(StoryFixture::Clipboard)
}

struct Preset {
    digit: char,
    label: &'static str,
    payload: &'static str,
}

const PRESETS: &[Preset] = &[
    Preset {
        digit: '1',
        label: "Short revision SHA",
        payload: "2fa7871",
    },
    Preset {
        digit: '2',
        label: "Multi-line Rust snippet",
        payload: "fn greet(name: &str) -> String {\n    format!(\"Hello, {name}!\")\n}",
    },
    Preset {
        digit: '3',
        label: "Unicode, CJK & Emoji",
        payload: "修订对比 · 剪贴板测试 🦀 ✓",
    },
    Preset {
        digit: '4',
        label: "Path with special chars",
        payload: "crates/ui/src/components/diff_viewer/code_text.rs:142",
    },
];

#[derive(Clone, PartialEq, Eq)]
struct CopyStatus {
    count: usize,
    payload: Option<String>,
}

fn single_line_preview(text: &str) -> String {
    text.replace('\n', "\\n")
}

#[component]
pub(crate) fn ClipboardStory(scope: &mut Scope) -> Node {
    let theme = *use_context::<Ui>(scope).theme;
    let clipboard = use_clipboard(scope);
    let (selected, set_selected) = use_state(scope, || 0usize);
    let (status, set_status) = use_state(scope, || CopyStatus {
        count: 0,
        payload: None,
    });
    let (editing, set_editing) = use_state(scope, || false);
    let (custom, set_custom) = use_state(scope, String::new);

    let send_copy = Rc::new(move |text: &str| {
        clipboard.write(text);
        let next = text.to_owned();
        set_status.update(|cur| {
            cur.count += 1;
            cur.payload = Some(next);
        });
    });

    let listeners = {
        let send_copy = Rc::clone(&send_copy);
        let custom_value = custom.clone();
        Listeners::new().on_key(move |pressed| {
            if editing {
                if pressed == key!(esc) {
                    set_editing.set(false);
                    return Bubble::Stop;
                }
                if pressed == key!(enter) {
                    if !custom_value.is_empty() {
                        send_copy(&custom_value);
                    }
                    set_editing.set(false);
                    return Bubble::Stop;
                }
                match apply_text_input(&custom_value, pressed) {
                    TextInput::Ignored => return Bubble::Continue,
                    TextInput::Consumed => return Bubble::Stop,
                    TextInput::Changed(next) => {
                        set_custom.set(next);
                        return Bubble::Stop;
                    }
                }
            }

            if pressed == key!('/') {
                set_editing.set(true);
                return Bubble::Stop;
            }
            if pressed == key!(j) || pressed == key!(down) {
                set_selected.update(|cur| {
                    if *cur + 1 < PRESETS.len() {
                        *cur += 1;
                    }
                });
                return Bubble::Stop;
            }
            if pressed == key!(k) || pressed == key!(up) {
                set_selected.update(|cur| *cur = cur.saturating_sub(1));
                return Bubble::Stop;
            }
            if pressed == key!(enter) || pressed == key!(y) {
                send_copy(PRESETS[selected].payload);
                return Bubble::Stop;
            }
            for (idx, preset) in PRESETS.iter().enumerate() {
                if pressed
                    == loom::crokey::KeyCombination::from(KeyEvent::from(KeyCode::Char(
                        preset.digit,
                    )))
                {
                    set_selected.set(idx);
                    send_copy(preset.payload);
                    return Bubble::Stop;
                }
            }
            Bubble::Continue
        })
    };

    let base = theme.normal;
    let heading_style = base.fg(theme.tree.heading);
    let divider_style = base.patch(theme.divider);

    let edit_pill_segments: Rc<[PillSegment]> = if editing {
        Rc::from([
            PillSegment::new("Esc ", theme.change.modified),
            PillSegment::new("done", theme.tree.name),
        ])
    } else {
        Rc::from([
            PillSegment::new("/ ", theme.change.modified),
            PillSegment::new("custom", theme.tree.name),
        ])
    };
    let on_pill_click = Rc::new(move || set_editing.update(|v| *v = !*v));
    let on_bar_click = Rc::new(move || set_editing.set(true));

    let bar_status: Rc<str> = if editing {
        "↵ copy · Esc done".into()
    } else if custom.is_empty() {
        "/ edit".into()
    } else {
        "/ edit · ↵ copy".into()
    };

    let preset_rows: Vec<Node> = PRESETS
        .iter()
        .enumerate()
        .map(|(idx, preset)| {
            let is_selected = idx == selected;
            let row_base = if is_selected {
                base.patch(theme.cursor_line)
            } else {
                base
            };
            let marker_style = row_base.fg(if is_selected {
                theme.line_number_current.fg.unwrap_or(theme.tree.heading)
            } else {
                theme.tree.marker
            });
            let digit_style = row_base.fg(theme.tree.directory);
            let label_style = row_base.fg(if is_selected {
                theme.tree.heading
            } else {
                theme.tree.name
            });
            let preview_style = row_base.fg(if is_selected {
                theme.tree.name
            } else {
                theme.tree.previous
            });

            let send_copy = Rc::clone(&send_copy);
            let payload = preset.payload;
            let row_listeners = Listeners::new().on_mouse_down(move |mouse| {
                if mouse.button == Some(MouseButton::Left) {
                    set_selected.set(idx);
                    send_copy(payload);
                    Bubble::Stop
                } else {
                    Bubble::Continue
                }
            });

            let digit_text: Rc<str> = format!("{}  ", preset.digit).into();
            let preview: Rc<str> = single_line_preview(preset.payload).into();

            rsx! {
                Row {
                    key: idx,
                    listeners: row_listeners,
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        gap: 0,
                        fill: Some(row_base),
                        ..Default::default()
                    },
                    ..,
                    Text {
                        key: 0u32,
                        text: if is_selected { Rc::from(" › ") } else { Rc::from("   ") },
                        style: marker_style,
                        layout: Layout { basis: Basis::Length(3), shrink: 0, ..Default::default() },
                        ..
                    }
                    Text {
                        key: 1u32,
                        text: digit_text,
                        style: digit_style,
                        layout: Layout { basis: Basis::Length(4), shrink: 0, ..Default::default() },
                        ..
                    }
                    Text {
                        key: 2u32,
                        text: Rc::from(preset.label),
                        style: label_style,
                        layout: Layout { basis: Basis::Length(26), shrink: 0, ..Default::default() },
                        ..
                    }
                    Text {
                        key: 3u32,
                        text: preview,
                        style: preview_style,
                        layout: Layout { grow: 1, clip: true, ..Default::default() },
                        ..
                    }
                }
            }
        })
        .collect();

    let (copied_value, copied_style, sent_bytes) = match &status.payload {
        None => (
            Rc::from("none — press 1-4, Enter, or click a row"),
            base.fg(theme.tree.count),
            0usize,
        ),
        Some(payload) => (
            Rc::from(single_line_preview(payload)),
            base.fg(theme.tree.name),
            payload.len(),
        ),
    };
    let sent_value: Rc<str> = format!("#{} ({sent_bytes} bytes)", status.count).into();
    let sent_style = base.fg(if status.count > 0 {
        theme.change.gained
    } else {
        theme.tree.count
    });
    let label_col_style = base.fg(theme.tree.previous);

    rsx! {
        Border {
            layout: Layout { grow: 1, ..Default::default() },
            Column {
                focusable: true,
                auto_focus: true,
                listeners,
                layout: Layout { grow: 1, fill: Some(base), ..Default::default() },
                ..,
                Row {
                    key: 0u32,
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        fill: Some(base),
                        ..Default::default()
                    },
                    ..,
                    Text {
                        key: 0u32,
                        text: Rc::from(" clipboard"),
                        style: heading_style,
                        layout: Layout { basis: Basis::Length(10), shrink: 0, ..Default::default() },
                        ..
                    }
                    Gap {
                        key: 1u32,
                        layout: Layout { grow: 1, shrink: 1, ..Default::default() },
                        ..
                    }
                    Pill {
                        key: 2u32,
                        segments: edit_pill_segments,
                        active: editing,
                        on_click: Some(on_pill_click),
                    }
                    Gap {
                        key: 3u32,
                        layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                        ..
                    }
                }
                SearchBar {
                    key: 1u32,
                    text: Rc::from(custom.as_str()),
                    hint: "Type custom OSC 52 payload…",
                    editing,
                    status: Some(bar_status),
                    on_click: Some(on_bar_click),
                }
                Divider {
                    key: 2u32,
                    symbol: "─",
                    style: divider_style,
                    layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                    ..
                }
                Column {
                    key: 3u32,
                    layout: Layout { grow: 1, fill: Some(base), ..Default::default() },
                    ..,
                    { preset_rows }
                }
                Divider {
                    key: 4u32,
                    symbol: "─",
                    style: divider_style,
                    layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                    ..
                }
                Row {
                    key: 5u32,
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        fill: Some(base),
                        ..Default::default()
                    },
                    ..,
                    Text {
                        key: 0u32,
                        text: Rc::from(" Last copied  "),
                        style: label_col_style,
                        layout: Layout { basis: Basis::Length(14), shrink: 0, ..Default::default() },
                        ..
                    }
                    Text {
                        key: 1u32,
                        text: copied_value,
                        style: copied_style,
                        layout: Layout { grow: 1, clip: true, ..Default::default() },
                        ..
                    }
                }
                Row {
                    key: 6u32,
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        fill: Some(base),
                        ..Default::default()
                    },
                    ..,
                    Text {
                        key: 0u32,
                        text: Rc::from(" Sent         "),
                        style: label_col_style,
                        layout: Layout { basis: Basis::Length(14), shrink: 0, ..Default::default() },
                        ..
                    }
                    Text {
                        key: 1u32,
                        text: sent_value,
                        style: sent_style,
                        layout: Layout { grow: 1, ..Default::default() },
                        ..
                    }
                }
            }
        }
    }
}
