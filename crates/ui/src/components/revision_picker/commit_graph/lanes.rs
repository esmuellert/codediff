//! Compact topological lane assignment, same-parent coalescing, and long-edge elision.

use std::collections::HashMap;

use super::trunk::Trunk;
use crate::Commit;

pub const LANE_COLOUR_COUNT: usize = 6;
pub const LONG_EDGE_THRESHOLD: usize = 30;
const MIN_FADE_REMAINING_ROWS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PipeStep {
    Terminates = 0,
    FadeOut = 1,
    Starts = 2,
    Continues = 3,
    FadeIn = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct GraphPipe {
    pub(super) source_row: Option<usize>,
    pub(super) has_target: bool,
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) step: PipeStep,
    pub(super) colour: u8,
    pub(super) coalesced: bool,
}

impl GraphPipe {
    pub(super) fn left(self) -> usize {
        self.from.min(self.to)
    }

    pub(super) fn right(self) -> usize {
        self.from.max(self.to)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActivePipe {
    source_row: Option<usize>,
    target_row: usize,
    lane: usize,
    colour: u8,
    pending_fade: bool,
    is_trunk: bool,
}

#[derive(Debug, Clone, Copy)]
struct Reentry {
    source_row: Option<usize>,
    target_row: usize,
    colour: u8,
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
pub struct Graph {
    pub(super) lane_count: usize,
    pub(super) pipe_sets: Vec<Vec<GraphPipe>>,
    pub(super) commit_positions: Vec<usize>,
    pub(super) boundary_pipes: Vec<(usize, u8)>,
}

impl Graph {
    pub fn lane_count(&self) -> usize {
        self.lane_count
    }

    pub fn commit_position(&self, index: usize) -> Option<usize> {
        self.commit_positions.get(index).copied()
    }

    pub fn has_boundary_row(&self) -> bool {
        !self.boundary_pipes.is_empty()
    }
}

pub fn graph(commits: &[Commit]) -> Graph {
    graph_with_threshold(commits, LONG_EDGE_THRESHOLD)
}

pub fn graph_with_threshold(commits: &[Commit], long_edge_threshold: usize) -> Graph {
    if commits.is_empty() {
        return Graph::default();
    }

    let mut commit_ids: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(index, commit)| (commit.hash.as_str(), index))
        .collect();
    let trunk = Trunk::compute(commits, &commit_ids);

    let mut next_id = commits.len();
    let parent_rows: Vec<Vec<usize>> = commits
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
        .root_row
        .is_some_and(|root| root > 0 && root <= long_edge_threshold);
    let initial_on_lane_zero = !reserve_from_top;
    let initial_is_trunk = trunk.root_row == Some(0);
    let initial_colour = if trunk.root_row.is_some() {
        u8::from(!initial_is_trunk)
    } else {
        0
    };
    let initial_pipe = ActivePipe {
        source_row: None,
        target_row: 0,
        lane: usize::from(!initial_on_lane_zero),
        colour: initial_colour,
        pending_fade: false,
        is_trunk: initial_is_trunk,
    };

    let mut builder = GraphBuilder {
        commit_count: commits.len(),
        parent_rows: &parent_rows,
        trunk: &trunk,
        long_edge_threshold,
        next_colour: 2 - usize::from(initial_on_lane_zero),
        active: vec![initial_pipe],
        reentries: vec![Vec::new(); commits.len()],
        graph: Graph::default(),
    };

    for row in 0..commits.len() {
        builder.step_row(row);
    }

    builder.graph.boundary_pipes = builder
        .active
        .into_iter()
        .map(|pipe| (pipe.lane, pipe.colour))
        .collect();
    builder.graph
}

struct RowStep {
    row: usize,
    commit_lane: usize,
    is_trunk: bool,
    lane_zero_reserved: bool,
    absorbed_right: Option<usize>,
    continuing_destinations: Vec<Option<usize>>,
    coalesced_lanes: LaneSet,
    new_starts: Vec<(usize, usize, u8)>,
    row_pipes: Vec<GraphPipe>,
}

struct GraphBuilder<'a> {
    commit_count: usize,
    parent_rows: &'a [Vec<usize>],
    trunk: &'a Trunk,
    long_edge_threshold: usize,
    next_colour: usize,
    active: Vec<ActivePipe>,
    reentries: Vec<Vec<Reentry>>,
    graph: Graph,
}

impl<'a> GraphBuilder<'a> {
    fn allocate_colour(&mut self) -> u8 {
        let colour = (self.next_colour % LANE_COLOUR_COUNT) as u8;
        self.next_colour += 1;
        colour
    }

