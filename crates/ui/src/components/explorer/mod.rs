//! The explorer.

pub mod build;
mod entry;

use std::collections::HashSet;
use std::rc::Rc;

use file_types::{File, RepoPath, Rev, Revs};
use loom::{
    Bubble, Column, ColumnProps, Layout, Listeners, Node as LoomNode, Scope, Scroll, ScrollOffset,
    ScrollProps, Text, TextProps, component, promise, rsx, use_context, use_effect, use_exit,
    use_measure, use_memo, use_ref, use_scroll, use_state,
};

use self::build::{Node, grouped_list, grouped_tree};
use self::entry::{Entry, EntryProps};
use super::context::{DirectorySelection, Ui, directory_key};
use crate::RevisionRange;
use crate::keybindings::Action;
use crate::services::{DiffService, VcsService};

const SCROLLOFF: u32 = 3;
const PREFETCH_DIRECTORY_FILES: usize = 4;

#[component]
pub fn Explorer(scope: &mut Scope) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = &ctx.theme;
    let set_file = ctx.set_file;
    let set_directory = ctx.set_directory;
    let (files, set_files) = use_state(scope, || Rc::new(Vec::<File>::new()));
    let (settled_listing, set_settled_listing) = use_state(scope, || None::<(RevisionRange, u32)>);
    let (list_error, set_list_error) = use_state(scope, || None::<String>);
    let revision_range = ctx.revision_range.clone();
    let vcs = ctx.vcs.as_ref().map(Rc::clone);
    let diff = ctx.diff.as_ref().map(Rc::clone);
    // A change on disk lists the files again; the previous list is dropped.
    let revision_range_for_watcher = revision_range.clone();
    let vcs_for_watcher = vcs.clone();
    let refreshes = crate::services::WatcherService::use_refresh(
        scope,
        ctx.watcher.as_ref(),
        revision_range.clone(),
        move |refresh| {
            if let Some(vcs) = vcs_for_watcher.as_ref() {
                vcs.invalidate(refresh);
            }
            refresh_affects_listing(refresh, &revision_range_for_watcher)
        },
    );

    let mut effective_files = Rc::clone(&files);
    let mut cache_hit = false;
    if settled_listing.as_ref() != Some(&(revision_range.clone(), refreshes))
        && let Some(vcs) = vcs.as_ref()
        && let Some(listed) = vcs.cached_files(&revision_range)
    {
        cache_hit = true;
        set_list_error.set(None);
        set_settled_listing.set(Some((revision_range.clone(), refreshes)));
        let matching_files = Rc::new(listed);
        if let Some(set_file) = set_file {
            let files_for_selection = Rc::clone(&matching_files);
            set_file.update(|selected| {
                *selected = matching_selected_file(selected.take(), &files_for_selection);
            });
        }
        if let Some(set_directory) = set_directory {
            let files_for_selection = Rc::clone(&matching_files);
            set_directory.update(|selected| {
                *selected = matching_selected_directory(selected.as_ref(), &files_for_selection);
            });
        }
        effective_files = Rc::clone(&matching_files);
        set_files.set(matching_files);
    }

    let revision_range_to_list = revision_range.clone();
    let vcs_for_list = vcs.clone();
    use_effect(scope, (revision_range, refreshes), move || {
        if cache_hit {
            return;
        }
        let Some(vcs) = vcs_for_list else {
            return;
        };
        let range_for_settle = revision_range_to_list.clone();
        let (resolver, reply) = promise::<Result<Vec<File>, String>>();
        reply.then(move |result| match result {
            Ok(listed) => {
                set_list_error.set(None);
                set_settled_listing.set(Some((range_for_settle, refreshes)));
                let matching_files = Rc::new(listed);
                if let Some(set_file) = set_file {
                    let files_for_selection = Rc::clone(&matching_files);
                    set_file.update(|selected| {
                        *selected = matching_selected_file(selected.take(), &files_for_selection);
                    });
                }
                if let Some(set_directory) = set_directory {
                    let files_for_selection = Rc::clone(&matching_files);
                    set_directory.update(|selected| {
                        *selected =
                            matching_selected_directory(selected.as_ref(), &files_for_selection);
                    });
                }
                set_files.set(matching_files);
            }
            Err(error) => {
                set_list_error.set(Some(error));
            }
        });
        vcs.list_files(revision_range_to_list, resolver);
    });

    let (selected_line, set_selected_line) = use_state(scope, || 0u32);
    let (folded, set_folded) = use_state(scope, HashSet::<String>::new);
    let (tree_mode, set_tree_mode) = use_state(scope, || {
        matches!(ctx.config.ui.explorer_mode, config::ExplorerMode::Tree)
    });

    let base = theme.normal;

    let nodes = use_memo(scope, (Rc::clone(&effective_files), folded.clone(), tree_mode), {
        let files = Rc::clone(&effective_files);
        move || {
            if tree_mode {
                grouped_tree(&files, &folded)
            } else {
                grouped_list(&files)
            }
        }
    });
    let catalog_line_count = nodes.len() as u32;
    let (node_ref, size) = use_measure(scope);
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let top_line = view.clamped_offset().y;
    let visible_start = top_line.min(catalog_line_count.saturating_sub(1));
    let visible_count = u32::from(size.height).saturating_add(4);

    // Proactively warm adjacent files on the background pool queue.
    let nodes_for_prefetch = Rc::clone(&nodes);
    let files_for_prefetch = Rc::clone(&effective_files);
    let diff_for_prefetch = diff.clone();
    use_effect(
        scope,
        (Rc::as_ptr(&nodes) as usize, selected_line),
        move || {
            let Some(diff) = diff_for_prefetch.as_deref() else {
                return;
            };
            prefetch_neighbors(
                &nodes_for_prefetch,
                &files_for_prefetch,
                selected_line as usize,
                diff,
            );
        },
    );

    // When the file list changes, keep the selection on the same item.
    let prev_files = use_ref(scope, || Rc::clone(&effective_files));
    let saved_anchor = use_ref(scope, || None::<String>);
    let files_changed = !Rc::ptr_eq(&effective_files, &*prev_files.current());
    if files_changed {
        if let Some(pos) = find_by_identity(saved_anchor.current().as_deref(), &nodes) {
            set_selected_line.set(pos as u32);
        }
        *prev_files.current() = Rc::clone(&effective_files);
    } else {
        *saved_anchor.current() = nodes.get(selected_line as usize).map(identity);
    }

    let entries: Vec<LoomNode> = nodes
        .iter()
        .skip(visible_start as usize)
        .take(visible_count as usize)
        .enumerate()
        .map(|(offset, node)| {
            let line = visible_start as usize + offset;
            rsx! {
                Entry {
                    key: line,
                    node: node.clone(),
                    selected: line as u32 == selected_line,
                }
            }
        })
        .collect();

    let nodes_for_keys = Rc::clone(&nodes);
    let files_for_keys = Rc::clone(&effective_files);
    let revision_range_for_keys = ctx.revision_range.clone();
    let keybindings = Rc::clone(&ctx.keybindings);
    let vcs_for_stage = vcs;
    let diff_for_stage = diff;
    let exit = use_exit(scope);

    let listeners = Listeners::new()
        .on_key(move |k| match k {
            k if keybindings.matches(Action::MoveDown, k) => {
                set_selected_line.update(|selected_line| {
                    let next = selected_line
                        .saturating_add(1)
                        .min(catalog_line_count.saturating_sub(1));
                    scroll.keep_y_visible(next, SCROLLOFF);
                    if let Some(node) = nodes_for_keys.get(next as usize) {
                        select_node(node, &files_for_keys, set_file, set_directory);
                    }
                    *selected_line = next;
                });
                Bubble::Stop
            }
            k if keybindings.matches(Action::MoveUp, k) => {
                set_selected_line.update(|selected_line| {
                    let next = selected_line.saturating_sub(1);
                    scroll.keep_y_visible(next, SCROLLOFF);
                    if let Some(node) = nodes_for_keys.get(next as usize) {
                        select_node(node, &files_for_keys, set_file, set_directory);
                    }
                    *selected_line = next;
                });
                Bubble::Stop
            }
            k if keybindings.matches(Action::Open, k) => {
                if let Some(node) = nodes_for_keys.get(selected_line as usize) {
                    activate_node(node, set_folded, set_file, set_directory);
                }
                Bubble::Stop
            }
            k if keybindings.matches(Action::Quit, k) => {
                exit();
                Bubble::Stop
            }
            k if keybindings.matches(Action::ToggleExplorerMode, k) => {
                set_tree_mode.update(|mode| *mode = !*mode);
                Bubble::Stop
            }
            k if keybindings.matches(Action::Stage, k) => {
                if matches!(revision_range_for_keys, RevisionRange::Worktree)
                    && let Some(node) = nodes_for_keys.get(selected_line as usize)
                {
                    toggle_stage(node, vcs_for_stage.as_deref(), diff_for_stage.as_deref());
                }
                Bubble::Stop
            }
            k if keybindings.matches(Action::FocusNext, k) => {
                loom::focus_next();
                Bubble::Stop
            }
            _ => Bubble::Continue,
        })
        .on_mouse_down(move |mouse| {
            let line =
                (top_line + u32::from(mouse.local.y)).min(catalog_line_count.saturating_sub(1));
            let already_selected = line == selected_line;
            set_selected_line.set(line);
            if let Some(node) = nodes.get(line as usize) {
                if already_selected && matches!(node, Node::Directory { .. }) {
                    activate_node(node, set_folded, set_file, set_directory);
                } else {
                    select_node(node, &effective_files, set_file, set_directory);
                }
            }
            Bubble::Stop
        });

    let list_error = list_error.map_or(LoomNode::Empty, |error| {
        rsx! {
            Text {
                text: format!("Cannot list files: {error}").into(),
                style: theme.warning,
                layout: Layout { basis: loom::Basis::Length(1), shrink: 0, ..Default::default() },
                ..
            }
        }
    });

    rsx! {
        Column {
            ref: Some(node_ref),
            focusable: true,
            auto_focus: true,
            listeners,
            layout: Layout { grow: 1, min_width: 8, fill: Some(base), ..Default::default() },
            ..,
            { list_error }
            Scroll {
                view,
                handle: Some(scroll),
                horizontal: false,
                vertical: true,
                wheel_step: 3,
                content_height: Some(catalog_line_count),
                content_offset: ScrollOffset { x: 0, y: visible_start },
                layout: Layout { grow: 1, fill: Some(base), ..Default::default() },
                ..,
                Column {
                    layout: Layout { fill: Some(base), ..Default::default() },
                    ..,
                    { entries }
                }
            }
        }
    }
}

