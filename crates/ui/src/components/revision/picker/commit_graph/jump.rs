//! Parent-fork jump target calculation and jump history for [`super::CommitGraph`].

use file_types::{CommitHash, Rev};
use loom::ScrollHandle;
use loom::ScrollOffset;

use super::super::SCROLLOFF;
use super::super::build::RevisionList;
use super::CommitGraph;
use crate::Commit;

const MAX_PENDING_JUMP_BATCHES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
struct JumpEntry {
    rev: Rev,
    scroll_offset: ScrollOffset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::components::revision::picker) struct PendingJump {
    pub(in crate::components::revision::picker) target: CommitHash,
    loaded_len: usize,
    batches_used: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::components::revision::picker) enum JumpFetchAction {
    None,
    LoadMore,
    Cancel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::components::revision::picker) struct JumpHistory {
    stack: Vec<JumpEntry>,
    pub(in crate::components::revision::picker) pending: Option<PendingJump>,
}

impl JumpHistory {
    pub(in crate::components::revision::picker) fn clear(&mut self) {
        self.stack.clear();
        self.pending = None;
    }

    pub(in crate::components::revision::picker) fn cancel_pending(&mut self) -> bool {
        self.pending.take().is_some()
    }

    pub(in crate::components::revision::picker) fn jump_to_parent(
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

    pub(in crate::components::revision::picker) fn jump_back(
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

    pub(in crate::components::revision::picker) fn resolve_pending(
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

    pub(in crate::components::revision::picker) fn plan_pending_fetch(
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

    pub(in crate::components::revision::picker) fn mark_batch_requested(
        &mut self,
        target: &CommitHash,
        commits_len: usize,
    ) {
        if let Some(active) = self.pending.as_mut()
            && active.target == *target
            && active.loaded_len != commits_len
        {
            active.loaded_len = commits_len;
            active.batches_used += 1;
        }
    }
}

impl CommitGraph {
    pub fn jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let commit = commits.get(index)?;
        if commit.parents.is_empty() {
            return None;
        }

        if self.trunk.contains(index) {
            if commit.parents.len() > 1 {
                return self.trunk_merge_jump_target(index, commits);
            }
            return commit.parents.first().cloned();
        }

        self.side_branch_jump_target(index, commits)
    }

    fn trunk_merge_jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let commit = &commits[index];
        let parents = &self.parent_indices[index];
        let count = commits.len();
        let trunk_next = self.trunk.next_index(index);
        let side_pos = parents
            .iter()
            .position(|&parent_idx| (parent_idx < count).then_some(parent_idx) != trunk_next)
            .or_else(|| (commit.parents.len() > 1).then_some(1));

        if let Some(pos) = side_pos
            && let Some((fork_index, fork_base)) =
                self.trace_side_chain_to_trunk(parents[pos], &commit.parents[pos], commits)
            && fork_base != commit.hash
            && (fork_index != Some(index + 1)
                || commit.parents.len() == 1
                || trunk_next == fork_index)
        {
            return Some(fork_base);
        }

        if let Some(trunk_index) = trunk_next {
            return Some(commits[trunk_index].hash.clone());
        }
        side_pos
            .map(|pos| commit.parents[pos].clone())
            .or_else(|| commit.parents.first().cloned())
    }

    fn side_branch_jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let first_parent = commits[index].parents.first()?;
        let count = commits.len();
        let first_index = self.parent_indices[index][0];
        if first_index >= count || first_index != index + 1 || self.trunk.contains(first_index) {
            return Some(first_parent.clone());
        }

        let mut current = first_index;
        let mut visited = vec![false; count];
        visited[index] = true;
        while !visited[current] {
            visited[current] = true;
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some(commits[current].hash.clone());
            };
            let parent_index = self.parent_indices[current][0];
            if parent_index >= count
                || self.trunk.contains(parent_index)
                || parent_index != current + 1
            {
                return Some(parent_hash.clone());
            }
            current = parent_index;
        }
        Some(first_parent.clone())
    }

    fn trace_side_chain_to_trunk(
        &self,
        start_index: usize,
        start_hash: &CommitHash,
        commits: &[Commit],
    ) -> Option<(Option<usize>, CommitHash)> {
        let count = commits.len();
        if start_index >= count {
            return Some((None, start_hash.clone()));
        }
        if self.trunk.contains(start_index) {
            return Some((Some(start_index), start_hash.clone()));
        }

        let mut current = start_index;
        let mut visited = vec![false; count];
        while !visited[current] {
            visited[current] = true;
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some((Some(current), commits[current].hash.clone()));
            };
            let parent_index = self.parent_indices[current][0];
            if parent_index >= count {
                return Some((None, parent_hash.clone()));
            }
            if self.trunk.contains(parent_index) {
                return Some((Some(parent_index), parent_hash.clone()));
            }
            current = parent_index;
        }
        None
    }
}
