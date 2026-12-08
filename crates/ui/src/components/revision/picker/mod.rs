//! Revision picker with `/` search filtering, pinned `Working tree`, and
//! scroll/selection restoration on search exit.

mod build;
mod commit_entry;
pub mod commit_graph;
mod header;
mod navigation;
mod rank;
mod worktree;

use std::collections::BTreeSet;
use std::rc::Rc;

use file_types::{CommitHash, Rev};
use loom::{
    Basis, Column, ColumnProps, Divider, DividerProps, Layout, Node as LoomNode, Scope, Scroll,
    ScrollHandle, ScrollOffset, ScrollProps, SetState, Text, TextProps, component, rsx,
    use_context, use_effect, use_layout_effect, use_measure, use_memo, use_ref, use_scroll,
    use_state,
};

use self::build::{ListItem, PickerPool, RevisionList, build_list};
use self::commit_entry::{
    CommitEntry, CommitEntryProps, author_graph_color, graph_color_to_ratatui,
};
use self::commit_graph::{
    CommitGraph, DEFAULT_MAX_EDGE_SPAN, GraphTail, GraphTailProps, JumpFetchAction, JumpHistory,
    Spotlight, SpotlightSelection, SymbolSet,
};
use self::header::{PickerHeader, PickerHeaderProps};
use self::navigation::{PickerViewport, picker_listeners};
use self::worktree::{WorktreeEntry, WorktreeEntryProps, use_worktree_summary};
use crate::CommitScope;
use crate::components::context::Ui;
use crate::components::revision::PickerTarget;
use crate::services::{CommitSearchService, SEARCH_BATCH_SIZE, VcsService};