    fn reserves_lane_zero_at(&self, row: usize) -> bool {
        let within_horizon = self
            .trunk
            .root_row
            .is_some_and(|root| row < root && (root - row) <= self.long_edge_threshold);
        within_horizon || self.active.iter().any(|pipe| pipe.is_trunk) || self.trunk.contains(row)
    }

    fn select_commit_lane(&mut self, row: usize, is_trunk: bool, min_lane: usize) -> (usize, u8) {
        if is_trunk && Some(row) == self.trunk.root_row {
            return (0, 0);
        }

        let incoming = self
            .active
            .iter()
            .find(|pipe| pipe.target_row == row && pipe.is_trunk)
            .or_else(|| {
                self.active
                    .iter()
                    .find(|pipe| pipe.target_row == row && pipe.lane >= min_lane)
            });
        if let Some(pipe) = incoming {
            let colour = if is_trunk { 0 } else { pipe.colour };
            return (pipe.lane, colour);
        }

        let colour = if is_trunk {
            0
        } else if let Some(displaced) = self.active.iter().find(|pipe| pipe.target_row == row) {
            displaced.colour
        } else {
            self.allocate_colour()
        };
        let next_lane = self
            .active
            .iter()
            .map(|pipe| pipe.lane + 1)
            .max()
            .unwrap_or(min_lane)
            .max(min_lane);
        (next_lane, colour)
    }

    fn ordered_parents(&self, row: usize, is_trunk: bool) -> Vec<usize> {
        let mut parents = self.parent_rows[row].clone();
        if let Some(trunk_next) = is_trunk.then(|| self.trunk.next_row(row)).flatten()
            && let Some(index) = parents
                .iter()
                .position(|&parent| parent == trunk_next)
                .filter(|&index| index != 0)
        {
            let trunk_parent = parents.remove(index);
            parents.insert(0, trunk_parent);
        }
        parents
    }

    fn find_coalesce_target(
        &self,
        row: usize,
        skip_index: Option<usize>,
        target_parent: usize,
    ) -> Option<usize> {
        self.active.iter().enumerate().find_map(|(index, pipe)| {
            (Some(index) != skip_index
                && pipe.target_row != row
                && !pipe.pending_fade
                && !pipe.is_trunk
                && pipe.target_row == target_parent)
                .then_some(index)
        })
    }

