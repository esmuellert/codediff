//! Compact topological lane assignment, same-parent coalescing, and long-edge elision.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use file_types::CommitHash;

use super::trunk::Trunk;
use crate::Commit;

pub const LANE_COLOR_COUNT: usize = 6;
pub const DEFAULT_MAX_EDGE_SPAN: usize = 30;
const MIN_FADE_REMAINING_SPAN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PipeStep {
    Terminates = 0,
    FadeOut = 1,
    Starts = 2,
    Continues = 3,
    FadeIn = 4,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GraphPipe {
    pub(super) source: Option<usize>,
    pub(super) origins: Rc<[usize]>,
    pub(super) target: Option<usize>,
    pub(super) has_target: bool,
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) step: PipeStep,
    pub(super) color: u8,
    pub(super) coalesced: bool,
    pub(super) is_trunk: bool,
}

impl GraphPipe {
    pub(super) fn left(&self) -> usize {
        self.from.min(self.to)
    }

    pub(super) fn right(&self) -> usize {
        self.from.max(self.to)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ContinuationPipe {
    pub(super) lane: usize,
    pub(super) color: u8,
    pub(super) origins: Rc<[usize]>,
    pub(super) target: usize,
    pub(super) is_trunk: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivePipe {
    source: Option<usize>,
    origins: Rc<[usize]>,
    target: usize,
    lane: usize,
    color: u8,
    pending_fade: bool,
    is_trunk: bool,
}

#[derive(Debug, Clone)]
struct DeferredFadeIn {
    source: Option<usize>,
    origins: Rc<[usize]>,
    target: usize,
    color: u8,
}

fn merge_origins(existing: &Rc<[usize]>, extra: &[usize]) -> Rc<[usize]> {
    let mut combined: Vec<usize> = existing.iter().copied().collect();
    for &origin in extra {
        if !combined.contains(&origin) {
            combined.push(origin);
        }
    }
    Rc::from(combined)
}

#[derive(Debug, Clone, Default)]
struct LaneSet(Vec<bool>);

impl LaneSet {
    fn insert(&mut self, lane: usize) {
        if lane >= self.0.len() {
            self.0.resize(lane + 1, false);
        }
        self.0[lane] = true;
    }

    fn insert_span(&mut self, a: usize, b: usize) {
        let low = a.min(b);
        let high = a.max(b);
        if high >= self.0.len() {
            self.0.resize(high + 1, false);
        }
        self.0[low..=high].fill(true);
    }

    fn contains(&self, lane: usize) -> bool {
        self.0.get(lane).copied().unwrap_or(false)
    }

    fn first_free(&self, other: &Self, min_lane: usize) -> usize {
        let mut candidate = min_lane;
        while self.contains(candidate) || other.contains(candidate) {
            candidate += 1;
        }
        candidate
    }
}

/// Precomputed topological pipe sets across a slice of commits.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommitGraph {
    pub(super) lane_count: usize,
    pub(super) pipe_sets: Vec<Vec<GraphPipe>>,
    pub(super) commit_lanes: Vec<usize>,
    pub(super) continuation_pipes: Vec<ContinuationPipe>,
    pub(super) trunk: Trunk,
    pub(super) parent_indices: Vec<Vec<usize>>,
}

impl CommitGraph {
    pub fn new(commits: &[Commit]) -> Self {
        Self::with_max_edge_span(commits, DEFAULT_MAX_EDGE_SPAN)
    }

    pub fn with_max_edge_span(commits: &[Commit], max_edge_span: usize) -> Self {
        if commits.is_empty() {
            return Self::default();
        }

        let mut commit_ids: HashMap<&str, usize> = commits
            .iter()
            .enumerate()
            .map(|(index, commit)| (commit.hash.as_str(), index))
            .collect();
        let trunk = Trunk::compute(commits, &commit_ids);

        let mut next_id = commits.len();
        let parent_indices: Vec<Vec<usize>> = commits
            .iter()
            .map(|commit| {
                commit
                    .parents
                    .iter()
                    .map(|parent| {
                        *commit_ids.entry(parent.as_str()).or_insert_with(|| {
                            let assigned = next_id;
                            next_id += 1;
                            assigned
                        })
                    })
                    .collect()
            })
            .collect();

        let reserve_from_top = trunk
            .root_index
            .is_some_and(|root| root > 0 && root <= max_edge_span);
        let initial_on_lane_zero = !reserve_from_top;
        let initial_is_trunk = trunk.root_index == Some(0);
        let initial_color = if trunk.root_index.is_some() {
            u8::from(!initial_is_trunk)
        } else {
            0
        };
        let initial_pipe = ActivePipe {
            source: None,
            origins: Rc::from([]),
            target: 0,
            lane: usize::from(!initial_on_lane_zero),
            color: initial_color,
            pending_fade: false,
            is_trunk: initial_is_trunk,
        };

        let mut builder = GraphBuilder {
            commit_count: commits.len(),
            parent_indices: &parent_indices,
            trunk: &trunk,
            max_edge_span,
            next_color: 2 - usize::from(initial_on_lane_zero),
            active: vec![initial_pipe],
            deferred_fade_ins: vec![Vec::new(); commits.len()],
            graph: Self {
                trunk: trunk.clone(),
                parent_indices: parent_indices.clone(),
                ..Self::default()
            },
        };

        for index in 0..commits.len() {
            builder.step_commit(index);
        }

        builder.graph.continuation_pipes = builder
            .active
            .into_iter()
            .map(|pipe| ContinuationPipe {
                lane: pipe.lane,
                color: pipe.color,
                origins: pipe.origins,
                target: pipe.target,
                is_trunk: pipe.is_trunk,
            })
            .collect();
        builder.graph
    }

    pub fn lane_count(&self) -> usize {
        self.lane_count
    }

    pub fn commit_lane(&self, index: usize) -> Option<usize> {
        self.commit_lanes.get(index).copied()
    }

    pub fn has_continuation(&self) -> bool {
        !self.continuation_pipes.is_empty()
    }

    pub fn jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let commit = commits.get(index)?;
        if commit.parents.is_empty() {
            return None;
        }

        let indices_by_hash: HashMap<&str, usize> = commits
            .iter()
            .enumerate()
            .map(|(idx, entry)| (entry.hash.as_str(), idx))
            .collect();

        if self.trunk.contains(index) {
            if commit.parents.len() > 1 {
                return self.trunk_merge_jump_target(index, commits, &indices_by_hash);
            }
            return commit.parents.first().cloned();
        }

        self.side_branch_jump_target(index, commits, &indices_by_hash)
    }

    fn trunk_merge_jump_target(
        &self,
        index: usize,
        commits: &[Commit],
        indices_by_hash: &HashMap<&str, usize>,
    ) -> Option<CommitHash> {
        let commit = &commits[index];
        let trunk_next = self.trunk.next_index(index);
        let side_parent = commit
            .parents
            .iter()
            .find(|parent| indices_by_hash.get(parent.as_str()).copied() != trunk_next)
            .or_else(|| commit.parents.get(1));

        if let Some(side_hash) = side_parent
            && let Some(fork_base) =
                self.trace_side_chain_to_trunk(side_hash, commits, indices_by_hash)
            && fork_base != commit.hash
        {
            let fork_index = indices_by_hash.get(fork_base.as_str()).copied();
            if fork_index != Some(index + 1)
                || commit.parents.len() == 1
                || trunk_next == fork_index
            {
                return Some(fork_base);
            }
        }

        if let Some(trunk_index) = trunk_next {
            return Some(commits[trunk_index].hash.clone());
        }
        side_parent
            .cloned()
            .or_else(|| commit.parents.first().cloned())
    }

    fn side_branch_jump_target(
        &self,
        index: usize,
        commits: &[Commit],
        indices_by_hash: &HashMap<&str, usize>,
    ) -> Option<CommitHash> {
        let first_parent = commits[index].parents.first()?;
        let Some(&first_index) = indices_by_hash.get(first_parent.as_str()) else {
            return Some(first_parent.clone());
        };
        if first_index != index + 1 || self.trunk.contains(first_index) {
            return Some(first_parent.clone());
        }

        let mut current = first_index;
        let mut visited = HashSet::from([index]);
        while visited.insert(current) {
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some(commits[current].hash.clone());
            };
            let Some(&parent_index) = indices_by_hash.get(parent_hash.as_str()) else {
                return Some(parent_hash.clone());
            };
            if self.trunk.contains(parent_index) || parent_index != current + 1 {
                return Some(parent_hash.clone());
            }
            current = parent_index;
        }
        Some(first_parent.clone())
    }

