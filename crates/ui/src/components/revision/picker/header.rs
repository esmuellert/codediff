//! Top header bar and `/` search input row for [`super::RevisionPicker`].

use std::rc::Rc;

use super::SearchMode;
use crate::CommitScope;
use crate::components::context::Ui;
use crate::components::pill::{Pill, PillProps, PillSegment};
use crate::components::search_bar::{SearchBar, SearchBarProps, SearchPill, SearchPillProps};
use crate::theme::Theme;
use loom::{
    Basis, Column, ColumnProps, Gap, GapProps, Layout, Node as LoomNode, Row, RowProps, Scope,
    Text, TextProps, component, rsx, use_context,
};

fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

#[component]
pub(super) fn PickerHeader(
    scope: &mut Scope,
    mode: SearchMode,
    query: Rc<str>,
    searching: bool,
    commit_scope: CommitScope,
    pane_width: u16,
    on_toggle_scope: Rc<dyn Fn()>,
    on_toggle_search: Rc<dyn Fn()>,
    on_focus_search: Rc<dyn Fn()>,
) -> LoomNode {
    let theme = &use_context::<Ui>(scope).theme;
    let open = *mode != SearchMode::Closed;
    let top = top_bar(
        open,
        (*commit_scope, *pane_width),
        theme,
        Rc::clone(on_toggle_scope),
        Rc::clone(on_toggle_search),
    );
    if !open {
        return top;
    }
    let status = (*mode == SearchMode::Locked && *searching).then(|| Rc::from("Searching…"));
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
            SearchBar {
                key: 1u32,
                text: Rc::clone(query),
                hint: "Search revisions…",
                editing: *mode == SearchMode::Editing,
                status,
                on_click: Some(Rc::clone(on_focus_search)),
            }
        }
    }
}

fn scope_action(
    show: bool,
    scope: CommitScope,
    theme: &Theme,
    toggle_scope: Rc<dyn Fn()>,
) -> LoomNode {
    if !show {
        return LoomNode::Empty;
    }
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
            active: false,
            on_click: Some(toggle_scope),
        }
    }
}

fn top_bar(
    open: bool,
    (scope, width): (CommitScope, u16),
    theme: &Theme,
    toggle_scope: Rc<dyn Fn()>,
    toggle_search: Rc<dyn Fn()>,
) -> LoomNode {
    let base = theme.normal;
    let show_scope = !open && (width == 0 || width >= 36);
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
            SearchPill {
                key: 4u32,
                open,
                on_click: Some(toggle_search),
            }
        }
    }
}
