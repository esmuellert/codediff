//! Connected-branch spotlight topology across trunk, side branches, and elided edges.

use super::lanes::{CommitGraph, ContinuationPipe, GraphPipe, PipeStep};
use crate::Commit;

/// Target commit and optional hovered lane driving active branch spotlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpotlightTarget {
    pub commit_index: usize,
    pub lane: Option<usize>,
}

/// Precomputed set of spotlighted commits and pipe predicates for one [`SpotlightTarget`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spotlight {
    active: bool,
    commits: Vec<bool>,
    trunk_spine: bool,
    trunk_span: Option<(usize, usize)>,
}

impl Spotlight {
    pub const NONE: Self = Self {
        active: false,
        commits: Vec::new(),
        trunk_spine: false,
        trunk_span: None,
    };

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn contains_commit(&self, index: usize) -> bool {
        !self.active || self.commits.get(index).copied().unwrap_or(false)
    }

    pub(super) fn contains_pipe(&self, commit_index: usize, pipe: &GraphPipe) -> bool {
        if !self.active {
            return true;
        }
        if pipe.is_trunk {
            return self.contains_trunk_segment(commit_index, pipe.source, pipe.target);
        }
        self.contains_side_origins(&pipe.origins, pipe.target)
    }

    pub(super) fn contains_continuation(
        &self,
        commit_count: usize,
        pipe: &ContinuationPipe,
    ) -> bool {
        if !self.active {
            return true;
        }
        if pipe.is_trunk {
            let source = commit_count.checked_sub(1);
            return self.contains_trunk_segment(commit_count, source, Some(pipe.target));
        }
        self.contains_side_origins(&pipe.origins, Some(pipe.target))
    }

    fn contains_trunk_segment(
        &self,
        commit_index: usize,
        source: Option<usize>,
        target: Option<usize>,
    ) -> bool {
        if self.trunk_spine {
            return true;
        }
        let Some((top, bottom)) = self.trunk_span else {
            return false;
        };
        match (source, target) {
            (Some(src), Some(dst)) => src >= top && dst <= bottom && src < bottom,
            (None, Some(dst)) => top == 0 && dst <= bottom,
            (Some(src), None) => src >= top && commit_index <= bottom,
            (None, None) => false,
        }
    }

    fn contains_side_origins(&self, origins: &[usize], target: Option<usize>) -> bool {
        if origins.is_empty() {
            return match target {
                Some(dst) if dst < self.commits.len() => self.contains_commit(dst),
                _ => false,
            };
        }
        if !origins.iter().any(|&idx| self.contains_commit(idx)) {
            return false;
        }
        match target {
            None => true,
            Some(dst) if dst >= self.commits.len() => true,
            Some(dst) => self.contains_commit(dst),
        }
    }
}

impl CommitGraph {
    pub fn spotlight(&self, commits: &[Commit], target: SpotlightTarget) -> Spotlight {
        let count = commits.len();
        if target.commit_index >= count || self.pipe_sets.len() != count {
            return Spotlight::NONE;
        }

        let commit_lane = self.commit_lanes[target.commit_index];
        if let Some(hovered_lane) = target.lane.filter(|&lane| lane != commit_lane) {
            return self.spotlight_for_lane(commits, target.commit_index, hovered_lane);
        }

        self.spotlight_for_commit(commits, target.commit_index)
    }

    fn spotlight_for_lane(
        &self,
        commits: &[Commit],
        commit_index: usize,
        lane: usize,
    ) -> Spotlight {
        let pipes = &self.pipe_sets[commit_index];
        let anchored: Vec<&GraphPipe> = pipes
            .iter()
            .filter(|pipe| pipe_anchored_at_lane(pipe, lane))
            .collect();
        let matching = if anchored.is_empty() {
            pipes
                .iter()
                .filter(|pipe| pipe_touches_lane(pipe, lane))
                .collect()
        } else {
            anchored
        };
        if matching.is_empty() {
            return Spotlight::NONE;
        }

        if matching.iter().any(|pipe| pipe.is_trunk) {
            return self.trunk_spine_spotlight(commits.len(), None);
        }

        let mut seeds = Vec::new();
        for pipe in matching {
            for &origin in pipe.origins.iter() {
                if !self.trunk.contains(origin) && !seeds.contains(&origin) {
                    seeds.push(origin);
                } else if self.trunk.contains(origin)
                    && let Some(dst) = pipe.target
                    && dst < commits.len()
                    && !self.trunk.contains(dst)
                    && !seeds.contains(&dst)
                {
                    seeds.push(dst);
                }
            }
        }
        if seeds.is_empty() {
            return Spotlight::NONE;
        }
        self.side_branch_spotlight(commits, &seeds, None)
    }

