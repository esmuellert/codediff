//! Revision picker with `/` search filtering, pinned `Working tree`, and
//! scroll/selection restoration on search exit.

mod author;
mod build;
mod capsules;
pub mod commit_graph;
mod entry;
mod header;
mod jump;
mod worktree;
mod worktree_summary;

use std::collections::BTreeSet;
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

use self::author::author_graph_color;
use self::build::{ListItem, PickerPool, RevisionList, build_list};
use self::capsules::deduplicated_refs;
use self::commit_graph::{
    CommitGraph, DEFAULT_MAX_EDGE_SPAN, Spotlight, SpotlightTarget, SymbolSet,
};
use self::entry::{
    ContinuationEntry, ContinuationEntryProps, Entry, EntryProps, RefDrawerEntry,
    RefDrawerEntryProps, hovered_graph_lane, overflow_capsule_hit,
};
use self::header::header;
use self::jump::{JumpHistory, use_pending_jump};
use self::worktree::{WorktreeEntry, WorktreeEntryProps};
use self::worktree_summary::use_worktree_summary;
use super::context::Ui;
use super::revisions::{RevisionSide, apply_picked_revision, initial_for_side};
use crate::keybindings::Action;
use crate::services::VcsService;
use crate::{Commit, CommitScope};

const SCROLLOFF: u32 = 3;
const PREFETCH_MARGIN: usize = 100;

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

fn resolve_pinned_spotlight(
    pinned: Option<&(CommitHash, Option<usize>)>,
    commits: &[Commit],
) -> Option<SpotlightTarget> {
    let (hash, lane) = pinned?;
    let commit_index = commits.iter().position(|c| &c.hash == hash)?;
    Some(SpotlightTarget {
        commit_index,
        lane: *lane,
    })
}