    fn trace_side_chain_to_trunk(
        &self,
        start_hash: &CommitHash,
        commits: &[Commit],
        indices_by_hash: &HashMap<&str, usize>,
    ) -> Option<CommitHash> {
        let Some(&start_index) = indices_by_hash.get(start_hash.as_str()) else {
            return Some(start_hash.clone());
        };
        if self.trunk.contains(start_index) {
            return Some(start_hash.clone());
        }

        let mut current = start_index;
        let mut visited = HashSet::new();
        while visited.insert(current) {
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some(commits[current].hash.clone());
            };
            let Some(&parent_index) = indices_by_hash.get(parent_hash.as_str()) else {
                return Some(parent_hash.clone());
            };
            if self.trunk.contains(parent_index) {
                return Some(parent_hash.clone());
            }
            current = parent_index;
        }
        None
    }
}

struct CommitStep {
    commit_index: usize,
    commit_lane: usize,
    is_trunk: bool,
    lane_zero_reserved: bool,
    merged_right_pipe: Option<usize>,
    continuing_destinations: Vec<Option<usize>>,
    coalesced_lanes: LaneSet,
    extra_origins_by_active: Vec<Vec<usize>>,
    new_starts: Vec<(usize, usize, u8, Rc<[usize]>)>,
    pipes: Vec<GraphPipe>,
}

