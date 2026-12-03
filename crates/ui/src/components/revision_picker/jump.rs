//! Parent and fork-base jump stack with bounded auto-pagination.

use std::rc::Rc;

use file_types::{CommitHash, Rev};
use loom::{Scope, ScrollHandle, ScrollOffset, SetState, use_effect, use_layout_effect};

use super::build::RevisionList;
use super::commit_graph::CommitGraph;
use super::{PickerState, SCROLLOFF};

const MAX_PENDING_JUMP_BATCHES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
struct JumpEntry {
    rev: Rev,
    scroll_offset: ScrollOffset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingJump {
    pub(super) target: CommitHash,
    loaded_len: usize,
    batches_used: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JumpFetchAction {
    None,
    LoadMore,
    Cancel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct JumpHistory {
    stack: Vec<JumpEntry>,
    pub(super) pending: Option<PendingJump>,
}

impl JumpHistory {
    pub(super) fn clear(&mut self) {
        self.stack.clear();
        self.pending = None;
    }

    pub(super) fn cancel_pending(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub(super) fn jump_to_parent(
        &mut self,
        current_rev: Option<&Rev>,
        current_list: &RevisionList,
        graph: &CommitGraph,
        can_load_more: bool,
        current_scroll: ScrollOffset,
        scroll: ScrollHandle,
    ) -> Option<(usize, Rev, Option<ScrollOffset>)> {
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
            let mut next_scroll = current_scroll;
            if let Some(item_y) = current_list.item_for_candidate(target_candidate) {
                scroll.keep_y_visible(item_y as u32, SCROLLOFF);
                next_scroll =
                    projected_scroll_offset(current_scroll, item_y as u32, SCROLLOFF, scroll);
            }
            return Some((target_candidate, target_rev, Some(next_scroll)));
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

    pub(super) fn jump_back(
        &mut self,
        current_list: &RevisionList,
        scroll: ScrollHandle,
    ) -> Option<(Option<usize>, Rev, ScrollOffset)> {
        self.pending = None;
        let entry = self.stack.pop()?;
        let candidate = current_list
            .candidates
            .iter()
            .position(|rev| *rev == entry.rev);
        scroll.scroll_to(entry.scroll_offset);
        Some((candidate, entry.rev, entry.scroll_offset))
    }

    pub(super) fn resolve_pending(
        &mut self,
        list: &RevisionList,
        scroll: ScrollHandle,
    ) -> Option<(usize, Rev)> {
        let pending = self.pending.as_ref()?;
        let target_rev = Rev::Commit(pending.target.clone());
        let candidate = list.candidates.iter().position(|rev| *rev == target_rev)?;
        if let Some(item_y) = list.item_for_candidate(candidate) {
            scroll.keep_y_visible(item_y as u32, SCROLLOFF);
        }
        self.pending = None;
        Some((candidate, target_rev))
    }

    pub(super) fn plan_pending_fetch(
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

    pub(super) fn mark_batch_requested(&mut self, target: &CommitHash, commits_len: usize) {
        if let Some(active) = self.pending.as_mut()
            && active.target == *target
            && active.loaded_len != commits_len
        {
            active.loaded_len = commits_len;
            active.batches_used += 1;
        }
    }
}

pub(super) fn use_pending_jump(
    scope: &mut Scope,
    picker: &PickerState,
    list: &Rc<RevisionList>,
    load_more: Option<Rc<dyn Fn()>>,
    scroll: ScrollHandle,
    set_picker: SetState<PickerState>,
) {
    let filtering = !picker.query.trim().is_empty();
    let commits_len = list.commits.len();
    let pending_jump = picker.jump.pending.clone();
    let list_for_pending = Rc::clone(list);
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
    let list_for_fetch = Rc::clone(list);
    use_effect(
        scope,
        (
            jump_for_fetch.pending.clone(),
            commits_len,
            load_more.is_some(),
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
                &list_for_fetch,
                commits_len,
                load_more.is_some(),
            ) {
                JumpFetchAction::None => {}
                JumpFetchAction::Cancel => {
                    set_picker.update(|state| {
                        state.jump.cancel_pending();
                    });
                }
                JumpFetchAction::LoadMore => {
                    if let Some(load_more) = load_more {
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
