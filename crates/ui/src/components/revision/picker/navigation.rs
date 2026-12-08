//! Keyboard, mouse, and parent-jump navigation for [`super::RevisionPicker`].

use std::rc::Rc;

use crokey::crossterm::event::MouseButton;
use crokey::key;
use file_types::Rev;
use loom::{Bubble, Listeners, Scope, ScrollHandle, ScrollOffset, SetState, use_context};
use ratatui::layout::Rect;

use super::build::{ListItem, PickerPool, RevisionList, build_list};
use super::commit_entry::{EntryCapsules, EntryColumns};
use super::commit_graph::{
    CommitGraph, PendingJumpEvent, Spotlight, SpotlightTarget, SymbolSet, graph_end_x,
    use_pending_jump,
};
use super::{PickerState, SCROLLOFF, SearchMode};
use crate::Commit;
use crate::components::context::{Context, Ui};
use crate::components::search_bar::{TextInput, apply_paste, apply_text_input};
use crate::keybindings::{Action, VerticalStep};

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
    graph.target_at(
        *commit_index,
        commits,
        pane_width,
        symbol_set,
        row_in_item > 0,
        local_x,
    )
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
    let filtering = picker.is_filtering();
    let list_for_pending = Rc::clone(&list);
    use_pending_jump(
        scope,
        &picker.jump,
        &list.candidates,
        list.commits.len(),
        !filtering,
        load_more.clone(),
        move |event| match event {
            PendingJumpEvent::Cancel => set_picker.update(|state| {
                state.jump.cancel_pending();
            }),
            PendingJumpEvent::Resolved(candidate, target_rev) => {
                if let Some(item_y) = list_for_pending.item_for_candidate(candidate) {
                    scroll.keep_y_visible(item_y, SCROLLOFF);
                }
                set_picker.update(|state| {
                    state.jump.cancel_pending();
                    state.set_selected(candidate, Some(target_rev));
                });
            }
            PendingJumpEvent::BatchRequested(target, loaded_len) => {
                set_picker.update(|state| {
                    state.jump.mark_batch_requested(&target, loaded_len);
                });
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
    let can_load_more = load_more.is_some();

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
                        if !state.is_filtering() {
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
                            if let Some(Rev::Commit(hash)) = current_list.candidates.get(index) {
                                state.spotlight.toggle_commit(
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
                        if !search_open && !state.is_filtering() {
                            state.spotlight.clear_hover();
                            let current = state.active_index(init_ref, &current_list);
                            if let Some((target_candidate, target_rev)) = state.jump.jump_to_parent(
                                current_list.candidates.get(current),
                                &current_list.candidates,
                                &current_list.commits,
                                &graph_for_keys,
                                can_load_more,
                                last_scroll,
                            ) {
                                if let Some(item_y) =
                                    current_list.item_for_candidate(target_candidate)
                                {
                                    scroll.keep_y_visible(item_y, SCROLLOFF);
                                }
                                state.set_selected(target_candidate, Some(target_rev));
                            }
                        }
                        bubble = Bubble::Stop;
                    }
                    k if keybindings.matches(Action::JumpBack, k) => {
                        if !search_open {
                            state.spotlight.clear_hover();
                            if let Some((candidate, rev, saved_scroll)) =
                                state.jump.jump_back(&current_list.candidates)
                            {
                                scroll.scroll_to(saved_scroll);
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
                        } else if state.spotlight.is_active() {
                            state.spotlight.clear();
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
                state.spotlight.update_hover(cell, next_hovered);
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
                    state.spotlight.record_mouse_cell(cell);
                    state.set_selected(candidate, list.candidates.get(candidate).cloned());
                    state
                        .spotlight
                        .toggle_pinned(target, &commit_hash, &graph, &pool.browse);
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
                        state.spotlight.record_mouse_cell(cell);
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
                            state.spotlight.record_mouse_cell(cell);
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
                state.spotlight.record_mouse_cell(cell);
                state.spotlight.clear_hover();
                let prev = state.active_index(initial.as_ref(), &list);
                if candidate == prev {
                    opened = list.candidates.get(candidate).cloned();
                } else {
                    state.set_selected(candidate, list.candidates.get(candidate).cloned());
                }
            });
            if let Some(rev) = opened {
                confirm_revision(rev, &list.commits, &ui);
            }
            Bubble::Stop
        });

    (key_listeners, mouse_listeners)
}