struct GraphBuilder<'a> {
    commit_count: usize,
    parent_indices: &'a [Vec<usize>],
    trunk: &'a Trunk,
    max_edge_span: usize,
    next_color: usize,
    active: Vec<ActivePipe>,
    deferred_fade_ins: Vec<Vec<DeferredFadeIn>>,
    graph: CommitGraph,
}

impl<'a> GraphBuilder<'a> {
    fn allocate_color(&mut self) -> u8 {
        let color = (self.next_color % LANE_COLOR_COUNT) as u8;
        self.next_color += 1;
        color
    }

    fn reserves_lane_zero_at(&self, index: usize) -> bool {
        let within_horizon = self
            .trunk
            .root_index
            .is_some_and(|root| index < root && (root - index) <= self.max_edge_span);
        within_horizon || self.active.iter().any(|pipe| pipe.is_trunk) || self.trunk.contains(index)
    }

    fn select_commit_lane(&mut self, index: usize, is_trunk: bool, min_lane: usize) -> (usize, u8) {
        if is_trunk && Some(index) == self.trunk.root_index {
            return (0, 0);
        }

        let incoming = self
            .active
            .iter()
            .find(|pipe| pipe.target == index && pipe.is_trunk)
            .or_else(|| {
                self.active
                    .iter()
                    .find(|pipe| pipe.target == index && pipe.lane >= min_lane)
            });
        if let Some(pipe) = incoming {
            let color = if is_trunk { 0 } else { pipe.color };
            return (pipe.lane, color);
        }

        let color = if is_trunk {
            0
        } else if let Some(displaced) = self.active.iter().find(|pipe| pipe.target == index) {
            displaced.color
        } else {
            self.allocate_color()
        };
        let next_lane = self
            .active
            .iter()
            .map(|pipe| pipe.lane + 1)
            .max()
            .unwrap_or(min_lane)
            .max(min_lane);
        (next_lane, color)
    }

    fn ordered_parents(&self, index: usize, is_trunk: bool) -> Vec<usize> {
        let mut parents = self.parent_indices[index].clone();
        if let Some(trunk_next) = is_trunk.then(|| self.trunk.next_index(index)).flatten()
            && let Some(pos) = parents
                .iter()
                .position(|&parent| parent == trunk_next)
                .filter(|&pos| pos != 0)
        {
            let trunk_parent = parents.remove(pos);
            parents.insert(0, trunk_parent);
        }
        parents
    }

