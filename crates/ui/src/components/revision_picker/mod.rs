//! Revision picker with `/` search filtering, pinned `Working tree`, and
//! scroll/selection restoration on search exit.

mod build;
pub mod commit_graph;
mod entry;
mod header;
mod worktree;
mod worktree_summary;

use std::rc::Rc;

use crokey::crossterm::event::{KeyCode, KeyModifiers, MouseButton};
use crokey::{KeyCombination, OneToThree, key};
use file_types::{CommitHash, Rev};
use loom::{
    Basis, Bubble, Column, ColumnProps, Divider, DividerProps, Layout, Listeners, Node as LoomNode,
    Scope, Scroll, ScrollHandle, ScrollOffset, ScrollProps, Text, TextProps, component, rsx,
    use_context, use_effect, use_exit, use_layout_effect, use_measure, use_memo, use_ref,
    use_scroll, use_state,
};

use self::build::{ListItem, PickerPool, RevisionList, build_list};
use self::commit_graph::{
    CommitGraph, DEFAULT_MAX_EDGE_SPAN, Spotlight, SpotlightTarget, SymbolSet,
};
use self::entry::{
    ContinuationEntry, ContinuationEntryProps, Entry, EntryProps, max_graph_width_for_pane,
};
use self::header::header;
use self::worktree::{WorktreeEntry, WorktreeEntryProps};
use self::worktree_summary::use_worktree_summary;
use super::context::Ui;
use super::revisions::{RevisionSide, apply_picked_revision, initial_for_side};
use crate::CommitScope;
use crate::keybindings::Action;
use crate::services::VcsService;

const SCROLLOFF: u32 = 3;
const PREFETCH_MARGIN: usize = 100;
const MAX_PENDING_JUMP_BATCHES: usize = 10;

