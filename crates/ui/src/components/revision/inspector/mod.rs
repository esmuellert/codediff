//! Read-only commit inspector sidebar showing metadata, message, and changed files.

mod message;
mod metadata;

use std::collections::HashSet;
use std::rc::Rc;

use file_types::{File, Rev};
use loom::{
    Basis, Bubble, Column, ColumnProps, Divider, DividerProps, Edges, Layout, Listeners,
    Node as LoomNode, Row, RowProps, Scope, Scroll, ScrollOffset, ScrollProps, Text, TextProps,
    component, rsx, use_context, use_effect, use_measure, use_memo, use_scroll, use_state,
};

use self::message::{MessageEntry, MessageEntryProps, MessageLine};
use self::metadata::{MetadataEntry, MetadataEntryProps, MetadataField, RefField};
use crate::components::context::{Ui, directory_key};
use crate::components::explorer::build::{Node as ExplorerNode, grouped_list, grouped_tree};
use crate::components::explorer::entry::{Entry, EntryProps};
use crate::keybindings::Action;
use crate::services::VcsService;

#[derive(Clone)]
enum InspectorItem {
    Metadata(MetadataField),
    Divider,
    Message(MessageLine),
    WorktreeStatus,
    Notice { text: String, is_warning: bool },
    Explorer(ExplorerNode),
}