    fn find_coalesce_target(
        &self,
        commit_index: usize,
        skip_index: Option<usize>,
        target_parent: usize,
    ) -> Option<usize> {
        self.active.iter().enumerate().find_map(|(index, pipe)| {
            (Some(index) != skip_index
                && pipe.target != commit_index
                && !pipe.pending_fade
                && !pipe.is_trunk
                && pipe.target == target_parent)
                .then_some(index)
        })
    }

    fn step_commit(&mut self, commit_index: usize) {
        let is_trunk = self.trunk.contains(commit_index);
        let lane_zero_reserved = self.reserves_lane_zero_at(commit_index);
        let min_non_trunk_lane = usize::from(lane_zero_reserved);

        let (commit_lane, commit_color) =
            self.select_commit_lane(commit_index, is_trunk, min_non_trunk_lane);
        self.graph.commit_lanes.push(commit_lane);

        let parents = self.ordered_parents(commit_index, is_trunk);
        let first_parent = parents.first().copied();
        let mut first_coalesce = first_parent
            .filter(|_| !is_trunk)
            .and_then(|target| self.find_coalesce_target(commit_index, None, target));
        let merged_right_pipe =
            first_coalesce.filter(|&index| self.active[index].lane > commit_lane);
        if merged_right_pipe.is_some() {
            first_coalesce = None;
        }

        let mut taken_lanes = LaneSet::default();
        let mut traversed_lanes = LaneSet::default();
        let mut continuing_mask = LaneSet::default();
        let mut coalesced_lanes = LaneSet::default();
        if lane_zero_reserved && !is_trunk {
            taken_lanes.insert(0);
            continuing_mask.insert(0);
        }
        for (index, pipe) in self.active.iter().enumerate() {
            if pipe.target != commit_index && Some(index) != merged_right_pipe {
                continuing_mask.insert(pipe.lane);
            }
        }

        let mut pipes = Vec::new();
        let mut new_starts = Vec::new();
        let mut extra_origins_by_active = vec![Vec::new(); self.active.len()];
        let self_origin: Rc<[usize]> = Rc::from([commit_index]);
        if first_parent.is_none() {
            pipes.push(GraphPipe {
                source: Some(commit_index),
                origins: Rc::clone(&self_origin),
                target: None,
                has_target: false,
                from: commit_lane,
                to: commit_lane,
                step: PipeStep::Starts,
                color: commit_color,
                coalesced: false,
                is_trunk,
            });
        } else if first_coalesce.is_none()
            && let Some(target) = first_parent
        {
            let pipe_is_trunk =
                is_trunk && self.trunk.next_index(commit_index) == Some(target) && commit_lane == 0;
            let mut start_origins = Rc::clone(&self_origin);
            if let Some(merged) = merged_right_pipe.map(|index| &self.active[index]) {
                start_origins = merge_origins(&start_origins, &merged.origins);
            }
            pipes.push(GraphPipe {
                source: Some(commit_index),
                origins: Rc::clone(&start_origins),
                target: Some(target),
                has_target: true,
                from: commit_lane,
                to: commit_lane,
                step: PipeStep::Starts,
                color: commit_color,
                coalesced: false,
                is_trunk: pipe_is_trunk,
            });
            taken_lanes.insert(commit_lane);
            traversed_lanes.insert(commit_lane);
            new_starts.push((commit_lane, target, commit_color, start_origins));

            if let Some(merged) = merged_right_pipe.map(|index| &self.active[index]) {
                pipes.push(GraphPipe {
                    source: merged.source,
                    origins: Rc::clone(&merged.origins),
                    target: Some(merged.target),
                    has_target: false,
                    from: merged.lane,
                    to: commit_lane,
                    step: PipeStep::Terminates,
                    color: merged.color,
                    coalesced: false,
                    is_trunk: merged.is_trunk,
                });
                traversed_lanes.insert_span(merged.lane, commit_lane);
                taken_lanes.insert(commit_lane);
            }
        }

        let mut continuing_destinations = vec![None; self.active.len()];
        for (index, pipe) in self.active.iter().enumerate() {
            if Some(index) == merged_right_pipe {
                continue;
            }
            if pipe.target == commit_index {
                pipes.push(GraphPipe {
                    source: pipe.source,
                    origins: Rc::clone(&pipe.origins),
                    target: Some(pipe.target),
                    has_target: false,
                    from: pipe.lane,
                    to: commit_lane,
                    step: PipeStep::Terminates,
                    color: pipe.color,
                    coalesced: false,
                    is_trunk: pipe.is_trunk,
                });
                traversed_lanes.insert_span(pipe.lane, commit_lane);
                taken_lanes.insert(commit_lane);
            } else if pipe.lane < commit_lane || (is_trunk && commit_lane == 0 && pipe.lane == 0) {
                let keep_straight = pipe.lane >= min_non_trunk_lane
                    && (pipe.pending_fade || parents.contains(&pipe.target))
                    && !taken_lanes.contains(pipe.lane);
                let destination = if pipe.is_trunk && pipe.lane == 0 {
                    0
                } else if keep_straight {
                    pipe.lane
                } else {
                    taken_lanes.first_free(&traversed_lanes, min_non_trunk_lane)
                };
                continuing_destinations[index] = Some(destination);
                traversed_lanes.insert_span(pipe.lane, destination);
                taken_lanes.insert(destination);
            }
        }

        let mut reserved_right_straight = vec![false; self.active.len()];
        for (index, pipe) in self.active.iter().enumerate() {
            if Some(index) != merged_right_pipe
                && pipe.target != commit_index
                && pipe.lane > commit_lane
                && (pipe.pending_fade || parents.contains(&pipe.target))
                && !taken_lanes.contains(pipe.lane)
            {
                reserved_right_straight[index] = true;
                taken_lanes.insert(pipe.lane);
            }
        }

        if let Some(target_index) = first_coalesce {
            let destination =
                continuing_destinations[target_index].unwrap_or(self.active[target_index].lane);
            extra_origins_by_active[target_index].push(commit_index);
            pipes.push(GraphPipe {
                source: Some(commit_index),
                origins: Rc::clone(&self_origin),
                target: Some(self.active[target_index].target),
                has_target: true,
                from: commit_lane,
                to: destination,
                step: PipeStep::Starts,
                color: commit_color,
                coalesced: true,
                is_trunk: false,
            });
            traversed_lanes.insert_span(commit_lane, destination);
            taken_lanes.insert(destination);
            coalesced_lanes.insert(destination);
        }

        let mut started_parents: Vec<usize> = first_parent.into_iter().collect();
        for &secondary_parent in parents.iter().skip(1) {
            if started_parents.contains(&secondary_parent) {
                continue;
            }
            started_parents.push(secondary_parent);

            let (destination, color, coalesced) = if let Some(target_index) =
                self.find_coalesce_target(commit_index, merged_right_pipe, secondary_parent)
            {
                let destination =
                    continuing_destinations[target_index].unwrap_or(self.active[target_index].lane);
                coalesced_lanes.insert(destination);
                extra_origins_by_active[target_index].push(commit_index);
                (destination, self.active[target_index].color, true)
            } else {
                let available = taken_lanes.first_free(&continuing_mask, min_non_trunk_lane);
                let color = self.allocate_color();
                new_starts.push((available, secondary_parent, color, Rc::clone(&self_origin)));
                (available, color, false)
            };

            pipes.push(GraphPipe {
                source: Some(commit_index),
                origins: Rc::clone(&self_origin),
                target: Some(secondary_parent),
                has_target: true,
                from: commit_lane,
                to: destination,
                step: PipeStep::Starts,
                color,
                coalesced,
                is_trunk: false,
            });
            traversed_lanes.insert_span(commit_lane, destination);
            taken_lanes.insert(destination);
        }

        for (index, pipe) in self.active.iter().enumerate() {
            if Some(index) == merged_right_pipe
                || pipe.target == commit_index
                || pipe.lane <= commit_lane
            {
                continue;
            }
            let destination = if reserved_right_straight[index] {
                pipe.lane
            } else {
                compact_right_lane(
                    pipe.lane,
                    (commit_lane + 1).max(min_non_trunk_lane),
                    &taken_lanes,
                    &traversed_lanes,
                )
            };
            continuing_destinations[index] = Some(destination);
            traversed_lanes.insert_span(pipe.lane, destination);
            taken_lanes.insert(destination);
        }

        let mut step = CommitStep {
            commit_index,
            commit_lane,
            is_trunk,
            lane_zero_reserved,
            merged_right_pipe,
            continuing_destinations,
            coalesced_lanes,
            extra_origins_by_active,
            new_starts,
            pipes,
        };
        self.advance_active_pipes(&mut step);
        let mut pipes = step.pipes;

        pipes.sort_by(|left, right| {
            left.to
                .cmp(&right.to)
                .then_with(|| left.step.cmp(&right.step))
        });
        let max_lane = pipes
            .iter()
            .map(|pipe| pipe.right())
            .max()
            .unwrap_or(commit_lane)
            + 1;
        self.graph.lane_count = self.graph.lane_count.max(max_lane);
        self.graph.pipe_sets.push(pipes);
    }