fn hovered_graph_target(
    local_x: u16,
    pane_width: u16,
    symbol_set: SymbolSet,
    item: Option<&ListItem>,
    graph: &CommitGraph,
    commits: &[Commit],
) -> Option<SpotlightTarget> {
    let commit_index = match item? {
        ListItem::Commit {
            graph_index: Some(idx),
            ..
        }
        | ListItem::RefDrawer {
            graph_index: Some(idx),
            ..
        } => *idx,
        _ => return None,
    };
    let lane = hovered_graph_lane(local_x, pane_width, symbol_set, Some(item?), graph, commits)?;
    Some(SpotlightTarget {
        commit_index,
        lane: Some(lane),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PickerState {
    scope: CommitScope,
    searching: bool,
    query: String,
    selected: usize,
    browse_anchor: Option<Rev>,
    saved_browse: Option<SavedBrowse>,
    jump: JumpHistory,
    hovered_graph: Option<SpotlightTarget>,
    pinned_spotlight: Option<(CommitHash, Option<usize>)>,
    last_mouse_cell: Option<(u16, u16)>,
    expanded_refs: BTreeSet<CommitHash>,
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
        self.jump.clear();
        self.hovered_graph = None;
        self.pinned_spotlight = None;
        self.expanded_refs.clear();
        self.selected = 0;
        self.scope = toggle_commit_scope(self.scope);
    }

    fn open_search(&mut self, initial: Option<&Rev>, current_list: &RevisionList, top_line: u32) {
        self.jump.cancel_pending();
        self.hovered_graph = None;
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
        self.jump.cancel_pending();
        self.hovered_graph = None;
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
        self.jump.cancel_pending();
        self.hovered_graph = None;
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
        self.jump.cancel_pending();
        self.hovered_graph = None;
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
        graph: &CommitGraph,
        can_load_more: bool,
        current_scroll: ScrollOffset,
        scroll: ScrollHandle,
    ) -> Option<ScrollOffset> {
        self.hovered_graph = None;
        if !self.query.trim().is_empty() {
            return None;
        }
        let current = self.active_index(initial, current_list);
        let (target_candidate, target_rev, next_scroll) = self.jump.jump_to_parent(
            current_list.candidates.get(current),
            current_list,
            graph,
            can_load_more,
            current_scroll,
            scroll,
        )?;
        self.selected = target_candidate;
        self.browse_anchor = Some(target_rev);
        next_scroll
    }

    fn jump_back(
        &mut self,
        current_list: &RevisionList,
        scroll: ScrollHandle,
    ) -> Option<ScrollOffset> {
        self.hovered_graph = None;
        let (candidate, rev, scroll_offset) = self.jump.jump_back(current_list, scroll)?;
        if let Some(candidate) = candidate {
            self.selected = candidate;
        }
        self.browse_anchor = Some(rev);
        Some(scroll_offset)
    }

    fn toggle_pinned_spotlight(
        &mut self,
        target: SpotlightTarget,
        commit_hash: &CommitHash,
        graph: &CommitGraph,
        commits: &[Commit],
    ) {
        let same_spotlight = resolve_pinned_spotlight(self.pinned_spotlight.as_ref(), commits)
            .is_some_and(|prev| graph.spotlight(commits, prev) == graph.spotlight(commits, target));
        if same_spotlight {
            self.pinned_spotlight = None;
        } else {
            self.pinned_spotlight = Some((commit_hash.clone(), target.lane));
        }
        self.hovered_graph = None;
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
        CommitGraph::with_author_colors(&commits_for_graph, max_edge_span, author_graph_color)
    });

    let pool_for_list = Rc::clone(&pool);
    let query_for_list = picker.query.clone();
    let expanded_for_list = picker.expanded_refs.clone();
    let pane_width_for_list = size.width;
    let list = use_memo(
        scope,
        (
            (*pool).clone(),
            picker.query.clone(),
            picker.expanded_refs.clone(),
            pane_width_for_list,
        ),
        move || {
            build_list(
                &pool_for_list,
                &query_for_list,
                &expanded_for_list,
                pane_width_for_list,
            )
        },
    );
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

    let spotlight_target = if filtering || picker.searching {
        None
    } else {
        picker
            .hovered_graph
            .or_else(|| resolve_pinned_spotlight(picker.pinned_spotlight.as_ref(), commits))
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
    let show_loading_entry = !filtering && commits_loading && !list.items.is_empty();
    let item_count =
        (list.items.len() + usize::from(has_continuation) + usize::from(show_loading_entry)) as u32;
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

    use_pending_jump(scope, &picker, &list, load_more, scroll, set_picker);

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
                            graph
                                .clipped_cells(*index, commits, size.width, &spotlight, symbol_set),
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
                ListItem::RefDrawer {
                    commit_index: _,
                    graph_index,
                    pills,
                } => {
                    let (cells, dimmed) = match graph_index {
                        Some(index) => (
                            graph.pass_through_cells(*index, size.width, &spotlight, symbol_set),
                            !spotlight.contains_commit(*index),
                        ),
                        None => (Rc::from([]), false),
                    };
                    rsx! {
                        RefDrawerEntry {
                            key: line,
                            cells,
                            pills: Rc::clone(pills),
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
                cells: graph.continuation_cells(commits.len(), &spotlight, symbol_set),
            }
        });
    }
    let loading_line = list.items.len() + usize::from(has_continuation);
    if show_loading_entry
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
    let pane_width_for_keys = size.width;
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
                Rc::new(build_list(
                    &pool_for_keys,
                    &state.query,
                    &state.expanded_refs,
                    pane_width_for_keys,
                ))
            };
            let init_ref = initial_for_keys.as_ref();
            if state.searching {
                if pressed == key!(esc) {
                    state.close_search(
                        build_list(
                            &pool_for_keys,
                            "",
                            &state.expanded_refs,
                            pane_width_for_keys,
                        ),
                        scroll,
                    );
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
                        let next_list = build_list(
                            &pool_for_keys,
                            &next,
                            &state.expanded_refs,
                            pane_width_for_keys,
                        );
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
                    let next_list = build_list(
                        &pool_for_keys,
                        &next,
                        &state.expanded_refs,
                        pane_width_for_keys,
                    );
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
                k if keybindings.matches(Action::Stage, k) => {
                    let index = state.active_index(init_ref, &current_list);
                    if let Some(Rev::Commit(hash)) = current_list.candidates.get(index)
                        && let Some(commit_index) =
                            commits_for_keys.iter().position(|c| &c.hash == hash)
                    {
                        state.toggle_pinned_spotlight(
                            SpotlightTarget {
                                commit_index,
                                lane: None,
                            },
                            hash,
                            &graph_for_keys,
                            &commits_for_keys,
                        );
                    }
                    bubble = Bubble::Stop;
                }
                k if k == key!(t) => {
                    let index = state.active_index(init_ref, &current_list);
                    if let Some(Rev::Commit(hash)) = current_list.candidates.get(index)
                        && let Some(commit) = current_list.commits.iter().find(|c| &c.hash == hash)
                    {
                        if state.expanded_refs.contains(hash) {
                            state.expanded_refs.remove(hash);
                        } else if deduplicated_refs(commit).len() > 1 {
                            state.expanded_refs.insert(hash.clone());
                        }
                    }
                    bubble = Bubble::Stop;
                }
                k if k == key!(p) => {
                    let current_scroll = *scroll_pos.current();
                    if let Some(next_scroll) = state.jump_to_parent(
                        init_ref,
                        &current_list,
                        &graph_for_keys,
                        can_load_more,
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
                    if state.jump.cancel_pending() {
                        bubble = Bubble::Stop;
                    } else if !state.query.is_empty() {
                        state.close_search(
                            build_list(
                                &pool_for_keys,
                                "",
                                &state.expanded_refs,
                                pane_width_for_keys,
                            ),
                            scroll,
                        );
                        bubble = Bubble::Stop;
                    } else if !state.expanded_refs.is_empty() {
                        state.expanded_refs.clear();
                        bubble = Bubble::Stop;
                    } else if state.pinned_spotlight.is_some() || state.hovered_graph.is_some() {
                        state.pinned_spotlight = None;
                        state.hovered_graph = None;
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
    let graph_for_mouse = Rc::clone(&graph);
    let commits_for_mouse = Rc::clone(commits);
    let spotlight_for_mouse = Rc::clone(&spotlight);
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
            let next_hover = hovered_graph_target(
                mouse.local.x,
                pane_width,
                symbol_set,
                list_for_hover.items.get(item_index),
                &graph_for_hover,
                &commits_for_hover,
            );
            set_picker.update(|state| {
                if state.last_mouse_cell == Some(cell)
                    || (state.hovered_graph.is_none() && next_hover.is_none())
                {
                    return;
                }
                state.last_mouse_cell = Some(cell);
                state.hovered_graph = next_hover;
            });
            Bubble::Continue
        })
        .on_mouse_down(move |mouse| {
            if mouse.button != Some(MouseButton::Left) {
                return Bubble::Continue;
            }
            let cell = (mouse.at.x, mouse.at.y);
            let item_index = (top_line + u32::from(mouse.local.y)) as usize;
            let item = list_for_mouse.items.get(item_index);
            if let Some(target) = hovered_graph_target(
                mouse.local.x,
                pane_width,
                symbol_set,
                item,
                &graph_for_mouse,
                &commits_for_mouse,
            ) && let Some(commit_hash) = commits_for_mouse
                .get(target.commit_index)
                .map(|c| c.hash.clone())
            {
                let candidate = match item {
                    Some(ListItem::Commit {
                        candidate_index, ..
                    }) => Some(*candidate_index),
                    _ => None,
                };
                set_picker.update(|state| {
                    state.jump.cancel_pending();
                    state.last_mouse_cell = Some(cell);
                    if let Some(candidate) = candidate {
                        state.selected = candidate;
                        if state.query.trim().is_empty() {
                            state.browse_anchor = list_for_mouse.candidates.get(candidate).cloned();
                        }
                    }
                    state.toggle_pinned_spotlight(
                        target,
                        &commit_hash,
                        &graph_for_mouse,
                        &commits_for_mouse,
                    );
                });
                return Bubble::Stop;
            }
            match item {
                Some(ListItem::RefDrawer { commit_index, .. }) => {
                    let hash = list_for_mouse.commits[*commit_index].hash.clone();
                    set_picker.update(|state| {
                        state.last_mouse_cell = Some(cell);
                        state.expanded_refs.remove(&hash);
                    });
                    return Bubble::Stop;
                }
                Some(ListItem::Commit {
                    commit_index,
                    graph_index,
                    ..
                }) => {
                    let commit = &list_for_mouse.commits[*commit_index];
                    let cells = match graph_index {
                        Some(index) => graph_for_mouse.clipped_cells(
                            *index,
                            &commits_for_mouse,
                            pane_width,
                            &spotlight_for_mouse,
                            symbol_set,
                        ),
                        None => Rc::from([]),
                    };
                    if overflow_capsule_hit(mouse.local.x, pane_width, commit, &cells) {
                        let hash = commit.hash.clone();
                        set_picker.update(|state| {
                            state.last_mouse_cell = Some(cell);
                            if !state.expanded_refs.remove(&hash) {
                                state.expanded_refs.insert(hash);
                            }
                        });
                        return Bubble::Stop;
                    }
                }
                _ => {}
            }
            let Some(candidate) = list_for_mouse.candidate_at_item(item_index) else {
                return Bubble::Stop;
            };
            let mut opened: Option<Rev> = None;
            set_picker.update(|state| {
                state.jump.cancel_pending();
                state.last_mouse_cell = Some(cell);
                state.hovered_graph = None;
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
                    state.close_search(
                        build_list(&pool_for_header, "", &state.expanded_refs, pane_width),
                        scroll,
                    );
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
