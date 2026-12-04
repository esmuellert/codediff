//! Top header bar and `/` search input row for [`super::RevisionPicker`].

use std::rc::Rc;

use crate::CommitScope;
use crate::components::pill::{Pill, PillProps, PillSegment};
use crate::theme::Theme;
use loom::{
    Basis, Column, ColumnProps, Gap, GapProps, Layout, Node as LoomNode, Row, RowProps, Text,
    TextProps, rsx,
};

fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

pub(super) fn header(
    query: Option<&str>,
    scope: (CommitScope, u16),
    theme: &Theme,
    toggle_scope: impl Fn() + 'static,
    toggle_search: impl Fn() + 'static,
) -> LoomNode {
    let searching = query.is_some();
    let top = top_bar(searching, scope, theme, toggle_scope, toggle_search);
    let Some(query) = query else {
        return top;
    };
    let input = search_bar(query, theme);
    rsx! {
        Column {
            key: 0u32,
            layout: Layout {
                basis: Basis::Length(2),
                shrink: 0,
                fill: Some(theme.normal),
                ..Default::default()
            },
            ..,
            { top }
            { input }
        }
    }
}

fn scope_action(
    show: bool,
    scope: CommitScope,
    theme: &Theme,
    toggle_scope: impl Fn() + 'static,
) -> LoomNode {
    if !show {
        return LoomNode::Empty;
    }
    let active = scope == CommitScope::All;
    let label = match scope {
        CommitScope::Smart => "smart",
        CommitScope::All => "all refs",
    };
    let segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new("r ", theme.change.modified),
        PillSegment::new(label, theme.tree.name),
    ]);
    rsx! {
        Pill {
            key: 2u32,
            segments,
            active,
            on_click: Some(Rc::new(toggle_scope)),
        }
    }
}

fn top_bar(
    searching: bool,
    (scope, width): (CommitScope, u16),
    theme: &Theme,
    toggle_scope: impl Fn() + 'static,
    toggle_search: impl Fn() + 'static,
) -> LoomNode {
    let base = theme.normal;
    let show_scope = !searching && (width == 0 || width >= 36);
    let scope_node = scope_action(show_scope, scope, theme, toggle_scope);
    let scope_gap = if show_scope {
        rsx! {
            Gap {
                key: 3u32,
                layout: Layout {
                    basis: Basis::Length(1),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
        }
    } else {
        LoomNode::Empty
    };
    let (action_key, action_label) = if searching {
        ("Esc ", "close")
    } else {
        ("/ ", "search")
    };
    let action_segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new(action_key, theme.change.modified),
        PillSegment::new(action_label, theme.tree.name),
    ]);
    let action_pill = rsx! {
        Pill {
            key: 4u32,
            segments: action_segments,
            active: searching,
            on_click: Some(Rc::new(toggle_search)),
        }
    };

    rsx! {
        Row {
            key: 0u32,
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                clip: true,
                fill: Some(base),
                ..Default::default()
            },
            ..,
            Text {
                key: 0u32,
                text: Rc::from("git log"),
                style: base.fg(theme.tree.heading),
                layout: Layout {
                    basis: Basis::Length(cell_width("git log")),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
            Gap {
                key: 1u32,
                layout: Layout {
                    grow: 1,
                    shrink: 1,
                    ..Default::default()
                },
                ..
            }
            { scope_node }
            { scope_gap }
            { action_pill }
        }
    }
}

fn search_bar(query: &str, theme: &Theme) -> LoomNode {
    let style = theme.normal.patch(theme.cursor_line);
    let prompt_style = style.fg(theme.tree.heading);
    let (body_text, body_style): (Rc<str>, _) = if query.is_empty() {
        (Rc::from("Search revisions…"), style.fg(theme.tree.count))
    } else {
        (Rc::from(query), style.fg(theme.tree.name))
    };

    rsx! {
        Row {
            key: 1u32,
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                clip: true,
                fill: Some(style),
                ..Default::default()
            },
            ..,
            Text {
                key: 0u32,
                text: Rc::from(" > "),
                style: prompt_style,
                layout: Layout {
                    basis: Basis::Length(3),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
            Text {
                key: 1u32,
                text: body_text,
                style: body_style,
                layout: Layout {
                    grow: 1,
                    shrink: 1,
                    clip: true,
                    ..Default::default()
                },
                ..
            }
        }
    }
}