    fn advance_active_pipes(&mut self, step: &mut CommitStep) {
        let commit_index = step.commit_index;
        let commit_lane = step.commit_lane;
        let is_trunk = step.is_trunk;
        let lane_zero_reserved = step.lane_zero_reserved;
        let merged_right_pipe = step.merged_right_pipe;
        let continuing_destinations = &step.continuing_destinations;
        let coalesced_lanes = &step.coalesced_lanes;
        let extra_origins_by_active = &step.extra_origins_by_active;
        let new_starts = std::mem::take(&mut step.new_starts);
        let pipes = &mut step.pipes;

        let mut crossed_horizontally = LaneSet::default();
        for pipe in pipes.iter().filter(|pipe| pipe.from != pipe.to) {
            crossed_horizontally.insert_span(pipe.from, pipe.to);
        }
        for (index, destination) in continuing_destinations.iter().enumerate() {
            if let Some(destination) = (*destination).filter(|&dst| dst != self.active[index].lane)
            {
                crossed_horizontally.insert_span(self.active[index].lane, destination);
            }
        }

        let mut next_slots: Vec<Option<ActivePipe>> = Vec::new();
        let put_slot = |slots: &mut Vec<Option<ActivePipe>>, lane: usize, pipe: ActivePipe| {
            if lane >= slots.len() {
                slots.resize_with(lane + 1, || None);
            }
            slots[lane] = Some(pipe);
        };

        for (index, pipe) in self.active.iter().enumerate() {
            if Some(index) == merged_right_pipe || pipe.target == commit_index {
                continue;
            }
            let destination = continuing_destinations[index].unwrap_or(pipe.lane);
            let next_origins = if extra_origins_by_active[index].is_empty() {
                Rc::clone(&pipe.origins)
            } else {
                merge_origins(&pipe.origins, &extra_origins_by_active[index])
            };
            let enough_remaining = pipe.target >= self.commit_count
                || pipe.target.saturating_sub(commit_index) >= MIN_FADE_REMAINING_SPAN;
            let can_fade_here = pipe.pending_fade
                && pipe.lane == destination
                && !coalesced_lanes.contains(destination)
                && !crossed_horizontally.contains(destination)
                && enough_remaining;

            if can_fade_here {
                pipes.push(GraphPipe {
                    source: pipe.source,
                    origins: Rc::clone(&next_origins),
                    target: Some(pipe.target),
                    has_target: false,
                    from: pipe.lane,
                    to: destination,
                    step: PipeStep::FadeOut,
                    color: pipe.color,
                    coalesced: false,
                    is_trunk: pipe.is_trunk,
                });
                if pipe.target < self.commit_count {
                    self.deferred_fade_ins[pipe.target - 1].push(DeferredFadeIn {
                        source: pipe.source,
                        origins: next_origins,
                        target: pipe.target,
                        color: pipe.color,
                    });
                }
            } else {
                let still_pending_fade = pipe.pending_fade
                    && (pipe.target >= self.commit_count
                        || pipe.target.saturating_sub(commit_index + 1) >= MIN_FADE_REMAINING_SPAN);
                pipes.push(GraphPipe {
                    source: pipe.source,
                    origins: Rc::clone(&next_origins),
                    target: Some(pipe.target),
                    has_target: true,
                    from: pipe.lane,
                    to: destination,
                    step: PipeStep::Continues,
                    color: pipe.color,
                    coalesced: false,
                    is_trunk: pipe.is_trunk,
                });
                put_slot(
                    &mut next_slots,
                    destination,
                    ActivePipe {
                        source: pipe.source,
                        origins: next_origins,
                        target: pipe.target,
                        lane: destination,
                        color: pipe.color,
                        pending_fade: still_pending_fade,
                        is_trunk: pipe.is_trunk,
                    },
                );
            }
        }

        for (lane, target, color, origins) in new_starts {
            let pipe_is_trunk =
                is_trunk && self.trunk.next_index(commit_index) == Some(target) && lane == 0;
            let span = if target < self.commit_count {
                target - commit_index
            } else {
                self.commit_count - 1 - commit_index
            };
            put_slot(
                &mut next_slots,
                lane,
                ActivePipe {
                    source: Some(commit_index),
                    origins,
                    target,
                    lane,
                    color,
                    pending_fade: !pipe_is_trunk && span > self.max_edge_span,
                    is_trunk: pipe_is_trunk,
                },
            );
        }

        let mut merged_deferred: Vec<DeferredFadeIn> = Vec::new();
        for fade_in in std::mem::take(&mut self.deferred_fade_ins[commit_index]) {
            if let Some(existing) = merged_deferred
                .iter_mut()
                .find(|entry| entry.target == fade_in.target)
            {
                existing.origins = merge_origins(&existing.origins, &fade_in.origins);
            } else {
                merged_deferred.push(fade_in);
            }
        }

        let min_fade_in_lane = usize::from(
            (commit_index + 1 < self.commit_count && self.reserves_lane_zero_at(commit_index + 1))
                || lane_zero_reserved,
        );
        for fade_in in merged_deferred {
            if let Some(slot) = next_slots
                .iter_mut()
                .flatten()
                .find(|pipe| !pipe.is_trunk && pipe.target == fade_in.target)
            {
                slot.origins = merge_origins(&slot.origins, &fade_in.origins);
                continue;
            }

            let mut occupied = LaneSet::default();
            occupied.insert(commit_lane);
            for pipe in pipes.iter() {
                occupied.insert_span(pipe.from, pipe.to);
            }
            if min_fade_in_lane > 0 {
                occupied.insert(0);
            }

            let mut candidate = min_fade_in_lane;
            while occupied.contains(candidate)
                || next_slots.get(candidate).and_then(Option::as_ref).is_some()
            {
                candidate += 1;
            }
            pipes.push(GraphPipe {
                source: fade_in.source,
                origins: Rc::clone(&fade_in.origins),
                target: Some(fade_in.target),
                has_target: true,
                from: candidate,
                to: candidate,
                step: PipeStep::FadeIn,
                color: fade_in.color,
                coalesced: false,
                is_trunk: false,
            });
            put_slot(
                &mut next_slots,
                candidate,
                ActivePipe {
                    source: fade_in.source,
                    origins: fade_in.origins,
                    target: fade_in.target,
                    lane: candidate,
                    color: fade_in.color,
                    pending_fade: false,
                    is_trunk: false,
                },
            );
        }

        self.active = next_slots.into_iter().flatten().collect();
    }
}

fn compact_right_lane(
    current_lane: usize,
    lower_bound: usize,
    taken: &LaneSet,
    traversed: &LaneSet,
) -> usize {
    let mut best = current_lane;
    let mut candidate = current_lane;
    while candidate >= lower_bound {
        if candidate != current_lane && (taken.contains(candidate) || traversed.contains(candidate))
        {
            break;
        }
        if candidate == current_lane && taken.contains(candidate) {
            break;
        }
        best = candidate;
        if candidate == lower_bound {
            break;
        }
        candidate -= 1;
    }
    best
}