pub fn letter(change: file_types::ChangeType) -> &'static str {
    match change {
        file_types::ChangeType::Added => "A",
        file_types::ChangeType::Deleted => "D",
        file_types::ChangeType::Modified => "M",
        file_types::ChangeType::Moved => "R",
        file_types::ChangeType::Untracked => "A",
        file_types::ChangeType::Conflicted => "!",
    }
}

fn refresh_affects_listing(refresh: watcher::Refresh, revision_range: &RevisionRange) -> bool {
    match revision_range {
        RevisionRange::Worktree => !refresh.is_empty(),
        RevisionRange::Against(_) => refresh.worktree || refresh.head || refresh.refs,
        RevisionRange::Staged(_) => refresh.index || refresh.head || refresh.refs,
        RevisionRange::Between(_, _) | RevisionRange::MergeBase(_, _) => {
            refresh.head || refresh.refs
        }
    }
}

fn toggle_stage(node: &Node, vcs: Option<&VcsService>, diff: Option<&DiffService>) {
    let Some(vcs) = vcs else {
        return;
    };
    let (path, revs) = match node {
        Node::Heading { .. } => return,
        Node::Directory { path, revs, .. } => (path, revs.clone()),
        Node::File { file, .. } => (file.path(), file.revs()),
    };
    if matches!(revs.after, Rev::Index | Rev::Worktree) {
        if let Some(diff) = diff {
            diff.invalidate_mutable();
        }
        vcs.toggle_stage(path, &revs);
    }
}