fn toggle_commit_scope(scope: CommitScope) -> CommitScope {
    match scope {
        CommitScope::Smart => CommitScope::All,
        CommitScope::All => CommitScope::Smart,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SavedBrowse {
    selected: usize,
    scroll_offset: ScrollOffset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct JumpEntry {
    rev: Rev,
    scroll_offset: ScrollOffset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingJump {
    target: CommitHash,
    loaded_len: usize,
    batches_used: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SpotlightOwner {
    #[default]
    Keyboard,
    MouseHover {
        item_index: usize,
        lane: Option<usize>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PickerState {
    scope: CommitScope,
    searching: bool,
    query: String,
    selected: usize,
    browse_anchor: Option<Rev>,
    saved_browse: Option<SavedBrowse>,
    jump_stack: Vec<JumpEntry>,
    pending_jump: Option<PendingJump>,
    spotlight_owner: SpotlightOwner,
    last_mouse_cell: Option<(u16, u16)>,
}

impl PickerState {
    fn active_index(&self, initial: Option<&Rev>, current_list: &RevisionList) -> usize {
        if self.query.trim().is_empty()
            && let Some(target) = self.browse_anchor.as_ref().or(initial)
            && let Some(index) = current_list.candidates.iter().position(|rev| rev == target)
        {
            return index;
        }
        clamp_index(self.selected, current_list.candidates.len())
    }

    fn toggle_scope(&mut self, initial: Option<&Rev>, current_list: &RevisionList) {
        let current = self.active_index(initial, current_list);
        if self.browse_anchor.is_none() {
            self.browse_anchor = current_list.candidates.get(current).cloned();
        }
        self.jump_stack.clear();
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        self.selected = 0;
        self.scope = toggle_commit_scope(self.scope);
    }

    fn open_search(&mut self, initial: Option<&Rev>, current_list: &RevisionList, top_line: u32) {
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        let current = self.active_index(initial, current_list);
        self.selected = current;
        if self.browse_anchor.is_none() {
            self.browse_anchor = current_list.candidates.get(current).cloned();
        }
        if self.saved_browse.is_none() {
            self.saved_browse = Some(SavedBrowse {
                selected: current,
                scroll_offset: ScrollOffset { x: 0, y: top_line },
            });
        }
        self.searching = true;
    }

    fn close_search(&mut self, browse_list: RevisionList, scroll: ScrollHandle) {
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        let restored = if let Some(saved) = self.saved_browse.take() {
            scroll.scroll_to(saved.scroll_offset);
            clamp_index(saved.selected, browse_list.candidates.len())
        } else {
            clamp_index(self.selected, browse_list.candidates.len())
        };
        let next_rev = browse_list.candidates.get(restored).cloned();
        self.searching = false;
        self.query.clear();
        self.selected = restored;
        self.browse_anchor = next_rev;
    }

    fn apply_query(
        &mut self,
        next_query: String,
        initial: Option<&Rev>,
        current_list: &RevisionList,
        next_list: RevisionList,
        top_line: u32,
        scroll: ScrollHandle,
    ) {
        let was_filtering = !self.query.trim().is_empty();
        let now_filtering = !next_query.trim().is_empty();

        if !was_filtering && now_filtering && self.saved_browse.is_none() {
            let current = self.active_index(initial, current_list);
            self.saved_browse = Some(SavedBrowse {
                selected: current,
                scroll_offset: ScrollOffset { x: 0, y: top_line },
            });
        }

        let next_selected = if !now_filtering {
            if let Some(saved) = self.saved_browse.take() {
                scroll.scroll_to(saved.scroll_offset);
                clamp_index(saved.selected, next_list.candidates.len())
            } else {
                clamp_index(self.selected, next_list.candidates.len())
            }
        } else {
            scroll.scroll_to(ScrollOffset::ZERO);
            0
        };

        let next_rev = next_list.candidates.get(next_selected).cloned();
        self.query = next_query;
        self.selected = next_selected;
        if !now_filtering {
            self.browse_anchor = next_rev;
        }
    }

    fn move_by(
        &mut self,
        delta: isize,
        initial: Option<&Rev>,
        current_list: &RevisionList,
        scroll: ScrollHandle,
    ) {
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        let total = current_list.candidates.len();
        if total == 0 {
            return;
        }
        let prev = self.active_index(initial, current_list);
        let next = if delta < 0 {
            prev.saturating_sub(delta.unsigned_abs())
        } else {
            prev.saturating_add(delta as usize).min(total - 1)
        };
        if let Some(item_y) = current_list.item_for_candidate(next) {
            scroll.keep_y_visible(item_y as u32, SCROLLOFF);
        }
        self.selected = next;
        if self.query.trim().is_empty() {
            self.browse_anchor = current_list.candidates.get(next).cloned();
        }
    }

    fn jump_to(&mut self, to_end: bool, current_list: &RevisionList, scroll: ScrollHandle) {
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        let total = current_list.candidates.len();
        if total == 0 {
            return;
        }
        let next = if to_end { total - 1 } else { 0 };
        if let Some(item_y) = current_list.item_for_candidate(next) {
            scroll.keep_y_visible(item_y as u32, 0);
        }
        self.selected = next;
        if self.query.trim().is_empty() {
            self.browse_anchor = current_list.candidates.get(next).cloned();
        }
    }

    fn jump_to_parent(
        &mut self,
        initial: Option<&Rev>,
        current_list: &RevisionList,
        graph: (&CommitGraph, &[crate::Commit], bool),
        current_scroll: ScrollOffset,
        scroll: ScrollHandle,
    ) -> Option<ScrollOffset> {
        let (graph, commits, can_load_more) = graph;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        if !self.query.trim().is_empty() {
            return None;
        }
        self.pending_jump = None;
        let current = self.active_index(initial, current_list);
        let current_rev = current_list.candidates.get(current)?.clone();
        let Rev::Commit(ref current_hash) = current_rev else {
            return None;
        };
        let commit_index = commits
            .iter()
            .position(|entry| entry.hash == *current_hash)?;
        let target_hash = graph.jump_target(commit_index, commits)?;
        if target_hash == *current_hash {
            return None;
        }

        let target_rev = Rev::Commit(target_hash.clone());
        if let Some(target_candidate) = current_list
            .candidates
            .iter()
            .position(|candidate| *candidate == target_rev)
        {
            self.jump_stack.push(JumpEntry {
                rev: current_rev,
                scroll_offset: current_scroll,
            });
            let mut next_scroll = current_scroll;
            if let Some(item_y) = current_list.item_for_candidate(target_candidate) {
                scroll.keep_y_visible(item_y as u32, SCROLLOFF);
                next_scroll =
                    projected_scroll_offset(current_scroll, item_y as u32, SCROLLOFF, scroll);
            }
            self.selected = target_candidate;
            self.browse_anchor = Some(target_rev);
            return Some(next_scroll);
        }
        if can_load_more {
            self.jump_stack.push(JumpEntry {
                rev: current_rev,
                scroll_offset: current_scroll,
            });
            self.pending_jump = Some(PendingJump {
                target: target_hash,
                loaded_len: 0,
                batches_used: 0,
            });
        }
        None
    }

    fn jump_back(
        &mut self,
        current_list: &RevisionList,
        scroll: ScrollHandle,
    ) -> Option<ScrollOffset> {
        self.pending_jump = None;
        self.spotlight_owner = SpotlightOwner::Keyboard;
        let entry = self.jump_stack.pop()?;
        if let Some(candidate) = current_list
            .candidates
            .iter()
            .position(|rev| *rev == entry.rev)
        {
            self.selected = candidate;
        }
        self.browse_anchor = Some(entry.rev);
        scroll.scroll_to(entry.scroll_offset);
        Some(entry.scroll_offset)
    }
}

fn clamp_index(index: usize, len: usize) -> usize {
    if len == 0 { 0 } else { index.min(len - 1) }
}

#[component]
pub fn RevisionPicker(scope: &mut Scope) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = &ctx.theme;
    let base = theme.normal;
    let symbol_set = if ctx.branch_drawing {
        SymbolSet::BranchDrawing
    } else {
        SymbolSet::BoxDrawing
    };

    let (mut picker, set_picker) = use_state(scope, PickerState::default);
    let (mut initial_scrolled, set_initial_scrolled) = use_state(scope, || false);
    let last_side = use_ref(scope, || ctx.picking);
    if *last_side.current() != ctx.picking {
        *last_side.current() = ctx.picking;
        picker = PickerState::default();
        initial_scrolled = false;
        set_picker.set(PickerState::default());
        set_initial_scrolled.set(false);
    }

    let (commits, load_more, commits_loading) =
        VcsService::use_commits(scope, ctx.vcs.as_ref(), ctx.watcher.as_ref(), picker.scope);
    let commits = &commits;
    let refs = VcsService::use_refs(scope, ctx.vcs.as_ref(), ctx.watcher.as_ref());
    let (searched_commits, searched_exact) = VcsService::use_search_commits(
        scope,
        ctx.vcs.as_ref(),
        ctx.watcher.as_ref(),
        &picker.query,
    );
    let show_worktree = ctx.picking != Some(RevisionSide::Left);
    let loaded_summary =
        use_worktree_summary(scope, show_worktree, ctx.vcs.as_ref(), ctx.watcher.as_ref());
    let worktree_summary: Option<Rc<str>> =
        show_worktree.then(|| loaded_summary.unwrap_or_else(|| Rc::from("")));

    let pool = Rc::new(PickerPool {
        browse: Rc::clone(commits),
        refs,
        searched: searched_commits,
        searched_query: searched_exact.then(|| picker.query.trim().to_owned()),
        worktree_summary: worktree_summary.clone(),
    });

    let (node_ref, size) = use_measure(scope);
    let max_edge_span = usize::from(size.height).max(DEFAULT_MAX_EDGE_SPAN);
    let commits_for_graph = Rc::clone(commits);
    let graph = use_memo(scope, (Rc::clone(commits), max_edge_span), move || {
        CommitGraph::with_max_edge_span(&commits_for_graph, max_edge_span)
    });

    let pool_for_list = Rc::clone(&pool);
    let query_for_list = picker.query.clone();
    let list = use_memo(scope, ((*pool).clone(), picker.query.clone()), move || {
        build_list(&pool_for_list, &query_for_list)
    });
    let initial = ctx
        .picking
        .and_then(|side| initial_for_side(side, &ctx.revision_range, &list.commits));

    let filtering = !picker.query.trim().is_empty();
    let target = picker.browse_anchor.as_ref().or(initial.as_ref());
    let anchor_index = if !filtering {
        target.and_then(|rev| list.candidates.iter().position(|c| c == rev))
    } else {
        None
    };
    let active_selected =
        anchor_index.unwrap_or_else(|| clamp_index(picker.selected, list.candidates.len()));

    let selected_rev = list.candidates.get(active_selected).cloned();
    let selected_hash = match &selected_rev {
        Some(Rev::Commit(hash)) => Some(hash.as_str()),
        _ => None,
    };

    let spotlight_target: Option<SpotlightTarget> = if filtering || picker.searching {
        None
    } else {
        match picker.spotlight_owner {
            SpotlightOwner::Keyboard => match list
                .item_for_candidate(active_selected)
                .and_then(|idx| list.items.get(idx))
            {
                Some(ListItem::Commit {
                    graph_index: Some(graph_idx),
                    ..
                }) => Some(SpotlightTarget {
                    commit_index: *graph_idx,
                    lane: None,
                }),
                _ => None,
            },
            SpotlightOwner::MouseHover { item_index, lane } => match list.items.get(item_index) {
                Some(ListItem::Commit {
                    graph_index: Some(graph_idx),
                    ..
                }) => Some(SpotlightTarget {
                    commit_index: *graph_idx,
                    lane,
                }),
                _ => None,
            },
        }
    };
    let graph_for_spotlight = Rc::clone(&graph);
    let commits_for_spotlight = Rc::clone(commits);
    let spotlight = use_memo(
        scope,
        (Rc::clone(&graph), Rc::clone(commits), spotlight_target),
        move || match spotlight_target {
            Some(target) => graph_for_spotlight.spotlight(&commits_for_spotlight, target),
            None => Spotlight::NONE,
        },
    );

    let has_continuation = !filtering && graph.has_continuation();
    let show_loading_row = !filtering && commits_loading && !list.items.is_empty();
    let item_count =
        (list.items.len() + usize::from(has_continuation) + usize::from(show_loading_row)) as u32;
    use_layout_effect(scope, (), move || {
        if let Some(handle) = *node_ref.current() {
            handle.focus();
        }
    });
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let header_lines: u16 = if picker.searching { 2 } else { 1 };
    let viewport_lines = size.height.saturating_sub(header_lines);
    let top_line = view.clamped_offset().y;
    let visible_start = top_line.min(item_count.saturating_sub(1));
    let visible_count = u32::from(size.height).saturating_add(4);

    let selected_item = list.item_for_candidate(active_selected).unwrap_or(0);
    let viewport_bottom = (top_line + u32::from(viewport_lines)) as usize;
    let reach = selected_item.max(viewport_bottom);
    let can_load_more = load_more.is_some();
    let load_more_for_prefetch = load_more.clone();
    let should_prefetch = !filtering
        && can_load_more
        && commits.len() >= VcsService::COMMIT_BATCH_SIZE
        && reach >= commits.len().saturating_sub(PREFETCH_MARGIN);
    use_effect(scope, (should_prefetch, commits.len()), move || {
        if let (true, Some(load_more)) = (should_prefetch, load_more_for_prefetch) {
            load_more();
        }
    });

    let pending_jump = picker.pending_jump.clone();
    let list_for_pending = Rc::clone(&list);
    let commits_len_for_pending = commits.len();
    use_layout_effect(
        scope,
        (pending_jump.clone(), commits_len_for_pending, filtering),
        move || {
            let Some(pending) = pending_jump else {
                return;
            };
            if filtering {
                set_picker.update(|state| state.pending_jump = None);
                return;
            }
            let target_rev = Rev::Commit(pending.target);
            if let Some(candidate) = list_for_pending
                .candidates
                .iter()
                .position(|rev| *rev == target_rev)
            {
                if let Some(item_y) = list_for_pending.item_for_candidate(candidate) {
                    scroll.keep_y_visible(item_y as u32, SCROLLOFF);
                }
                set_picker.update(|state| {
                    state.pending_jump = None;
                    state.selected = candidate;
                    state.browse_anchor = Some(target_rev);
                });
            }
        },
    );

    let pending_for_fetch = picker.pending_jump.clone();
    let list_for_fetch = Rc::clone(&list);
    let load_more_for_pending = load_more;
    use_effect(
        scope,
        (
            pending_for_fetch.clone(),
            commits_len_for_pending,
            load_more_for_pending.is_some(),
            filtering,
        ),
        move || {
            let Some(pending) = pending_for_fetch else {
                return;
            };
            if filtering {
                return;
            }
            let target_rev = Rev::Commit(pending.target.clone());
            if list_for_fetch.candidates.contains(&target_rev) {
                return;
            }
            if pending.batches_used >= MAX_PENDING_JUMP_BATCHES {
                set_picker.update(|state| state.pending_jump = None);
            } else if pending.loaded_len != commits_len_for_pending
                && let Some(load_more) = load_more_for_pending
            {
                set_picker.update(|state| {
                    if let Some(active) = state.pending_jump.as_mut()
                        && active.target == pending.target
                        && active.loaded_len != commits_len_for_pending
                    {
                        active.loaded_len = commits_len_for_pending;
                        active.batches_used += 1;
                    }
                });
                load_more();
            } else if load_more_for_pending.is_none()
                && pending.loaded_len != commits_len_for_pending
            {
                set_picker.update(|state| state.pending_jump = None);
            }
        },
    );

    let has_commits = !commits.is_empty();
    let first_hash = commits.first().map(|commit| commit.hash.clone());
    let last_scope_key = use_ref(scope, || (picker.scope, None::<file_types::CommitHash>));
    let scope_changed = last_scope_key.current().0 != picker.scope;
    let scope_list_settled = last_scope_key.current().1 != first_hash;
    let anchor_shifted = picker.browse_anchor.is_some()
        && anchor_index.is_some_and(|index| index != picker.selected);
    let current_scope = picker.scope;
    let list_for_initial = Rc::clone(&list);
    use_layout_effect(
        scope,
        (
            has_commits,
            initial_scrolled,
            anchor_shifted,
            current_scope,
            first_hash.clone(),
            size.height,
            item_count,
        ),
        move || {
            let needs_scope_keep_visible = !filtering
                && has_commits
                && (scope_changed || scope_list_settled)
                && initial_scrolled;
            *last_scope_key.current() = (current_scope, first_hash);

            if anchor_shifted {
                set_picker.update(|state| {
                    if state.query.trim().is_empty() {
                        state.selected = active_selected;
                    }
                });
            }
            if has_commits && !initial_scrolled && size.height > 0 && item_count > 0 {
                if let Some(item_y) = list_for_initial.item_for_candidate(active_selected) {
                    scroll.keep_y_visible(item_y as u32, SCROLLOFF);
                }
                set_initial_scrolled.set(true);
            } else if needs_scope_keep_visible
                && size.height > 0
                && item_count > 0
                && let Some(item_y) = list_for_initial.item_for_candidate(active_selected)
            {
                scroll.keep_y_visible(item_y as u32, SCROLLOFF);
            }
        },
    );

    let summary_text = worktree_summary.clone().unwrap_or_else(|| Rc::from(""));

    let entries: Vec<LoomNode> = list
        .items
        .iter()
        .skip(visible_start as usize)
        .take(visible_count as usize)
        .enumerate()
        .map(|(offset, item)| {
            let line = visible_start as usize + offset;
            match item {
                ListItem::Worktree { candidate_index } => rsx! {
                    WorktreeEntry {
                        key: line,
                        summary: Rc::clone(&summary_text),
                        filtering,
                        selected: *candidate_index == active_selected,
                    }
                },
                ListItem::Separator => rsx! {
                    Divider {
                        key: line,
                        symbol: "─",
                        style: theme.divider,
                        layout: Layout {
                            basis: Basis::Length(1),
                            shrink: 0,
                            ..Default::default()
                        },
                        ..
                    }
                },
                ListItem::Commit {
                    commit_index,
                    graph_index,
                    candidate_index,
                } => {
                    let (cells, dimmed) = match graph_index {
                        Some(index) => (
                            graph.clipped_spotlight_cells(
                                *index,
                                commits,
                                size.width,
                                selected_hash,
                                &spotlight,
                                symbol_set,
                            ),
                            !spotlight.contains_commit(*index),
                        ),
                        None => (Rc::from([]), false),
                    };
                    rsx! {
                        Entry {
                            key: line,
                            commit: list.commits[*commit_index].clone(),
                            cells,
                            selected: *candidate_index == active_selected,
                            dimmed,
                        }
                    }
                }
            }
        })
        .collect();
    let mut entries = entries;
    if has_continuation
        && (list.items.len() as u32) >= visible_start
        && (list.items.len() as u32) < visible_start.saturating_add(visible_count)
    {
        entries.push(rsx! {
            ContinuationEntry {
                key: list.items.len(),
                cells: graph.continuation_spotlight_cells(commits.len(), &spotlight, symbol_set),
            }
        });
    }
    let loading_line = list.items.len() + usize::from(has_continuation);
    if show_loading_row
        && (loading_line as u32) >= visible_start
        && (loading_line as u32) < visible_start.saturating_add(visible_count)
    {
        entries.push(rsx! {
            Text {
                key: loading_line,
                text: Rc::from(" Loading commits…"),
                style: base.fg(theme.tree.count),
                layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                ..
            }
        });
    }

    let keybindings = Rc::clone(&ctx.keybindings);
    let exit = use_exit(scope);

    let scroll_pos = use_ref(scope, || ScrollOffset::ZERO);
    *scroll_pos.current() = ScrollOffset { x: 0, y: top_line };

    let pool_for_keys = Rc::clone(&pool);
    let list_for_keys = Rc::clone(&list);
    let graph_for_keys = Rc::clone(&graph);
    let commits_for_keys = Rc::clone(commits);
    let rendered_query = picker.query.clone();
    let picking = ctx.picking;
    let set_picking = ctx.set_picking;
    let set_revision_range = ctx.set_revision_range;
    let revision_range_for_keys = ctx.revision_range.clone();
    let initial_for_keys = initial.clone();
    let can_close = picking.is_some() && set_picking.is_some();

    let key_listeners = Listeners::new().on_key(move |pressed| {
        let mut bubble = Bubble::Continue;
        let mut opened: Option<(Rev, Rc<RevisionList>)> = None;
        let mut should_close = false;
        let mut should_quit = false;

        set_picker.update(|state| {
            let current_list = if state.query == rendered_query {
                Rc::clone(&list_for_keys)
            } else {
                Rc::new(build_list(&pool_for_keys, &state.query))
            };
            let init_ref = initial_for_keys.as_ref();
            if state.searching {
                if pressed == key!(esc) {
                    state.close_search(build_list(&pool_for_keys, ""), scroll);
                    bubble = Bubble::Stop;
                    return;
                }
                if pressed == key!(enter) {
                    let index = state.active_index(init_ref, &current_list);
                    if let Some(rev) = current_list.candidates.get(index).cloned() {
                        opened = Some((rev, Rc::clone(&current_list)));
                    }
                    bubble = Bubble::Stop;
                    return;
                }
                if pressed == key!(down) || pressed == key!(ctrl - n) {
                    state.move_by(1, init_ref, &current_list, scroll);
                    bubble = Bubble::Stop;
                    return;
                }
                if pressed == key!(up) || pressed == key!(ctrl - p) {
                    state.move_by(-1, init_ref, &current_list, scroll);
                    bubble = Bubble::Stop;
                    return;
                }
                if let Some(delta) = page_step(pressed, viewport_lines) {
                    state.move_by(delta, init_ref, &current_list, scroll);
                    bubble = Bubble::Stop;
                    return;
                }
                if pressed == key!(backspace) {
                    let mut next = state.query.clone();
                    if next.pop().is_some() {
                        let next_list = build_list(&pool_for_keys, &next);
                        state.apply_query(
                            next,
                            init_ref,
                            &current_list,
                            next_list,
                            top_line,
                            scroll,
                        );
                    }
                    bubble = Bubble::Stop;
                    return;
                }
                if let Some(ch) = plain_character(pressed) {
                    let mut next = state.query.clone();
                    next.push(ch);
                    let next_list = build_list(&pool_for_keys, &next);
                    state.apply_query(next, init_ref, &current_list, next_list, top_line, scroll);
                    bubble = Bubble::Stop;
                }
                return;
            }

            match pressed {
                k if k == key!('/') => {
                    state.open_search(init_ref, &current_list, top_line);
                    bubble = Bubble::Stop;
                }
                k if k == key!(r) => {
                    state.toggle_scope(init_ref, &current_list);
                    bubble = Bubble::Stop;
                }
                k if k == key!(p) => {
                    let current_scroll = *scroll_pos.current();
                    if let Some(next_scroll) = state.jump_to_parent(
                        init_ref,
                        &current_list,
                        (&graph_for_keys, &commits_for_keys, can_load_more),
                        current_scroll,
                        scroll,
                    ) {
                        *scroll_pos.current() = next_scroll;
                    }
                    bubble = Bubble::Stop;
                }
                k if k == key!(backspace) || k == key!(ctrl - o) => {
                    if let Some(next_scroll) = state.jump_back(&current_list, scroll) {
                        *scroll_pos.current() = next_scroll;
                    }
                    bubble = Bubble::Stop;
                }
                k if k == key!(esc) => {
                    if state.pending_jump.take().is_some() {
                        bubble = Bubble::Stop;
                    } else if !state.query.is_empty() {
                        state.close_search(build_list(&pool_for_keys, ""), scroll);
                        bubble = Bubble::Stop;
                    } else if can_close {
                        should_close = true;
                        bubble = Bubble::Stop;
                    }
                }
                k if keybindings.matches(Action::MoveDown, k) => {
                    state.move_by(1, init_ref, &current_list, scroll);
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::MoveUp, k) => {
                    state.move_by(-1, init_ref, &current_list, scroll);
                    bubble = Bubble::Stop;
                }
                k if page_step(k, viewport_lines).is_some() => {
                    if let Some(delta) = page_step(k, viewport_lines) {
                        state.move_by(delta, init_ref, &current_list, scroll);
                    }
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::Start, k) => {
                    state.jump_to(false, &current_list, scroll);
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::End, k) => {
                    state.jump_to(true, &current_list, scroll);
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::Open, k) => {
                    let index = state.active_index(init_ref, &current_list);
                    if let Some(rev) = current_list.candidates.get(index).cloned() {
                        opened = Some((rev, Rc::clone(&current_list)));
                    }
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::Quit, k) => {
                    if can_close {
                        should_close = true;
                    } else {
                        should_quit = true;
                    }
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::FocusNext, k) => {
                    loom::focus_next();
                    bubble = Bubble::Stop;
                }
                k if keybindings.matches(Action::FocusPrevious, k) => {
                    loom::focus_previous();
                    bubble = Bubble::Stop;
                }
                _ => {}
            }
        });

        if let Some((rev, open_list)) = opened {
            if let (Some(side), Some(set_range)) = (picking, set_revision_range)
                && let Some(next_range) =
                    apply_picked_revision(side, rev, &revision_range_for_keys, &open_list.commits)
            {
                set_range.set(next_range);
            }
            if let Some(set_picking) = set_picking {
                set_picking.set(None);
            }
        }
        if should_close && let Some(set_picking) = set_picking {
            set_picking.set(None);
        }
        if should_quit {
            exit();
        }
        bubble
    });

    let list_for_mouse = Rc::clone(&list);
    let revision_range_for_mouse = ctx.revision_range.clone();
    let initial_for_mouse = initial.clone();
    let list_for_hover = Rc::clone(&list);
    let graph_for_hover = Rc::clone(&graph);
    let commits_for_hover = Rc::clone(commits);
    let pane_width = size.width;
    let list_mouse_listeners = Listeners::new()
        .on_mouse_move(move |mouse| {
            if mouse.button.is_some() {
                return Bubble::Continue;
            }
            let cell = (mouse.at.x, mouse.at.y);
            let item_index = (top_line + u32::from(mouse.local.y)) as usize;
            let lane = hovered_graph_lane(
                mouse.local.x,
                pane_width,
                symbol_set,
                list_for_hover.items.get(item_index),
                &graph_for_hover,
                &commits_for_hover,
            );
            set_picker.update(|state| {
                if state.last_mouse_cell == Some(cell) {
                    return;
                }
                state.last_mouse_cell = Some(cell);
                state.spotlight_owner = SpotlightOwner::MouseHover { item_index, lane };
            });
            Bubble::Continue
        })
        .on_mouse_down(move |mouse| {
            if mouse.button != Some(MouseButton::Left) {
                return Bubble::Continue;
            }
            let cell = (mouse.at.x, mouse.at.y);
            let item_index = (top_line + u32::from(mouse.local.y)) as usize;
            let Some(candidate) = list_for_mouse.candidate_at_item(item_index) else {
                return Bubble::Stop;
            };
            let mut opened: Option<Rev> = None;
            set_picker.update(|state| {
                state.pending_jump = None;
                state.last_mouse_cell = Some(cell);
                state.spotlight_owner = SpotlightOwner::Keyboard;
                let prev = state.active_index(initial_for_mouse.as_ref(), &list_for_mouse);
                if candidate == prev {
                    opened = list_for_mouse.candidates.get(candidate).cloned();
                } else {
                    state.selected = candidate;
                    if state.query.trim().is_empty() {
                        state.browse_anchor = list_for_mouse.candidates.get(candidate).cloned();
                    }
                }
            });
            if let Some(rev) = opened {
                if let (Some(side), Some(set_range)) = (picking, set_revision_range)
                    && let Some(next_range) = apply_picked_revision(
                        side,
                        rev,
                        &revision_range_for_mouse,
                        &list_for_mouse.commits,
                    )
                {
                    set_range.set(next_range);
                }
                if let Some(set_picking) = set_picking {
                    set_picking.set(None);
                }
            }
            Bubble::Stop
        });

    let list_for_scope = Rc::clone(&list);
    let initial_for_scope = initial.clone();
    let pool_for_header = pool;
    let list_for_header = Rc::clone(&list);
    let initial_for_header = initial;
    let header_node = header(
        picker.searching.then_some(picker.query.as_str()),
        (picker.scope, size.width),
        theme,
        move || {
            set_picker.update(|state| {
                if !state.searching {
                    state.toggle_scope(initial_for_scope.as_ref(), &list_for_scope);
                }
            });
        },
        move || {
            set_picker.update(|state| {
                if state.searching {
                    state.close_search(build_list(&pool_for_header, ""), scroll);
                } else {
                    state.open_search(initial_for_header.as_ref(), &list_for_header, top_line);
                }
            });
        },
    );

    let body = if list.candidates.is_empty() {
        let empty_text = if filtering {
            " No revisions match."
        } else if commits_loading {
            " Loading commits…"
        } else {
            " No commits"
        };
        rsx! {
            Column {
                key: 2u32,
                layout: Layout { grow: 1, fill: Some(base), ..Default::default() },
                ..,
                Text {
                    text: Rc::from(empty_text),
                    style: base.fg(theme.tree.count),
                    layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                    ..
                }
            }
        }
    } else {
        rsx! {
            Scroll {
                key: 2u32,
                view,
                handle: Some(scroll),
                horizontal: false,
                vertical: true,
                wheel_step: 3,
                content_height: Some(item_count),
                content_offset: ScrollOffset { x: 0, y: visible_start },
                listeners: list_mouse_listeners,
                layout: Layout { grow: 1, fill: Some(base), ..Default::default() },
                ..,
                Column {
                    layout: Layout { fill: Some(base), ..Default::default() },
                    ..,
                    { entries }
                }
            }
        }
    };

    rsx! {
        Column {
            ref: Some(node_ref),
            focusable: true,
            auto_focus: true,
            listeners: key_listeners,
            layout: Layout { grow: 1, min_width: 8, fill: Some(base), ..Default::default() },
            ..,
            { header_node }
            { body }
        }
    }
}

fn plain_character(pressed: KeyCombination) -> Option<char> {
    let forbidden = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER;
    if pressed.modifiers.intersects(forbidden) {
        return None;
    }
    match pressed.codes {
        OneToThree::One(KeyCode::Char(character)) => Some(character),
        _ => None,
    }
}

fn page_step(pressed: KeyCombination, viewport_lines: u16) -> Option<isize> {
    let full = usize::from(viewport_lines.saturating_sub(1).max(1)) as isize;
    let half = usize::from((viewport_lines / 2).max(1)) as isize;
    if pressed == key!(pagedown) {
        Some(full)
    } else if pressed == key!(pageup) {
        Some(-full)
    } else if pressed == key!(ctrl - d) {
        Some(half)
    } else if pressed == key!(ctrl - u) {
        Some(-half)
    } else {
        None
    }
}

fn projected_scroll_offset(
    current: ScrollOffset,
    line: u32,
    margin: u32,
    scroll: ScrollHandle,
) -> ScrollOffset {
    let metrics = scroll.metrics();
    let height = metrics.viewport_height;
    if height == 0 || metrics.content_height == 0 {
        return current;
    }
    let last_top = metrics.max_y();
    let line = line.min(metrics.content_height.saturating_sub(1));
    let margin = margin.min(height.saturating_sub(1) / 2);
    let mut top = current.y.min(last_top);
    if line < top.saturating_add(margin) {
        top = line.saturating_sub(margin);
    }
    if line.saturating_add(margin) >= top.saturating_add(height) {
        top = line
            .saturating_add(margin)
            .saturating_add(1)
            .saturating_sub(height);
    }
    ScrollOffset {
        x: current.x,
        y: top.min(last_top),
    }
}

fn hovered_graph_lane(
    local_x: u16,
    pane_width: u16,
    symbol_set: SymbolSet,
    item: Option<&ListItem>,
    graph: &CommitGraph,
    commits: &[crate::Commit],
) -> Option<usize> {
    let Some(ListItem::Commit {
        graph_index: Some(graph_idx),
        ..
    }) = item
    else {
        return None;
    };
    if local_x < 1 {
        return None;
    }
    let max_graph_width = max_graph_width_for_pane(pane_width);
    let right = 1u16.saturating_add(max_graph_width);
    if local_x >= right {
        return None;
    }
    let cells = graph.clipped_cells(*graph_idx, commits, pane_width, None, symbol_set);
    let offset = local_x - 1;
    let lane = usize::from(offset / 2);
    let cell = cells.get(lane)?;
    let fade_glyph = match symbol_set {
        SymbolSet::BranchDrawing => "\u{f5d2}",
        SymbolSet::BoxDrawing => "┈",
    };
    if cell.node == fade_glyph {
        return graph.commit_lane(*graph_idx).filter(|&cl| cl >= lane);
    }
    let on_glyph = if offset.is_multiple_of(2) {
        cell.node != " "
    } else {
        cell.link != " " && local_x < right
    };
    on_glyph.then_some(lane)
}