const SCROLLOFF: u32 = 3;
const PREFETCH_MARGIN: usize = 100;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SearchMode {
    #[default]
    Closed,
    Editing,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SavedBrowse {
    selected: usize,
    scroll_offset: ScrollOffset,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PickerState {
    scope: CommitScope,
    mode: SearchMode,
    query: String,
    selected: usize,
    browse_anchor: Option<Rev>,
    search_anchor: Option<Rev>,
    saved_browse: Option<SavedBrowse>,
    jump: JumpHistory,
    spotlight: SpotlightSelection,
    expanded_refs: BTreeSet<CommitHash>,
}

impl PickerState {
    fn is_filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn set_selected(&mut self, candidate: usize, rev: Option<Rev>) {
        self.selected = candidate;
        if self.is_filtering() {
            self.search_anchor = rev;
        } else {
            self.browse_anchor = rev;
        }
    }

    fn active_index(&self, initial: Option<&Rev>, current_list: &RevisionList) -> usize {
        let target = if self.is_filtering() {
            self.search_anchor.as_ref()
        } else {
            self.browse_anchor.as_ref().or(initial)
        };
        if let Some(target) = target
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
        self.spotlight.clear();
        self.expanded_refs.clear();
        self.selected = 0;
        self.scope = match self.scope {
            CommitScope::Smart => CommitScope::All,
            CommitScope::All => CommitScope::Smart,
        };
    }

    fn open_search(&mut self, initial: Option<&Rev>, current_list: &RevisionList, top_line: u32) {
        self.jump.cancel_pending();
        self.spotlight.clear_hover();
        if self.mode == SearchMode::Closed {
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
        }
        self.mode = SearchMode::Editing;
    }

    fn close_search(&mut self, browse_list: RevisionList, scroll: ScrollHandle) {
        self.jump.cancel_pending();
        self.spotlight.clear_hover();
        let restored = if let Some(saved) = self.saved_browse.take() {
            scroll.scroll_to(saved.scroll_offset);
            clamp_index(saved.selected, browse_list.candidates.len())
        } else {
            clamp_index(self.selected, browse_list.candidates.len())
        };
        self.mode = SearchMode::Closed;
        self.query.clear();
        self.search_anchor = None;
        self.set_selected(restored, browse_list.candidates.get(restored).cloned());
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
        let was_filtering = self.is_filtering();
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

        self.query = next_query;
        self.search_anchor = None;
        self.set_selected(
            next_selected,
            next_list.candidates.get(next_selected).cloned(),
        );
    }

    fn move_to(
        &mut self,
        next: usize,
        current_list: &RevisionList,
        scroll: ScrollHandle,
        scrolloff: u32,
    ) {
        self.jump.cancel_pending();
        self.spotlight.clear_hover();
        if current_list.candidates.is_empty() {
            return;
        }
        if let Some(item_y) = current_list.item_for_candidate(next) {
            scroll.keep_y_visible(item_y, scrolloff);
        }
        self.set_selected(next, current_list.candidates.get(next).cloned());
    }

    fn move_by(
        &mut self,
        delta: isize,
        initial: Option<&Rev>,
        current_list: &RevisionList,
        scroll: ScrollHandle,
    ) {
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
        self.move_to(next, current_list, scroll, SCROLLOFF);
    }

    fn jump_to(&mut self, to_end: bool, current_list: &RevisionList, scroll: ScrollHandle) {
        let total = current_list.candidates.len();
        if total == 0 {
            return;
        }
        self.move_to(if to_end { total - 1 } else { 0 }, current_list, scroll, 0);
    }
}

fn clamp_index(index: usize, len: usize) -> usize {
    if len == 0 { 0 } else { index.min(len - 1) }
}

#[component]
pub fn RevisionPicker(scope: &mut Scope, on_highlight: Option<SetState<Option<Rev>>>) -> LoomNode {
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
    let search = CommitSearchService::use_search(
        scope,
        ctx.commit_search.as_ref(),
        ctx.vcs.as_ref(),
        ctx.watcher.as_ref(),
        &picker.query,
    );
    let show_worktree = matches!(ctx.picking, None | Some(PickerTarget::To));
    let loaded_summary =
        use_worktree_summary(scope, show_worktree, ctx.vcs.as_ref(), ctx.watcher.as_ref());
    let worktree_summary: Option<Rc<str>> =
        show_worktree.then(|| loaded_summary.unwrap_or_else(|| Rc::from("")));

    let (node_ref, size) = use_measure(scope);
    let max_edge_span = usize::from(size.height).max(DEFAULT_MAX_EDGE_SPAN);
    let commits_for_graph = Rc::clone(commits);
    let graph = use_memo(scope, (Rc::clone(commits), max_edge_span), move || {
        CommitGraph::with_author_colors(&commits_for_graph, max_edge_span, author_graph_color)
    });

    let search_commits = Rc::clone(&search.commits);
    let pool = Rc::new(PickerPool {
        browse: Rc::clone(commits),
        refs,
        searched: search.commits,
        searched_query: search.matched_query,
        worktree_summary: worktree_summary.clone(),
        graph: Rc::clone(&graph),
        symbol_set,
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
        .and_then(|side| side.initial(&ctx.revision_range, &list.commits));

    let filtering = picker.is_filtering();
    let target = if filtering {
        picker.search_anchor.as_ref()
    } else {
        picker.browse_anchor.as_ref().or(initial.as_ref())
    };
    let anchor_index = target.and_then(|rev| list.candidates.iter().position(|c| c == rev));
    let active_selected =
        anchor_index.unwrap_or_else(|| clamp_index(picker.selected, list.candidates.len()));

    let spotlight_target = (!filtering && picker.mode == SearchMode::Closed)
        .then(|| picker.spotlight.active_target(commits))
        .flatten();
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
    let show_loading_entry = !list.items.is_empty()
        && ((!filtering && commits_loading) || (filtering && search.loading_more));
    let item_count = list.total_lines + u32::from(has_continuation) + u32::from(show_loading_entry);
    use_layout_effect(scope, (), move || {
        if let Some(handle) = *node_ref.current() {
            handle.focus();
        }
    });
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let header_lines: u16 = if picker.mode != SearchMode::Closed {
        2
    } else {
        1
    };
    let viewport_lines = size.height.saturating_sub(header_lines);
    let top_line = view.clamped_offset().y;
    let visible_start = top_line.min(item_count.saturating_sub(1));
    let visible_count = u32::from(size.height).saturating_add(4);

    let highlighted = list.candidates.get(active_selected).cloned();
    let on_highlight_cb = *on_highlight;
    use_layout_effect(scope, highlighted.clone(), move || {
        if let Some(set) = on_highlight_cb {
            set.update(|cur| {
                if *cur != highlighted {
                    *cur = highlighted;
                }
            });
        }
    });

    let selected_item = list.item_for_candidate(active_selected).unwrap_or(0) as usize;
    let viewport_bottom = (top_line + u32::from(viewport_lines)) as usize;
    let reach = selected_item.max(viewport_bottom);
    let (active_load_more, loaded_count, min_batch) = if filtering {
        (search.load_more, search_commits.len(), SEARCH_BATCH_SIZE)
    } else {
        (
            load_more.clone(),
            commits.len(),
            VcsService::COMMIT_BATCH_SIZE,
        )
    };
    let should_prefetch = active_load_more.is_some()
        && loaded_count >= min_batch
        && reach >= loaded_count.saturating_sub(PREFETCH_MARGIN);
    use_effect(
        scope,
        (filtering, should_prefetch, loaded_count),
        move || {
            if let (true, Some(load_more)) = (should_prefetch, active_load_more) {
                load_more();
            }
        },
    );

    let has_commits = !commits.is_empty();
    let first_hash = commits.first().map(|commit| commit.hash.clone());
    let last_scope_key = use_ref(scope, || (picker.scope, None::<CommitHash>));
    let scope_changed = last_scope_key.current().0 != picker.scope;
    let scope_list_settled = last_scope_key.current().1 != first_hash;
    let anchor_shifted = if filtering {
        picker.search_anchor.is_some() && anchor_index.is_some_and(|index| index != picker.selected)
    } else {
        picker.browse_anchor.is_some() && anchor_index.is_some_and(|index| index != picker.selected)
    };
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
                    state.selected = active_selected;
                });
            }
            if has_commits && size.height > 0 && item_count > 0 {
                let first_scroll = !initial_scrolled;
                if (first_scroll || needs_scope_keep_visible)
                    && let Some(item_y) = list_for_initial.item_for_candidate(active_selected)
                {
                    scroll.keep_y_visible(item_y, SCROLLOFF);
                }
                if first_scroll {
                    set_initial_scrolled.set(true);
                }
            }
        },
    );

    let summary_text = worktree_summary.unwrap_or_else(|| Rc::from(""));
    let visible_end = visible_start.saturating_add(visible_count);
    let first_item_idx = list
        .item_at_line(visible_start)
        .map_or(list.items.len(), |(idx, _)| idx);
    let content_offset_y = list
        .items
        .get(first_item_idx)
        .map_or(list.total_lines, ListItem::line_y)
        .min(visible_start);

    let mut entries: Vec<LoomNode> = list
        .items
        .iter()
        .skip(first_item_idx)
        .take_while(|item| item.line_y() < visible_end)
        .map(|item| {
            let line = item.line_y();
            match item {
                ListItem::Worktree {
                    candidate_index, ..
                } => rsx! {
                    WorktreeEntry {
                        key: line,
                        summary: Rc::clone(&summary_text),
                        filtering,
                        selected: *candidate_index == active_selected,
                    }
                },
                ListItem::Separator { .. } => rsx! {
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
                    expanded_rows,
                    ..
                } => {
                    let (cells, pass_through_cells, dimmed) = match graph_index {
                        Some(index) => (
                            graph
                                .clipped_cells(*index, commits, size.width, &spotlight, symbol_set),
                            if expanded_rows.is_empty() {
                                Rc::from([])
                            } else {
                                graph.pass_through_cells(*index, size.width, &spotlight, symbol_set)
                            },
                            !spotlight.contains_commit(*index),
                        ),
                        None => (Rc::from([]), Rc::from([]), false),
                    };
                    rsx! {
                        CommitEntry {
                            key: line,
                            commit: list.commits[*commit_index].clone(),
                            cells,
                            pass_through_cells,
                            expanded_rows: Rc::clone(expanded_rows),
                            selected: *candidate_index == active_selected,
                            dimmed,
                            column_widths: list.column_widths,
                        }
                    }
                }
            }
        })
        .collect();
    if has_continuation && list.total_lines >= content_offset_y && list.total_lines < visible_end {
        entries.push(rsx! {
            GraphTail {
                key: list.total_lines,
                cells: graph.continuation_cells(commits.len(), &spotlight, symbol_set),
                color_of: graph_color_to_ratatui,
            }
        });
    }
    let loading_line = list.total_lines + u32::from(has_continuation);
    if show_loading_entry && loading_line >= content_offset_y && loading_line < visible_end {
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

    let pending_jump = picker.jump.pending.clone();
    let commits_len = list.commits.len();
    let list_for_pending = Rc::clone(&list);
    use_layout_effect(
        scope,
        (pending_jump.clone(), commits_len, filtering),
        move || {
            if pending_jump.is_none() {
                return;
            }
            if filtering {
                set_picker.update(|state| {
                    state.jump.cancel_pending();
                });
                return;
            }
            set_picker.update(|state| {
                if let Some((candidate, target_rev)) =
                    state.jump.resolve_pending(&list_for_pending.candidates)
                {
                    if let Some(item_y) = list_for_pending.item_for_candidate(candidate) {
                        scroll.keep_y_visible(item_y, SCROLLOFF);
                    }
                    state.set_selected(candidate, Some(target_rev));
                }
            });
        },
    );

    let jump_for_fetch = picker.jump.clone();
    let list_for_fetch = Rc::clone(&list);
    let can_load_more = load_more.is_some();
    let load_more_for_fetch = load_more;
    use_effect(
        scope,
        (
            jump_for_fetch.pending.clone(),
            commits_len,
            can_load_more,
            filtering,
        ),
        move || {
            if filtering {
                return;
            }
            let Some(pending) = jump_for_fetch.pending.as_ref() else {
                return;
            };
            match jump_for_fetch.plan_pending_fetch(
                &list_for_fetch.candidates,
                commits_len,
                can_load_more,
            ) {
                JumpFetchAction::None => {}
                JumpFetchAction::Cancel => {
                    set_picker.update(|state| {
                        state.jump.cancel_pending();
                    });
                }
                JumpFetchAction::LoadMore => {
                    if let Some(load_more) = load_more_for_fetch {
                        let target = pending.target.clone();
                        set_picker.update(|state| {
                            state.jump.mark_batch_requested(&target, commits_len);
                        });
                        load_more();
                    }
                }
            }
        },
    );

    let (key_listeners, list_mouse_listeners) = picker_listeners(
        &ctx,
        &picker,
        set_picker,
        Rc::clone(&pool),
        Rc::clone(&list),
        Rc::clone(&graph),
        PickerViewport {
            width: size.width,
            height: viewport_lines,
            top_line,
            can_load_more,
            scroll,
        },
    );

    let list_for_scope = Rc::clone(&list);
    let initial_for_scope = initial.clone();
    let on_toggle_scope: Rc<dyn Fn()> = Rc::new(move || {
        set_picker.update(|state| {
            if state.mode == SearchMode::Closed {
                state.toggle_scope(initial_for_scope.as_ref(), &list_for_scope);
            }
        });
    });
    let pool_for_header = pool;
    let list_for_header = Rc::clone(&list);
    let initial_for_header = initial;
    let on_toggle_search: Rc<dyn Fn()> = Rc::new(move || {
        set_picker.update(|state| {
            if state.mode != SearchMode::Closed {
                state.close_search(
                    build_list(&pool_for_header, "", &state.expanded_refs, size.width),
                    scroll,
                );
            } else {
                state.open_search(initial_for_header.as_ref(), &list_for_header, top_line);
            }
        });
    });
    let on_focus_search: Rc<dyn Fn()> = Rc::new(move || {
        set_picker.update(|state| {
            if state.mode != SearchMode::Closed {
                state.mode = SearchMode::Editing;
            }
        });
    });

    let body = if list.candidates.is_empty() {
        let empty_text = if filtering {
            if search.searching {
                " Searching revisions…"
            } else {
                " No revisions match."
            }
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
                content_offset: ScrollOffset { x: 0, y: content_offset_y },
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
            PickerHeader {
                key: 0u32,
                mode: picker.mode,
                query: Rc::from(picker.query.as_str()),
                searching: search.searching,
                commit_scope: picker.scope,
                pane_width: size.width,
                on_toggle_scope,
                on_toggle_search,
                on_focus_search,
            }
            { body }
        }
    }
}