fn prefetch_neighbors(nodes: &[Node], files: &[File], selected: usize, diff: &DiffService) {
    let prefetch_node = |node: &Node| match node {
        Node::Heading { .. } => false,
        Node::File { file, .. } => {
            diff.prefetch(file.clone());
            true
        }
        Node::Directory { path, revs, .. } => {
            for file in files_under_directory(path, revs, files)
                .into_iter()
                .take(PREFETCH_DIRECTORY_FILES)
            {
                diff.prefetch(file);
            }
            true
        }
    };

    let mut forward = 0;
    for node in nodes.iter().skip(selected.saturating_add(1)) {
        if prefetch_node(node) {
            forward += 1;
            if forward >= 2 {
                break;
            }
        }
    }
    for node in nodes[..selected.min(nodes.len())].iter().rev() {
        if prefetch_node(node) {
            break;
        }
    }
}

fn activate_node(
    node: &Node,
    set_folded: loom::SetState<HashSet<String>>,
    set_file: Option<loom::SetState<Option<Rc<File>>>>,
    set_directory: Option<loom::SetState<Option<Rc<DirectorySelection>>>>,
) {
    match node {
        Node::Heading { .. } => {}
        Node::Directory { path, revs, .. } => {
            let key = directory_key(path, revs);
            set_folded.update(|folded| {
                if !folded.remove(&key) {
                    folded.insert(key);
                }
            });
        }
        Node::File { file, .. } => {
            if let Some(set_directory) = set_directory {
                set_directory.set(None);
            }
            open_file(file, set_file);
        }
    }
}