#[component]
pub fn CommitInspector(scope: &mut Scope, rev: Option<Rev>) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = *ctx.theme;
    let base = theme.normal;
    let vcs = ctx.vcs.as_ref().map(Rc::clone);

    let commit_hash = match rev {
        Some(Rev::Commit(hash)) => Some(hash.clone()),
        _ => None,
    };
    let is_worktree = matches!(rev, Some(Rev::Worktree));

    let (detail, detail_error) = VcsService::use_commit_detail(
        scope,
        vcs.as_ref(),
        ctx.watcher.as_ref(),
        commit_hash.clone(),
    );
    let resolved_commits = VcsService::use_resolved_commits(
        scope,
        vcs.as_ref(),
        ctx.watcher.as_ref(),
        commit_hash
            .as_ref()
            .map(|h| vec![h.as_str().to_owned()])
            .unwrap_or_default(),
    );
    let worktree_files =
        VcsService::use_worktree_files(scope, vcs.as_ref(), ctx.watcher.as_ref(), is_worktree);

    let (refs_expanded, set_refs_expanded) = use_state(scope, || false);
    let (tags_expanded, set_tags_expanded) = use_state(scope, || false);
    let (folded, set_folded) = use_state(scope, HashSet::<String>::new);
    let (tree_mode, set_tree_mode) = use_state(scope, || {
        matches!(ctx.config.ui.explorer_mode, config::ExplorerMode::Tree)
    });

    let (node_ref, size) = use_measure(scope);
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);

    let selection_key = rev.clone();
    use_effect(scope, selection_key, move || {
        scroll.scroll_y_to_start();
        set_refs_expanded.set(false);
        set_tags_expanded.set(false);
        set_folded.set(HashSet::new());
    });

    let files_loaded = if is_worktree {
        worktree_files.is_some()
    } else {
        detail.is_some()
    };
    let nodes = use_memo(
        scope,
        (
            is_worktree,
            worktree_files.as_ref().map(|f| Rc::as_ptr(f) as usize),
            detail.as_ref().map(|d| Rc::as_ptr(d) as usize),
            folded.clone(),
            tree_mode,
        ),
        {
            let worktree_files = worktree_files.clone();
            let detail = detail.clone();
            move || {
                let files: &[File] = if is_worktree {
                    worktree_files.as_deref().map_or(&[], Vec::as_slice)
                } else {
                    detail.as_deref().map_or(&[], |d| d.files.as_slice())
                };
                if tree_mode {
                    grouped_tree(files, &folded)
                } else {
                    grouped_list(files)
                }
            }
        },
    );

    let inner_width = size.width;
    let has_commit = commit_hash.is_some();
    let active_commit = detail.as_ref().map(|d| d.commit.clone()).or_else(|| {
        commit_hash
            .as_ref()
            .and_then(|h| crate::find_commit(h.as_str(), &resolved_commits).cloned())
    });
    let items = use_memo(
        scope,
        (
            has_commit,
            is_worktree,
            active_commit.clone(),
            detail.as_ref().map(|d| Rc::as_ptr(d) as usize),
            inner_width,
            refs_expanded,
            tags_expanded,
            files_loaded,
            detail_error.clone(),
            Rc::as_ptr(&nodes) as usize,
        ),
        {
            let nodes = Rc::clone(&nodes);
            let detail = detail.clone();
            move || {
                let mut out = Vec::new();
                if let Some(commit) = active_commit.as_ref() {
                    let email = detail
                        .as_deref()
                        .map(|d| d.author_email.as_str())
                        .filter(|e| !e.is_empty());
                    let body = detail.as_deref().map_or("", |d| d.body.as_str());
                    for field in MetadataField::from_commit(
                        commit,
                        email,
                        inner_width,
                        refs_expanded,
                        tags_expanded,
                        &theme,
                    ) {
                        out.push(InspectorItem::Metadata(field));
                    }
                    out.push(InspectorItem::Divider);
                    for msg_line in MessageLine::wrap(&commit.subject, body, inner_width) {
                        out.push(InspectorItem::Message(msg_line));
                    }
                    out.push(InspectorItem::Divider);
                    push_file_items(&mut out, files_loaded, detail_error.as_deref(), &nodes);
                } else if has_commit {
                    if let Some(err) = detail_error.as_deref() {
                        out.push(InspectorItem::Notice {
                            text: format!(" Cannot inspect commit: {err}"),
                            is_warning: true,
                        });
                    } else {
                        out.push(InspectorItem::Notice {
                            text: " Loading commit…".to_owned(),
                            is_warning: false,
                        });
                    }
                } else if is_worktree {
                    out.push(InspectorItem::WorktreeStatus);
                    out.push(InspectorItem::Divider);
                    push_file_items(&mut out, files_loaded, None, &nodes);
                } else {
                    out.push(InspectorItem::Notice {
                        text: " No commit selected".to_owned(),
                        is_warning: false,
                    });
                }
                out
            }
        },
    );

    let total_lines = items.len() as u32;
    let top_line = view.clamped_offset().y;
    let visible_start = top_line.min(total_lines.saturating_sub(1));
    let visible_count = u32::from(size.height).saturating_add(4);

    let muted_style = base.fg(theme.tree.count);
    let worktree_style = base.fg(theme.change.modified);
    let warning_style = theme.warning;
    let divider_style = theme.divider;

    let visible_rows: Vec<LoomNode> = items
        .iter()
        .skip(visible_start as usize)
        .take(visible_count as usize)
        .enumerate()
        .map(|(offset, item)| {
            let line_idx = visible_start as usize + offset;
            match item {
                InspectorItem::Explorer(node) => rsx! {
                    Entry { key: line_idx, node: node.clone(), selected: false }
                },
                InspectorItem::Metadata(field) => rsx! {
                    MetadataEntry { key: line_idx, field: field.clone() }
                },
                InspectorItem::Message(line) => rsx! {
                    MessageEntry { key: line_idx, line: line.clone() }
                },
                InspectorItem::Divider => rsx! {
                    Divider {
                        key: line_idx,
                        symbol: "─",
                        style: divider_style,
                        layout: Layout {
                            basis: Basis::Length(1),
                            shrink: 0,
                            pad: Edges::sides(1),
                            fill: Some(base),
                            ..Default::default()
                        },
                        ..
                    }
                },
                InspectorItem::WorktreeStatus => rsx! {
                    Row {
                        key: line_idx,
                        layout: Layout { basis: Basis::Length(1), shrink: 0, fill: Some(base), ..Default::default() },
                        ..,
                        Text { text: " status ".into(), style: muted_style, layout: Layout { basis: Basis::Length(8), shrink: 0, ..Default::default() }, .. }
                        Text { text: "● Working tree".into(), style: worktree_style, layout: Layout { grow: 1, ..Default::default() }, .. }
                    }
                },
                InspectorItem::Notice { text, is_warning } => rsx! {
                    Text {
                        key: line_idx,
                        text: text.as_str().into(),
                        style: if *is_warning { warning_style } else { muted_style },
                        layout: Layout { basis: Basis::Length(1), shrink: 0, fill: Some(base), ..Default::default() },
                        ..
                    }
                },
            }
        })
        .collect();

    let keybindings = Rc::clone(&ctx.keybindings);
    let scroll_for_key = scroll;
    let listeners = Listeners::new().on_key(move |key| {
        if keybindings.scroll_vertical(key, &scroll_for_key) {
            return Bubble::Stop;
        }
        if keybindings.matches(Action::ToggleRefs, key) {
            scroll_for_key.scroll_to(ScrollOffset { x: 0, y: top_line });
            let expand = !(refs_expanded || tags_expanded);
            set_refs_expanded.set(expand);
            set_tags_expanded.set(expand);
            return Bubble::Stop;
        }
        if keybindings.matches(Action::ToggleExplorerMode, key) {
            scroll_for_key.scroll_to(ScrollOffset { x: 0, y: top_line });
            set_tree_mode.update(|v| *v = !*v);
            return Bubble::Stop;
        }
        Bubble::Continue
    });

    let items_for_mouse = Rc::clone(&items);
    let mouse_listeners = Listeners::new().on_mouse_down(move |mouse| {
        if mouse.button != Some(loom::crossterm::event::MouseButton::Left) {
            return Bubble::Continue;
        }
        let line_idx = top_line + u32::from(mouse.local.y);
        match items_for_mouse.get(line_idx as usize) {
            Some(InspectorItem::Metadata(MetadataField::Capsules {
                toggle: Some(group),
                ..
            })) => {
                scroll.scroll_to(ScrollOffset { x: 0, y: top_line });
                match group {
                    RefField::Refs => set_refs_expanded.update(|v| *v = !*v),
                    RefField::Tags => set_tags_expanded.update(|v| *v = !*v),
                }
                Bubble::Stop
            }
            Some(InspectorItem::Explorer(ExplorerNode::Directory { path, revs, .. })) => {
                scroll.scroll_to(ScrollOffset { x: 0, y: top_line });
                let k = directory_key(path, revs);
                set_folded.update(|set| {
                    if !set.remove(&k) {
                        set.insert(k);
                    }
                });
                Bubble::Stop
            }
            _ => Bubble::Continue,
        }
    });

    rsx! {
        Column {
            ref: Some(node_ref),
            focusable: true,
            auto_focus: false,
            listeners,
            layout: Layout { grow: 1, basis: Basis::Length(0), fill: Some(base), ..Default::default() },
            ..,
            Column {
                listeners: mouse_listeners,
                layout: Layout { grow: 1, basis: Basis::Length(0), ..Default::default() },
                ..,
                Scroll {
                    view,
                    handle: Some(scroll),
                    horizontal: false,
                    vertical: true,
                    wheel_step: 3,
                    content_height: Some(total_lines),
                    content_offset: ScrollOffset { x: 0, y: visible_start },
                    layout: Layout { grow: 1, basis: Basis::Length(0), fill: Some(base), ..Default::default() },
                    ..,
                    Column {
                        layout: Layout { shrink: 0, fill: Some(base), ..Default::default() },
                        ..,
                        { visible_rows }
                    }
                }
            }
        }
    }
}

fn push_file_items(
    out: &mut Vec<InspectorItem>,
    files_loaded: bool,
    detail_error: Option<&str>,
    nodes: &[ExplorerNode],
) {
    if let Some(err) = detail_error {
        out.push(InspectorItem::Notice {
            text: format!(" Cannot inspect commit: {err}"),
            is_warning: true,
        });
    } else if !files_loaded {
        out.push(InspectorItem::Notice {
            text: " Loading files…".to_owned(),
            is_warning: false,
        });
    } else if nodes.is_empty() {
        out.push(InspectorItem::Explorer(ExplorerNode::Heading {
            name: "Changes",
            count: 0,
            added: 0,
            removed: 0,
        }));
    } else {
        for node in nodes {
            out.push(InspectorItem::Explorer(node.clone()));
        }
    }
}