    fn spotlight_for_commit(&self, commits: &[Commit], index: usize) -> Spotlight {
        let count = commits.len();
        if !self.trunk.contains(index) {
            return self.side_branch_spotlight(commits, &[index], None);
        }

        let parents = &self.parent_indices[index];
        if parents.len() <= 1 {
            return self.single_trunk_commit_spotlight(commits, index);
        }

        let trunk_next = self.trunk.next_index(index);
        let mut seeds = Vec::new();
        let mut direct_trunk_targets = Vec::new();
        for &parent in parents {
            if Some(parent) == trunk_next {
                continue;
            }
            if parent < count {
                if self.trunk.contains(parent) {
                    direct_trunk_targets.push(parent);
                } else if !seeds.contains(&parent) {
                    seeds.push(parent);
                }
            }
        }

        let mut spotlight = self.side_branch_spotlight(commits, &seeds, Some(index));
        spotlight.active = true;
        if spotlight.commits.is_empty() {
            spotlight.commits = vec![false; count];
        }
        spotlight.commits[index] = true;
        for &target in &direct_trunk_targets {
            spotlight.commits[target] = true;
        }

        let max_fork_base = spotlight
            .commits
            .iter()
            .enumerate()
            .filter_map(|(idx, &lit)| {
                (lit && idx > index && self.trunk.contains(idx)).then_some(idx)
            })
            .max();
        if let Some(bottom) = max_fork_base {
            for (idx, lit) in spotlight
                .commits
                .iter_mut()
                .enumerate()
                .take(bottom + 1)
                .skip(index)
            {
                if self.trunk.contains(idx) {
                    *lit = true;
                }
            }
            spotlight.trunk_span = Some((index, bottom));
        }
        spotlight
    }

    fn single_trunk_commit_spotlight(&self, commits: &[Commit], index: usize) -> Spotlight {
        let mut spotlight = self.trunk_spine_spotlight(commits.len(), Some(index));
        for (other, parents) in self.parent_indices.iter().enumerate() {
            if !self.trunk.contains(other) && parents.contains(&index) {
                spotlight.commits[other] = true;
            }
        }
        for &parent in &self.parent_indices[index] {
            if parent < commits.len() && !self.trunk.contains(parent) {
                spotlight.commits[parent] = true;
            }
        }
        spotlight
    }

    fn trunk_spine_spotlight(&self, count: usize, _focus: Option<usize>) -> Spotlight {
        let mut lit = vec![false; count];
        for (idx, slot) in lit.iter_mut().enumerate() {
            if self.trunk.contains(idx) {
                *slot = true;
            }
        }
        Spotlight {
            active: true,
            commits: lit,
            trunk_spine: true,
            trunk_span: None,
        }
    }

    fn side_branch_spotlight(
        &self,
        commits: &[Commit],
        seeds: &[usize],
        extra_merge: Option<usize>,
    ) -> Spotlight {
        let count = commits.len();
        if seeds.is_empty() && extra_merge.is_none() {
            return Spotlight::NONE;
        }

        let mut children_of: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (child, parents) in self.parent_indices.iter().enumerate() {
            for &parent in parents {
                if parent < count {
                    children_of[parent].push(child);
                }
            }
        }

        let mut side_set = vec![false; count];
        let mut lit = vec![false; count];
        let mut stack: Vec<usize> = seeds
            .iter()
            .copied()
            .filter(|&idx| idx < count && !self.trunk.contains(idx))
            .collect();

        for &idx in &stack {
            side_set[idx] = true;
            lit[idx] = true;
        }

        // 1. Walk upward from seeds through non-trunk children; record trunk merges directly above.
        let mut up_stack = stack.clone();
        while let Some(curr) = up_stack.pop() {
            for &child in &children_of[curr] {
                if self.trunk.contains(child) {
                    lit[child] = true;
                } else if !side_set[child] {
                    side_set[child] = true;
                    lit[child] = true;
                    up_stack.push(child);
                    stack.push(child);
                }
            }
        }

        // 2. Walk downward from all discovered side commits to their trunk fork base(s).
        while let Some(curr) = stack.pop() {
            for &parent in &self.parent_indices[curr] {
                if parent >= count {
                    continue;
                }
                if self.trunk.contains(parent) {
                    lit[parent] = true;
                } else if !side_set[parent] {
                    side_set[parent] = true;
                    lit[parent] = true;
                    stack.push(parent);
                }
            }
        }

        if let Some(merge_idx) = extra_merge.filter(|&idx| idx < count) {
            lit[merge_idx] = true;
        }

        Spotlight {
            active: true,
            commits: lit,
            trunk_spine: false,
            trunk_span: None,
        }
    }
}

fn pipe_touches_lane(pipe: &GraphPipe, lane: usize) -> bool {
    match pipe.step {
        PipeStep::FadeOut | PipeStep::FadeIn => pipe.to == lane,
        _ => pipe.from == lane || pipe.to == lane || (pipe.left() < lane && lane < pipe.right()),
    }
}

fn pipe_anchored_at_lane(pipe: &GraphPipe, lane: usize) -> bool {
    match pipe.step {
        PipeStep::FadeOut | PipeStep::FadeIn => pipe.to == lane,
        _ => pipe.from == lane || pipe.to == lane,
    }
}