fn select_node(
    node: &Node,
    files: &[File],
    set_file: Option<loom::SetState<Option<Rc<File>>>>,
    set_directory: Option<loom::SetState<Option<Rc<DirectorySelection>>>>,
) {
    match node {
        Node::Heading { .. } => {
            if let Some(set_directory) = set_directory {
                set_directory.set(None);
            }
        }
        Node::Directory { path, revs, .. } => {
            if let Some(set_file) = set_file {
                set_file.set(None);
            }
            if let Some(set_directory) = set_directory {
                set_directory.set(Some(Rc::new(DirectorySelection {
                    path: path.clone(),
                    revs: revs.clone(),
                    files: Rc::new(files_under_directory(path, revs, files)),
                })));
            }
        }
        Node::File { file, .. } => {
            if let Some(set_directory) = set_directory {
                set_directory.set(None);
            }
            open_file(file, set_file);
        }
    }
}

/// Puts a file in the context, so the diff viewer shows it.
fn open_file(file: &File, set_file: Option<loom::SetState<Option<Rc<File>>>>) {
    if let Some(set_file) = set_file {
        set_file.set(Some(Rc::new(file.clone())));
    }
}

fn matching_selected_file(selected: Option<Rc<File>>, files: &[File]) -> Option<Rc<File>> {
    let selected = selected?;
    let matching = files.iter().find(|file| same_file_entry(file, &selected))?;
    if matching == selected.as_ref() {
        Some(selected)
    } else {
        Some(Rc::new(matching.clone()))
    }
}

fn same_file_entry(left: &File, right: &File) -> bool {
    left.path() == right.path() && left.revs().heading() == right.revs().heading()
}

fn files_under_directory(path: &RepoPath, revs: &Revs, files: &[File]) -> Vec<File> {
    let prefix = format!("{}/", path.as_str());
    files
        .iter()
        .filter(|file| file.revs() == revs.clone() && file.path().as_str().starts_with(&prefix))
        .cloned()
        .collect()
}

fn matching_selected_directory(
    selected: Option<&Rc<DirectorySelection>>,
    files: &[File],
) -> Option<Rc<DirectorySelection>> {
    let selected = selected?;
    let matching_files = files_under_directory(&selected.path, &selected.revs, files);
    if matching_files.is_empty() {
        return None;
    }
    Some(Rc::new(DirectorySelection {
        path: selected.path.clone(),
        revs: selected.revs.clone(),
        files: Rc::new(matching_files),
    }))
}

pub fn find_by_identity(saved: Option<&str>, nodes: &[Node]) -> Option<usize> {
    let saved = saved?;
    nodes.iter().position(|n| identity(n) == saved)
}

pub fn identity(node: &Node) -> String {
    match node {
        Node::Heading { name, .. } => name.to_string(),
        Node::Directory { path, revs, .. } => directory_key(path, revs),
        Node::File { file, .. } => file.path().as_str().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use file_types::{CommitHash, RepoPath, Revs};

    use super::*;

    #[test]
    fn an_unchanged_selection_keeps_its_rc() {
        let file = File::unchanged_path(
            RepoPath::new("selected.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("abc")),
        );
        let selected = Rc::new(file.clone());

        let matching = matching_selected_file(Some(Rc::clone(&selected)), &[file]).unwrap();

        assert!(Rc::ptr_eq(&matching, &selected));
    }
}
