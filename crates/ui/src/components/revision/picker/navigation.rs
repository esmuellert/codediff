//! Keyboard, mouse, and parent-jump navigation for [`super::RevisionPicker`].

use std::rc::Rc;

use crokey::crossterm::event::MouseButton;
use crokey::key;
use file_types::{CommitHash, Rev};
use loom::{
    Bubble, Listeners, Scope, ScrollHandle, ScrollOffset, SetState, use_context, use_effect,
    use_layout_effect,
};

use super::build::{ListItem, PickerPool, RevisionList, build_list};
use crate::components::context::{Context, Ui};
use crate::components::search_bar::{TextInput, apply_paste, apply_text_input};
use ratatui::layout::Rect;

use super::commit_entry::{EntryCapsules, EntryColumns};
use super::commit_graph::{CommitGraph, Spotlight, SpotlightTarget, SymbolSet, graph_end_x};
use super::{PickerState, SCROLLOFF, SearchMode};
use crate::Commit;
use crate::keybindings::{Action, VerticalStep};

const MAX_PENDING_JUMP_BATCHES: usize = 10;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JumpFetchAction {
    None,
    LoadMore,
    Cancel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct JumpHistory {
    stack: Vec<JumpEntry>,
    pending: Option<PendingJump>,
}

impl JumpHistory {
    pub(super) fn clear(&mut self) {
        self.stack.clear();
        self.pending = None;
    }

    pub(super) fn cancel_pending(&mut self) -> bool {
        self.pending.take().is_some()
    }

    fn jump_to_parent(
        &mut self,
        current_rev: Option<&Rev>,
        current_list: &RevisionList,
        graph: &CommitGraph,
        can_load_more: bool,
        current_scroll: ScrollOffset,
        scroll: ScrollHandle,
    ) -> Option<(usize, Rev)> {
        self.pending = None;
        let current_rev = current_rev?.clone();
        let Rev::Commit(ref current_hash) = current_rev else {
            return None;
        };
        let commits = &current_list.commits;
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
            self.stack.push(JumpEntry {
                rev: current_rev,
                scroll_offset: current_scroll,
            });
            if let Some(item_y) = current_list.item_for_candidate(target_candidate) {
                scroll.keep_y_visible(item_y, SCROLLOFF);
            }
            return Some((target_candidate, target_rev));
        }

        if can_load_more {
            self.stack.push(JumpEntry {
                rev: current_rev,
                scroll_offset: current_scroll,
            });
            self.pending = Some(PendingJump {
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
    ) -> Option<(Option<usize>, Rev)> {
        self.pending = None;
        let entry = self.stack.pop()?;
        let candidate = current_list
            .candidates
            .iter()
            .position(|rev| *rev == entry.rev);
        scroll.scroll_to(entry.scroll_offset);
        Some((candidate, entry.rev))
    }

    fn resolve_pending(
        &mut self,
        list: &RevisionList,
        scroll: ScrollHandle,
    ) -> Option<(usize, Rev)> {
        let pending = self.pending.as_ref()?;
        let target_rev = Rev::Commit(pending.target.clone());
        let candidate = list.candidates.iter().position(|rev| *rev == target_rev)?;
        if let Some(item_y) = list.item_for_candidate(candidate) {
            scroll.keep_y_visible(item_y, SCROLLOFF);
        }
        self.pending = None;
        Some((candidate, target_rev))
    }

    fn plan_pending_fetch(
        &self,
        list: &RevisionList,
        commits_len: usize,
        can_load_more: bool,
    ) -> JumpFetchAction {
        let Some(pending) = self.pending.as_ref() else {
            return JumpFetchAction::None;
        };
        if list
            .candidates
            .contains(&Rev::Commit(pending.target.clone()))
        {
            return JumpFetchAction::None;
        }
        if pending.batches_used >= MAX_PENDING_JUMP_BATCHES {
            JumpFetchAction::Cancel
        } else if pending.loaded_len != commits_len {
            if can_load_more {
                JumpFetchAction::LoadMore
            } else {
                JumpFetchAction::Cancel
            }
        } else {
            JumpFetchAction::None
        }
    }

    fn mark_batch_requested(&mut self, target: &CommitHash, commits_len: usize) {
        if let Some(active) = self.pending.as_mut()
            && active.target == *target
            && active.loaded_len != commits_len
        {
            active.loaded_len = commits_len;
            active.batches_used += 1;
        }
    }
}

fn hovered_graph_target(
    local_x: u16,
    pane_width: u16,
    symbol_set: SymbolSet,
    item: Option<&ListItem>,
    row_in_item: u16,
    graph: &CommitGraph,
    commits: &[Commit],
) -> Option<SpotlightTarget> {
    let Some(ListItem::Commit {
        graph_index: Some(commit_index),
        ..
    }) = item
    else {
        return None;
    };
    let lane = graph.lane_at_x(
        *commit_index,
        commits,
        pane_width,
        symbol_set,
        row_in_item > 0,
        local_x,
    )?;
    Some(SpotlightTarget {
        commit_index: *commit_index,
        lane: Some(lane),
    })
}

pub(super) struct PickerViewport {
    pub(super) width: u16,
    pub(super) height: u16,
    pub(super) top_line: u32,
    pub(super) load_more: Option<Rc<dyn Fn()>>,
    pub(super) scroll: ScrollHandle,
}

fn confirm_revision(rev: Rev, commits: &[Commit], ctx: &Context) {
    if let (Some(side), Some(set_range)) = (ctx.picking, ctx.set_revision_range)
        && let Some(next_range) = side.apply(rev, &ctx.revision_range, commits)
    {
        set_range.set(next_range);
    }
    if let Some(set_picking) = ctx.set_picking {
        set_picking.set(None);
    }
}

pub(super) fn use_picker_navigation(
    scope: &mut Scope,
    picker: &PickerState,
    set_picker: SetState<PickerState>,
    pool: Rc<PickerPool>,
    list: Rc<RevisionList>,
    graph: Rc<CommitGraph>,
    viewport: PickerViewport,
) -> (Listeners, Listeners) {
    let scroll = viewport.scroll;
    let load_more = viewport.load_more;
    let filtering = !picker.query.trim().is_empty();
    let commits_len = list.commits.len();
    let pending_jump = picker.jump.pending.clone();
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
                    state.jump.resolve_pending(&list_for_pending, scroll)
                {
                    state.selected = candidate;
                    state.browse_anchor = Some(target_rev);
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
            match jump_for_fetch.plan_pending_fetch(&list_for_fetch, commits_len, can_load_more) {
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

    let ui = use_context::<Ui>(scope).clone();
    let keybindings = Rc::clone(&ui.keybindings);
    let symbol_set = if ui.branch_drawing {
        SymbolSet::BranchDrawing
    } else {
        SymbolSet::BoxDrawing
    };
    let initial = ui
        .picking
        .and_then(|side| side.initial(&ui.revision_range, &list.commits));
    let can_close = ui.picking.is_some() && ui.set_picking.is_some();

    let rendered_query = picker.query.clone();
    let rendered_query_for_paste = picker.query.clone();
    let pool_for_keys = Rc::clone(&pool);
    let pool_for_paste = Rc::clone(&pool);
    let list_for_keys = Rc::clone(&list);
    let list_for_paste = Rc::clone(&list);
    let graph_for_keys = Rc::clone(&graph);
    let initial_for_keys = initial.clone();
    let initial_for_paste = initial.clone();
    let ui_for_keys = ui.clone();
    let pane_width = viewport.width;
    let viewport_height = viewport.height;
    let top_line = viewport.top_line;
    let last_scroll = ScrollOffset { x: 0, y: top_line };

    let key_listeners = Listeners::new()
        .on_key(move |pressed| {
            let mut bubble = Bubble::Continue;
            let mut opened: Option<(Rev, Rc<RevisionList>)> = None;
            let mut should_close = false;

            set_picker.update(|state| {
                let current_list = if state.query == rendered_query {
                    Rc::clone(&list_for_keys)
                } else {
                    Rc::new(build_list(
                        &pool_for_keys,
                        &state.query,
                        &state.expanded_refs,
                        pane_width,
                    ))
                };
                let init_ref = initial_for_keys.as_ref();
                if state.mode == SearchMode::Editing {
                    if pressed == key!(esc) {
                        state.close_search(
                            build_list(&pool_for_keys, "", &state.expanded_refs, pane_width),
                            scroll,
                        );
                        bubble = Bubble::Stop;
                        return;
                    }
                    if pressed == key!(enter) {
                        if state.query.trim().is_empty() {
                            state.close_search(
                                build_list(&pool_for_keys, "", &state.expanded_refs, pane_width),
                                scroll,
                            );
                        } else {
                            state.mode = SearchMode::Locked;
                        }
                        bubble = Bubble::Stop;
                        return;
                    }
                    if pressed == key!(down) {
                        state.move_by(1, init_ref, &current_list, scroll);
                        bubble = Bubble::Stop;
                        return;
                    }
                    if pressed == key!(up) {
                        state.move_by(-1, init_ref, &current_list, scroll);
                        bubble = Bubble::Stop;
                        return;
                    }
                    match apply_text_input(&state.query, pressed) {
                        TextInput::Changed(next) => {
                            let next_list =
                                build_list(&pool_for_keys, &next, &state.expanded_refs, pane_width);
                            state.apply_query(
                                next,
                                init_ref,
                                &current_list,
                                next_list,
                                top_line,
                                scroll,
                            );
                            bubble = Bubble::Stop;
                            return;
                        }
                        TextInput::Consumed => {
                            bubble = Bubble::Stop;
                            return;
                        }
                        TextInput::Ignored => {}
                    }
                    if (keybindings.matches(Action::HalfPageDown, pressed)
                        || keybindings.matches(Action::HalfPageUp, pressed)
                        || keybindings.matches(Action::PageDown, pressed)
                        || keybindings.matches(Action::PageUp, pressed))
                        && let Some(VerticalStep::Lines(delta)) =
                            keybindings.vertical_step(pressed, viewport_height)
                    {
                        state.move_by(delta as isize, init_ref, &current_list, scroll);
                        bubble = Bubble::Stop;
                    }
                    return;
                }

                let search_open = state.mode != SearchMode::Closed;
                match pressed {
                    k if keybindings.matches(Action::Search, k) => {
                        state.open_search(init_ref, &current_list, top_line);
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::ToggleScope, k) => {
                        if !search_open {
                            state.toggle_scope(init_ref, &current_list);
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::ToggleSpotlight, k) => {
                        if !search_open {
                            let index = state.active_index(init_ref, &current_list);
                            if let Some(Rev::Commit(hash)) = current_list.candidates.get(index)
                                && let Some(commit_index) =
                                    pool_for_keys.browse.iter().position(|c| &c.hash == hash)
                            {
                                state.toggle_pinned_spotlight(
                                    SpotlightTarget {
                                        commit_index,
                                        lane: None,
                                    },
                                    hash,
                                    &graph_for_keys,
                                    &pool_for_keys.browse,
                                );
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::ToggleRefs, k) => {
                        let index = state.active_index(init_ref, &current_list);
                        if let Some(Rev::Commit(hash)) = current_list.candidates.get(index)
                            && let Some(can_expand) =
                                current_list.items.iter().find_map(|item| match item {
                                    ListItem::Commit {
                                        candidate_index,
                                        can_expand,
                                        ..
                                    } if *candidate_index == index => Some(*can_expand),
                                    _ => None,
                                })
                        {
                            if state.expanded_refs.contains(hash) {
                                state.expanded_refs.remove(hash);
                            } else if can_expand {
                                state.expanded_refs.insert(hash.clone());
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::JumpParent, k) => {
                        if !search_open && state.query.trim().is_empty() {
                            state.hovered_graph = None;
                            let current = state.active_index(init_ref, &current_list);
                            if let Some((target_candidate, target_rev)) = state.jump.jump_to_parent(
                                current_list.candidates.get(current),
                                &current_list,
                                &graph_for_keys,
                                can_load_more,
                                last_scroll,
                                scroll,
                            ) {
                                state.selected = target_candidate;
                                state.browse_anchor = Some(target_rev);
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::JumpBack, k) => {
                        if !search_open {
                            state.hovered_graph = None;
                            if let Some((candidate, rev)) =
                                state.jump.jump_back(&current_list, scroll)
                            {
                                if let Some(candidate) = candidate {
                                    state.selected = candidate;
                                }
                                state.browse_anchor = Some(rev);
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if k == key!(esc) => {
                        if state.jump.cancel_pending() {
                            bubble = Bubble::Stop;
                        } else if !state.expanded_refs.is_empty() {
                            state.expanded_refs.clear();
                            bubble = Bubble::Stop;
                        } else if search_open {
                            state.close_search(
                                build_list(&pool_for_keys, "", &state.expanded_refs, pane_width),
                                scroll,
                            );
                            bubble = Bubble::Stop;
                        } else if state.pinned_spotlight.is_some() || state.hovered_graph.is_some()
                        {
                            state.pinned_spotlight = None;
                            state.hovered_graph = None;
                            bubble = Bubble::Stop;
                        } else if can_close {
                            should_close = true;
                            bubble = Bubble::Stop;
                        }
                    }
                    k if let Some(step) = keybindings.vertical_step(k, viewport_height) => {
                        match step {
                            VerticalStep::Lines(delta) => {
                                state.move_by(delta as isize, init_ref, &current_list, scroll);
                            }
                            VerticalStep::Top => {
                                state.jump_to(false, &current_list, scroll);
                            }
                            VerticalStep::Bottom => {
                                state.jump_to(true, &current_list, scroll);
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::Open, k) => {
                        let index = state.active_index(init_ref, &current_list);
                        if let Some(rev) = current_list.candidates.get(index).cloned() {
                            opened = Some((rev, Rc::clone(&current_list)));
                        }
                        bubble = Bubble::Stop;
                    }
                    _ => {}
                }
            });

            if let Some((rev, open_list)) = opened {
                confirm_revision(rev, &open_list.commits, &ui_for_keys);
            }
            if should_close && let Some(set_picking) = ui_for_keys.set_picking {
                set_picking.set(None);
            }
            bubble
        })
        .on_paste(move |pasted| {
            let mut bubble = Bubble::Continue;
            set_picker.update(|state| {
                if state.mode != SearchMode::Editing {
                    return;
                }
                let current_list = if state.query == rendered_query_for_paste {
                    Rc::clone(&list_for_paste)
                } else {
                    Rc::new(build_list(
                        &pool_for_paste,
                        &state.query,
                        &state.expanded_refs,
                        pane_width,
                    ))
                };
                match apply_paste(&state.query, pasted) {
                    TextInput::Changed(next) => {
                        let next_list =
                            build_list(&pool_for_paste, &next, &state.expanded_refs, pane_width);
                        state.apply_query(
                            next,
                            initial_for_paste.as_ref(),
                            &current_list,
                            next_list,
                            top_line,
                            scroll,
                        );
                        bubble = Bubble::Stop;
                    }
                    TextInput::Consumed | TextInput::Ignored => {
                        bubble = Bubble::Stop;
                    }
                }
            });
            bubble
        });

    let list_for_hover = Rc::clone(&list);
    let graph_for_hover = Rc::clone(&graph);
    let pool_for_hover = Rc::clone(&pool);
    let mouse_listeners = Listeners::new()
        .on_mouse_move(move |mouse| {
            if mouse.button.is_some() {
                return Bubble::Continue;
            }
            let cell = (mouse.at.x, mouse.at.y);
            let line_y = top_line + u32::from(mouse.local.y);
            let next_hovered =
                list_for_hover
                    .item_at_line(line_y)
                    .and_then(|(item_index, row_in_item)| {
                        hovered_graph_target(
                            mouse.local.x,
                            pane_width,
                            symbol_set,
                            list_for_hover.items.get(item_index),
                            row_in_item,
                            &graph_for_hover,
                            &pool_for_hover.browse,
                        )
                    });
            set_picker.update(|state| {
                if state.last_mouse_cell == Some(cell)
                    || (state.hovered_graph.is_none() && next_hovered.is_none())
                {
                    state.last_mouse_cell = Some(cell);
                    return;
                }
                state.last_mouse_cell = Some(cell);
                state.hovered_graph = next_hovered;
            });
            Bubble::Continue
        })
        .on_mouse_down(move |mouse| {
            if mouse.button != Some(MouseButton::Left) {
                return Bubble::Continue;
            }
            let cell = (mouse.at.x, mouse.at.y);
            let line_y = top_line + u32::from(mouse.local.y);
            let Some((item_index, row_in_item)) = list.item_at_line(line_y) else {
                return Bubble::Stop;
            };
            if let Some(target) = hovered_graph_target(
                mouse.local.x,
                pane_width,
                symbol_set,
                list.items.get(item_index),
                row_in_item,
                &graph,
                &pool.browse,
            ) && let Some(candidate) = list.candidate_at_item(item_index)
                && let Some(commit) = pool.browse.get(target.commit_index)
            {
                let commit_hash = commit.hash.clone();
                set_picker.update(|state| {
                    state.jump.cancel_pending();
                    state.last_mouse_cell = Some(cell);
                    state.selected = candidate;
                    let next_rev = list.candidates.get(candidate).cloned();
                    if state.query.trim().is_empty() {
                        state.browse_anchor = next_rev;
                    } else {
                        state.search_anchor = next_rev;
                    }
                    state.toggle_pinned_spotlight(target, &commit_hash, &graph, &pool.browse);
                });
                return Bubble::Stop;
            }
            if let Some(ListItem::Commit {
                commit_index,
                graph_index,
                expanded_rows,
                ..
            }) = list.items.get(item_index)
            {
                let commit = &list.commits[*commit_index];
                if row_in_item > 0 {
                    let hash = commit.hash.clone();
                    set_picker.update(|state| {
                        state.last_mouse_cell = Some(cell);
                        state.expanded_refs.remove(&hash);
                    });
                    return Bubble::Stop;
                }
                let (graph_end, has_graph) = match graph_index {
                    Some(index) => {
                        let cells = graph.clipped_cells(
                            *index,
                            &pool.browse,
                            pane_width,
                            &Spotlight::NONE,
                            symbol_set,
                        );
                        (graph_end_x(0, pane_width, &cells), !cells.is_empty())
                    }
                    None => (1, false),
                };
                if expanded_rows.is_empty() && pane_width > 1 {
                    let cols = EntryColumns::compute(
                        Rect::new(0, 0, pane_width, 1),
                        graph_end,
                        has_graph,
                        list.column_widths,
                    );
                    if let Some(rel_x) = mouse.local.x.checked_sub(cols.text_x)
                        && EntryCapsules::new(commit, cols.text_width, false)
                            .overflow_hit(rel_x, cols.text_width)
                    {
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
            }
            let Some(candidate) = list.candidate_at_item(item_index) else {
                return Bubble::Stop;
            };
            let mut opened: Option<Rev> = None;
            set_picker.update(|state| {
                state.jump.cancel_pending();
                state.last_mouse_cell = Some(cell);
                state.hovered_graph = None;
                let prev = state.active_index(initial.as_ref(), &list);
                if candidate == prev {
                    opened = list.candidates.get(candidate).cloned();
                } else {
                    state.selected = candidate;
                    let next_rev = list.candidates.get(candidate).cloned();
                    if state.query.trim().is_empty() {
                        state.browse_anchor = next_rev;
                    } else {
                        state.search_anchor = next_rev;
                    }
                }
            });
            if let Some(rev) = opened {
                confirm_revision(rev, &list.commits, &ui);
            }
            Bubble::Stop
        });

    (key_listeners, mouse_listeners)
}