    fn step_row(&mut self, row: usize) {
        let is_trunk = self.trunk.contains(row);
        let lane_zero_reserved = self.reserves_lane_zero_at(row);
        let min_non_trunk_lane = usize::from(lane_zero_reserved);

        let (commit_lane, commit_colour) =
            self.select_commit_lane(row, is_trunk, min_non_trunk_lane);
        self.graph.commit_positions.push(commit_lane);

        let parents = self.ordered_parents(row, is_trunk);
        let first_parent = parents.first().copied();
        let mut first_coalesce = first_parent
            .filter(|_| !is_trunk)
            .and_then(|target| self.find_coalesce_target(row, None, target));
        let absorbed_right = first_coalesce.filter(|&index| self.active[index].lane > commit_lane);
        if absorbed_right.is_some() {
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
            if pipe.target_row != row && Some(index) != absorbed_right {
                continuing_mask.insert(pipe.lane);
            }
        }

        let mut row_pipes = Vec::new();
        let mut new_starts = Vec::new();
        if first_parent.is_none() {
            row_pipes.push(GraphPipe {
                source_row: Some(row),
                has_target: false,
                from: commit_lane,
                to: commit_lane,
                step: PipeStep::Starts,
                colour: commit_colour,
                coalesced: false,
            });
        } else if first_coalesce.is_none()
            && let Some(target_row) = first_parent
        {
            row_pipes.push(GraphPipe {
                source_row: Some(row),
                has_target: true,
                from: commit_lane,
                to: commit_lane,
                step: PipeStep::Starts,
                colour: commit_colour,
                coalesced: false,
            });
            taken_lanes.insert(commit_lane);
            traversed_lanes.insert(commit_lane);
            new_starts.push((commit_lane, target_row, commit_colour));

            if let Some(absorbed) = absorbed_right.map(|index| self.active[index]) {
                row_pipes.push(GraphPipe {
                    source_row: absorbed.source_row,
                    has_target: false,
                    from: absorbed.lane,
                    to: commit_lane,
                    step: PipeStep::Terminates,
                    colour: absorbed.colour,
                    coalesced: false,
                });
                traversed_lanes.insert_span(absorbed.lane, commit_lane);
                taken_lanes.insert(commit_lane);
            }
        }

        let mut continuing_destinations = vec![None; self.active.len()];
        for (index, &pipe) in self.active.iter().enumerate() {
            if Some(index) == absorbed_right {
                continue;
            }
            if pipe.target_row == row {
                row_pipes.push(GraphPipe {
                    source_row: pipe.source_row,
                    has_target: false,
                    from: pipe.lane,
                    to: commit_lane,
                    step: PipeStep::Terminates,
                    colour: pipe.colour,
                    coalesced: false,
                });
                traversed_lanes.insert_span(pipe.lane, commit_lane);
                taken_lanes.insert(commit_lane);
            } else if pipe.lane < commit_lane || (is_trunk && commit_lane == 0 && pipe.lane == 0) {
                let keep_straight = pipe.lane >= min_non_trunk_lane
                    && (pipe.pending_fade || parents.contains(&pipe.target_row))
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
        for (index, &pipe) in self.active.iter().enumerate() {
            if Some(index) != absorbed_right
                && pipe.target_row != row
                && pipe.lane > commit_lane
                && (pipe.pending_fade || parents.contains(&pipe.target_row))
                && !taken_lanes.contains(pipe.lane)
            {
                reserved_right_straight[index] = true;
                taken_lanes.insert(pipe.lane);
            }
        }

        if let Some(target_index) = first_coalesce {
            let destination =
                continuing_destinations[target_index].unwrap_or(self.active[target_index].lane);
            row_pipes.push(GraphPipe {
                source_row: Some(row),
                has_target: true,
                from: commit_lane,
                to: destination,
                step: PipeStep::Starts,
                colour: commit_colour,
                coalesced: true,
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

            let (destination, colour, coalesced) = if let Some(target_index) =
                self.find_coalesce_target(row, absorbed_right, secondary_parent)
            {
                let destination =
                    continuing_destinations[target_index].unwrap_or(self.active[target_index].lane);
                coalesced_lanes.insert(destination);
                (destination, self.active[target_index].colour, true)
            } else {
                let available = taken_lanes.first_free(&continuing_mask, min_non_trunk_lane);
                let colour = self.allocate_colour();
                new_starts.push((available, secondary_parent, colour));
                (available, colour, false)
            };

            row_pipes.push(GraphPipe {
                source_row: Some(row),
                has_target: true,
                from: commit_lane,
                to: destination,
                step: PipeStep::Starts,
                colour,
                coalesced,
            });
            traversed_lanes.insert_span(commit_lane, destination);
            taken_lanes.insert(destination);
        }

        for (index, &pipe) in self.active.iter().enumerate() {
            if Some(index) == absorbed_right || pipe.target_row == row || pipe.lane <= commit_lane {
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

        let mut step = RowStep {
            row,
            commit_lane,
            is_trunk,
            lane_zero_reserved,
            absorbed_right,
            continuing_destinations,
            coalesced_lanes,
            new_starts,
            row_pipes,
        };
        self.advance_active_pipes(&mut step);
        let mut row_pipes = step.row_pipes;

        row_pipes.sort_by(|left, right| {
            left.to
                .cmp(&right.to)
                .then_with(|| left.step.cmp(&right.step))
        });
        let row_max_lane = row_pipes
            .iter()
            .map(|pipe| pipe.right())
            .max()
            .unwrap_or(commit_lane)
            + 1;
        self.graph.lane_count = self.graph.lane_count.max(row_max_lane);
        self.graph.pipe_sets.push(row_pipes);
    }

    fn advance_active_pipes(&mut self, step: &mut RowStep) {
        let row = step.row;
        let commit_lane = step.commit_lane;
        let is_trunk = step.is_trunk;
        let lane_zero_reserved = step.lane_zero_reserved;
        let absorbed_right = step.absorbed_right;
        let continuing_destinations = &step.continuing_destinations;
        let coalesced_lanes = &step.coalesced_lanes;
        let new_starts = std::mem::take(&mut step.new_starts);
        let row_pipes = &mut step.row_pipes;
        let mut crossed_horizontally = LaneSet::default();
        for pipe in row_pipes.iter().filter(|pipe| pipe.from != pipe.to) {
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

        for (index, &pipe) in self.active.iter().enumerate() {
            if Some(index) == absorbed_right || pipe.target_row == row {
                continue;
            }
            let destination = continuing_destinations[index].unwrap_or(pipe.lane);
            let enough_remaining = pipe.target_row >= self.commit_count
                || pipe.target_row.saturating_sub(row) >= MIN_FADE_REMAINING_ROWS;
            let can_fade_here = pipe.pending_fade
                && pipe.lane == destination
                && !coalesced_lanes.contains(destination)
                && !crossed_horizontally.contains(destination)
                && enough_remaining;

            if can_fade_here {
                row_pipes.push(GraphPipe {
                    source_row: pipe.source_row,
                    has_target: false,
                    from: pipe.lane,
                    to: destination,
                    step: PipeStep::FadeOut,
                    colour: pipe.colour,
                    coalesced: false,
                });
                if pipe.target_row < self.commit_count {
                    self.reentries[pipe.target_row - 1].push(Reentry {
                        source_row: pipe.source_row,
                        target_row: pipe.target_row,
                        colour: pipe.colour,
                    });
                }
            } else {
                let still_pending_fade = pipe.pending_fade
                    && (pipe.target_row >= self.commit_count
                        || pipe.target_row.saturating_sub(row + 1) >= MIN_FADE_REMAINING_ROWS);
                row_pipes.push(GraphPipe {
                    source_row: pipe.source_row,
                    has_target: true,
                    from: pipe.lane,
                    to: destination,
                    step: PipeStep::Continues,
                    colour: pipe.colour,
                    coalesced: false,
                });
                put_slot(
                    &mut next_slots,
                    destination,
                    ActivePipe {
                        source_row: pipe.source_row,
                        target_row: pipe.target_row,
                        lane: destination,
                        colour: pipe.colour,
                        pending_fade: still_pending_fade,
                        is_trunk: pipe.is_trunk,
                    },
                );
            }
        }

        for (lane, target_row, colour) in new_starts {
            let pipe_is_trunk =
                is_trunk && self.trunk.next_row(row) == Some(target_row) && lane == 0;
            let span = if target_row < self.commit_count {
                target_row - row
            } else {
                self.commit_count - 1 - row
            };
            put_slot(
                &mut next_slots,
                lane,
                ActivePipe {
                    source_row: Some(row),
                    target_row,
                    lane,
                    colour,
                    pending_fade: !pipe_is_trunk && span > self.long_edge_threshold,
                    is_trunk: pipe_is_trunk,
                },
            );
        }

        let min_reentry_lane = usize::from(
            (row + 1 < self.commit_count && self.reserves_lane_zero_at(row + 1))
                || lane_zero_reserved,
        );
        let mut seen_targets = Vec::new();
        for reentry in std::mem::take(&mut self.reentries[row]) {
            if seen_targets.contains(&reentry.target_row) {
                continue;
            }
            seen_targets.push(reentry.target_row);

            let mut occupied = LaneSet::default();
            occupied.insert(commit_lane);
            for pipe in row_pipes.iter() {
                occupied.insert_span(pipe.from, pipe.to);
            }
            if min_reentry_lane > 0 {
                occupied.insert(0);
            }

            let mut candidate = min_reentry_lane;
            while occupied.contains(candidate)
                || next_slots.get(candidate).and_then(Option::as_ref).is_some()
            {
                candidate += 1;
            }
            row_pipes.push(GraphPipe {
                source_row: reentry.source_row,
                has_target: true,
                from: candidate,
                to: candidate,
                step: PipeStep::FadeIn,
                colour: reentry.colour,
                coalesced: false,
            });
            put_slot(
                &mut next_slots,
                candidate,
                ActivePipe {
                    source_row: reentry.source_row,
                    target_row: reentry.target_row,
                    lane: candidate,
                    colour: reentry.colour,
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
