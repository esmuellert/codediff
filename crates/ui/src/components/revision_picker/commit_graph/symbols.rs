//! Pipe routing and `BoxDrawing` / `BranchDrawing` (`U+F5D0..U+F60D`) glyph lookup.

use std::cmp::Ordering;
use std::rc::Rc;

use super::lanes::{CommitGraph, GraphPipe, PipeStep};
use super::spotlight::Spotlight;
use crate::Commit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GraphColor {
    #[default]
    Default,
    Highlight,
    Author(u16),
}

const BD_HORIZ: &str = "\u{f5d0}";
const BD_VERT: &str = "\u{f5d1}";
const BD_FADE_DOWN: &str = "\u{f5d4}";
const BD_FADE_UP: &str = "\u{f5d5}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SymbolSet {
    #[default]
    BoxDrawing,
    BranchDrawing,
}

impl SymbolSet {
    pub fn fade_glyph(self) -> &'static str {
        match self {
            Self::BranchDrawing => "\u{f5d2}",
            Self::BoxDrawing => "┈",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphCell {
    pub node: &'static str,
    pub node_color: GraphColor,
    pub node_dimmed: bool,
    pub link: &'static str,
    pub link_color: GraphColor,
    pub link_dimmed: bool,
}

impl Default for GraphCell {
    fn default() -> Self {
        Self::new(" ", GraphColor::Default, " ", GraphColor::Default)
    }
}

impl GraphCell {
    const fn new(
        node: &'static str,
        node_color: GraphColor,
        link: &'static str,
        link_color: GraphColor,
    ) -> Self {
        Self {
            node,
            node_color,
            node_dimmed: false,
            link,
            link_color,
            link_dimmed: false,
        }
    }

    const fn with_dimming(mut self, node_dimmed: bool, link_dimmed: bool) -> Self {
        self.node_dimmed = node_dimmed;
        self.link_dimmed = link_dimmed;
        self
    }
}

pub fn format_cells(cells: &[GraphCell]) -> String {
    let mut text = String::with_capacity(cells.len() * 6);
    for cell in cells {
        text.push_str(cell.node);
        text.push_str(cell.link);
    }
    text.trim_end().to_owned()
}

impl CommitGraph {
    pub fn cells(
        &self,
        index: usize,
        commits: &[Commit],
        selected_hash: Option<&str>,
        spotlight: &Spotlight,
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let (Some(pipes), Some(commit)) = (self.pipe_sets.get(index), commits.get(index)) else {
            return Rc::from([]);
        };
        let selected_index = selected_hash
            .and_then(|hash| commits.iter().position(|entry| entry.hash.as_str() == hash));
        let junctions =
            self.build_junctions(index, pipes, commit, selected_index, spotlight, symbol_set);
        let mut out: Vec<GraphCell> = junctions
            .iter()
            .map(|junction| resolve_glyphs(junction, symbol_set))
            .collect();
        out.resize(out.len().max(self.lane_count), GraphCell::default());
        Rc::from(out)
    }

    pub fn clipped_cells(
        &self,
        index: usize,
        commits: &[Commit],
        pane_width: u16,
        selected_hash: Option<&str>,
        spotlight: &Spotlight,
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let mut tight = self
            .cells(index, commits, selected_hash, spotlight, symbol_set)
            .to_vec();
        while tight.len() > 1
            && tight
                .last()
                .is_some_and(|cell| cell.node == " " && cell.link == " ")
        {
            tight.pop();
        }

        let cap_columns = usize::from(pane_width / 3).max(6);
        let max_cells = (cap_columns / 2).max(3);
        let commit_lane = self.commit_lanes.get(index).copied().unwrap_or(0);
        if tight.is_empty() || (tight.len() <= max_cells && commit_lane < max_cells) {
            return Rc::from(tight);
        }

        let pipe_limit = max_cells - 1;
        let fade_glyph = symbol_set.fade_glyph();
        let is_merge = commits
            .get(index)
            .is_some_and(|commit| commit.parents.len() > 1);
        let (commit_color, commit_dimmed) = tight
            .get(commit_lane)
            .map_or((GraphColor::Default, false), |cell| {
                (cell.node_color, cell.node_dimmed)
            });

        tight.truncate(pipe_limit.min(tight.len()));
        let overflow_cell = if commit_lane >= pipe_limit {
            let rescued_dot = match (symbol_set, is_merge) {
                (SymbolSet::BranchDrawing, true) => "\u{f5f3}",
                (SymbolSet::BranchDrawing, false) => "\u{f5f2}",
                (SymbolSet::BoxDrawing, true) => "◎",
                (SymbolSet::BoxDrawing, false) => "○",
            };
            GraphCell::new(fade_glyph, commit_color, rescued_dot, commit_color)
                .with_dimming(commit_dimmed, commit_dimmed)
        } else {
            let (fade_color, fade_dimmed) = tight
                .last()
                .filter(|cell| cell.link != " ")
                .map_or((GraphColor::Default, false), |cell| {
                    (cell.link_color, cell.link_dimmed)
                });
            GraphCell::new(fade_glyph, fade_color, " ", GraphColor::Default)
                .with_dimming(fade_dimmed, false)
        };
        tight.push(overflow_cell);
        Rc::from(tight)
    }

    pub fn pass_through_cells(
        &self,
        index: usize,
        commits: &[Commit],
        pane_width: u16,
        selected_hash: Option<&str>,
        spotlight: &Spotlight,
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let Some(pipes) = self.pipe_sets.get(index) else {
            return Rc::from([]);
        };
        let selected_index = selected_hash
            .and_then(|hash| commits.iter().position(|entry| entry.hash.as_str() == hash));
        let vert = match symbol_set {
            SymbolSet::BranchDrawing => BD_VERT,
            SymbolSet::BoxDrawing => "│",
        };
        let cap_columns = usize::from(pane_width / 3).max(6);
        let max_cells = (cap_columns / 2).max(3);
        let mut max_lane = 0usize;
        let mut active_lanes: Vec<(usize, GraphColor, bool)> = Vec::new();
        for pipe in pipes {
            if matches!(pipe.step, PipeStep::Starts | PipeStep::Continues)
                && pipe.has_target
                && !pipe.coalesced
            {
                let is_selected = selected_index.is_some() && pipe.source == selected_index;
                let color = if is_selected {
                    GraphColor::Highlight
                } else {
                    pipe.color
                };
                let dimmed = !is_selected && !spotlight.contains_pipe(index, pipe);
                max_lane = max_lane.max(pipe.to);
                active_lanes.push((pipe.to, color, dimmed));
            }
        }
        if active_lanes.is_empty() {
            return Rc::from([]);
        }
        let len = (max_lane + 1).min(max_cells);
        let mut out = vec![GraphCell::default(); len];
        for (lane, color, dimmed) in active_lanes {
            if lane < len {
                out[lane] = GraphCell::new(vert, color, " ", GraphColor::Default)
                    .with_dimming(dimmed, false);
            }
        }
        Rc::from(out)
    }

    pub fn continuation_cells(
        &self,
        commit_count: usize,
        spotlight: &Spotlight,
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let Some(max_lane) = self.continuation_pipes.iter().map(|pipe| pipe.lane).max() else {
            return Rc::from([]);
        };
        let glyph = match symbol_set {
            SymbolSet::BranchDrawing => BD_FADE_DOWN,
            SymbolSet::BoxDrawing => "┆",
        };
        let mut out = vec![GraphCell::default(); max_lane + 1];
        for pipe in &self.continuation_pipes {
            let dimmed = !spotlight.contains_continuation(commit_count, pipe);
            out[pipe.lane] = GraphCell::new(glyph, pipe.color, " ", GraphColor::Default)
                .with_dimming(dimmed, false);
        }
        Rc::from(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Center {
    #[default]
    PassThrough,
    Commit,
    Merge,
    FadeOut,
    FadeIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum VerticalArm {
    #[default]
    None,
    Straight,
    FromLeft,
    FromRight,
}

impl VerticalArm {
    const fn is_present(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Crossing {
    #[default]
    None,
    /// Horizontal pipe passes across/under a vertical lane (`│─` or diagonal+horizontal glyph).
    PassUnder,
    /// Highlighted or spotlighted horizontal pipe paints on top of a vertical lane (`──`).
    PassOver,
    /// Same-parent branch joins into this vertical lane from the left (`┤`).
    JoinFromLeft,
    /// Same-parent branch joins into this vertical lane from the right (`├`).
    JoinFromRight,
    /// Same-parent branches join into this vertical lane from both sides (`┼`).
    JoinBoth,
    /// Same-parent join shares a cell with a full-width horizontal pass-through (`┼─` / `│─`).
    JoinedPassUnder,
}

impl Crossing {
    fn pass_under(&mut self) {
        *self = match *self {
            Self::None | Self::PassUnder => Self::PassUnder,
            Self::PassOver => Self::PassOver,
            Self::JoinFromLeft | Self::JoinFromRight | Self::JoinBoth | Self::JoinedPassUnder => {
                Self::JoinedPassUnder
            }
        };
    }

    fn join_from_left(&mut self) {
        *self = match *self {
            Self::None | Self::JoinFromLeft => Self::JoinFromLeft,
            Self::JoinFromRight | Self::JoinBoth => Self::JoinBoth,
            Self::PassUnder | Self::PassOver | Self::JoinedPassUnder => Self::JoinedPassUnder,
        };
    }

    fn join_from_right(&mut self) {
        *self = match *self {
            Self::None | Self::JoinFromRight => Self::JoinFromRight,
            Self::JoinFromLeft | Self::JoinBoth => Self::JoinBoth,
            Self::PassUnder | Self::PassOver | Self::JoinedPassUnder => Self::JoinedPassUnder,
        };
    }

    const fn passes_across(self) -> bool {
        matches!(
            self,
            Self::PassUnder | Self::PassOver | Self::JoinedPassUnder
        )
    }

    const fn has_join(self) -> bool {
        matches!(
            self,
            Self::JoinFromLeft | Self::JoinFromRight | Self::JoinBoth | Self::JoinedPassUnder
        )
    }
}

#[derive(Debug, Clone, Copy)]
struct LaneJunction {
    center: Center,
    up: VerticalArm,
    down: VerticalArm,
    left: bool,
    right: bool,
    crossing: Crossing,
    node_color: GraphColor,
    node_dimmed: bool,
    link_color: Option<GraphColor>,
    link_dimmed: bool,
}

impl Default for LaneJunction {
    fn default() -> Self {
        Self {
            center: Center::PassThrough,
            up: VerticalArm::None,
            down: VerticalArm::None,
            left: false,
            right: false,
            crossing: Crossing::None,
            node_color: GraphColor::Default,
            node_dimmed: false,
            link_color: None,
            link_dimmed: false,
        }
    }
}

impl LaneJunction {
    fn connect_left(&mut self, color: GraphColor, dimmed: bool) {
        self.left = true;
        if !self.up.is_present() && !self.down.is_present() {
            self.node_color = color;
            self.node_dimmed = dimmed;
        }
    }

    fn connect_right(&mut self, color: GraphColor, dimmed: bool) {
        self.right = true;
        self.link_color = Some(color);
        self.link_dimmed = dimmed;
    }

    fn pass_horizontally(&mut self, color: GraphColor, dimmed: bool) {
        self.crossing.pass_under();
        self.connect_left(color, dimmed);
        self.connect_right(color, dimmed);
    }
}

impl CommitGraph {
    fn build_junctions(
        &self,
        commit_index: usize,
        pipes: &[GraphPipe],
        commit: &Commit,
        selected_index: Option<usize>,
        spotlight: &Spotlight,
        symbol_set: SymbolSet,
    ) -> Vec<LaneJunction> {
        let commit_lane = self.commit_lanes[commit_index];
        let is_merge = commit.parents.len() > 1;
        let commit_author_color = self
            .commit_colors
            .get(commit_index)
            .copied()
            .unwrap_or(GraphColor::Default);
        let max_lane = pipes
            .iter()
            .map(GraphPipe::right)
            .max()
            .unwrap_or(0)
            .max(commit_lane);
        let mut junctions = vec![LaneJunction::default(); max_lane + 1];
        let commit_lit = spotlight.contains_commit(commit_index);

        let highlight_selected = commit_index
            .checked_sub(1)
            .is_none_or(|prev| Some(prev) != selected_index)
            || pipes.iter().any(|pipe| {
                pipe.source == selected_index
                    && (pipe.step != PipeStep::Terminates || pipe.from != pipe.to)
            });

        let is_selected_pipe = |pipe: &GraphPipe| {
            highlight_selected && selected_index.is_some() && pipe.source == selected_index
        };

        let mut dimmed_pipes = Vec::new();
        let mut active_pipes = Vec::new();
        let mut selected_pipes = Vec::new();
        for pipe in pipes {
            if is_selected_pipe(pipe) {
                selected_pipes.push(pipe);
            } else if spotlight.contains_pipe(commit_index, pipe) {
                active_pipes.push(pipe);
            } else {
                dimmed_pipes.push(pipe);
            }
        }

        draw_pipe_layer(&mut junctions, &dimmed_pipes, commit_lane, None, true);
        draw_pipe_layer(&mut junctions, &active_pipes, commit_lane, None, false);

        draw_pipe_layer(
            &mut junctions,
            &selected_pipes,
            commit_lane,
            Some(GraphColor::Highlight),
            false,
        );

        if spotlight.is_active() {
            for pipe in active_pipes
                .iter()
                .filter(|pipe| pipe.left() + 1 < pipe.right())
            {
                elevate_crossing_pipe(&mut junctions, pipe, pipe.color);
            }
        }

        for pipe in selected_pipes
            .iter()
            .filter(|pipe| pipe.left() + 1 < pipe.right())
        {
            if symbol_set == SymbolSet::BranchDrawing || spotlight.is_active() {
                elevate_crossing_pipe(&mut junctions, pipe, GraphColor::Highlight);
            }
        }

        let has_downward_pipe = pipes.iter().any(|pipe| {
            matches!(pipe.step, PipeStep::Starts | PipeStep::Continues)
                && pipe.has_target
                && !pipe.coalesced
                && pipe.to == commit_lane
        });
        if !has_downward_pipe {
            junctions[commit_lane].down = VerticalArm::None;
        }

        junctions[commit_lane].center = if is_merge {
            Center::Merge
        } else {
            Center::Commit
        };
        if selected_index == Some(commit_index) {
            junctions[commit_lane].node_color = GraphColor::Highlight;
            junctions[commit_lane].node_dimmed = false;
        } else if junctions[commit_lane].node_color != GraphColor::Highlight {
            junctions[commit_lane].node_color = commit_author_color;
            junctions[commit_lane].node_dimmed = !commit_lit;
        }

        junctions
    }
}

fn elevate_crossing_pipe(junctions: &mut [LaneJunction], pipe: &GraphPipe, color: GraphColor) {
    for junction in &mut junctions[(pipe.left() + 1)..pipe.right()] {
        let can_paint_over = junction.center == Center::PassThrough
            && junction.up == VerticalArm::Straight
            && junction.down == VerticalArm::Straight
            && !junction.crossing.has_join()
            && (junction.node_dimmed
                || (color == GraphColor::Highlight
                    && junction.node_color != GraphColor::Highlight));
        if can_paint_over {
            junction.crossing = Crossing::PassOver;
            junction.node_color = color;
            junction.node_dimmed = false;
        }
    }
}

fn draw_pipe_layer(
    junctions: &mut [LaneJunction],
    group: &[&GraphPipe],
    commit_lane: usize,
    override_color: Option<GraphColor>,
    dimmed: bool,
) {
    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        render_pipe(
            junctions,
            pipe,
            override_color.unwrap_or(pipe.color),
            dimmed,
        );
    }

    for pipe in group.iter().filter(|pipe| pipe.step != PipeStep::Starts) {
        let color = override_color.unwrap_or(pipe.color);
        if pipe.step == PipeStep::Terminates && pipe.from == commit_lane && pipe.to == commit_lane {
            if pipe.source.is_some() {
                junctions[commit_lane].up = VerticalArm::Straight;
                if let Some(forced) = override_color {
                    junctions[commit_lane].node_color = forced;
                    junctions[commit_lane].node_dimmed = dimmed;
                }
            }
            continue;
        }
        render_pipe(junctions, pipe, color, dimmed);
        if override_color.is_some() && pipe.to == commit_lane {
            junctions[commit_lane].node_color = color;
            junctions[commit_lane].node_dimmed = dimmed;
        }
    }

    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && pipe.coalesced)
    {
        render_pipe(
            junctions,
            pipe,
            override_color.unwrap_or(pipe.color),
            dimmed,
        );
    }
}

fn render_pipe(junctions: &mut [LaneJunction], pipe: &GraphPipe, color: GraphColor, dimmed: bool) {
    let left = pipe.left();
    let right = pipe.right();
    if left != right {
        for junction in &mut junctions[(left + 1)..right] {
            junction.pass_horizontally(color, dimmed);
        }
        junctions[left].connect_right(color, dimmed);
        junctions[right].connect_left(color, dimmed);
    }

    let destination = &mut junctions[pipe.to];
    match pipe.step {
        PipeStep::FadeOut => {
            destination.center = Center::FadeOut;
            destination.up = VerticalArm::Straight;
            destination.down = VerticalArm::None;
            destination.node_color = color;
            destination.node_dimmed = dimmed;
        }
        PipeStep::FadeIn => {
            destination.center = Center::FadeIn;
            destination.up = VerticalArm::None;
            destination.down = VerticalArm::Straight;
            destination.node_color = color;
            destination.node_dimmed = dimmed;
        }
        PipeStep::Starts if pipe.coalesced => {
            if pipe.from > pipe.to {
                destination.crossing.join_from_right();
            } else if pipe.from < pipe.to {
                destination.crossing.join_from_left();
            }
            if !dimmed || !destination.up.is_present() {
                destination.node_color = color;
                destination.node_dimmed = dimmed;
            }
        }
        _ => {
            if matches!(pipe.step, PipeStep::Starts | PipeStep::Continues) && pipe.has_target {
                junctions[pipe.to].down = arm_towards(pipe.to, pipe.from);
                junctions[pipe.to].node_color = color;
                junctions[pipe.to].node_dimmed = dimmed;
            }
            if matches!(pipe.step, PipeStep::Terminates | PipeStep::Continues)
                && pipe.source.is_some()
            {
                junctions[pipe.from].up = arm_towards(pipe.from, pipe.to);
                junctions[pipe.from].node_color = color;
                junctions[pipe.from].node_dimmed = dimmed;
            }
        }
    }
}

fn arm_towards(lane: usize, connected_lane: usize) -> VerticalArm {
    match connected_lane.cmp(&lane) {
        Ordering::Less => VerticalArm::FromLeft,
        Ordering::Equal => VerticalArm::Straight,
        Ordering::Greater => VerticalArm::FromRight,
    }
}

fn resolve_glyphs(junction: &LaneJunction, symbol_set: SymbolSet) -> GraphCell {
    let (node, link) = match symbol_set {
        SymbolSet::BoxDrawing => box_glyphs(junction),
        SymbolSet::BranchDrawing => branch_glyphs(junction),
    };
    let (link_color, link_dimmed) = if link == " " {
        (GraphColor::Default, false)
    } else if let Some(color) = junction.link_color {
        (color, junction.link_dimmed)
    } else {
        (junction.node_color, junction.node_dimmed)
    };
    let node_dimmed = if node == " " {
        false
    } else {
        junction.node_dimmed
    };
    GraphCell::new(node, junction.node_color, link, link_color)
        .with_dimming(node_dimmed, link_dimmed)
}

fn box_glyphs(junction: &LaneJunction) -> (&'static str, &'static str) {
    if matches!(junction.center, Center::FadeOut | Center::FadeIn) {
        return ("┆", if junction.right { "─" } else { " " });
    }
    if junction.center == Center::PassThrough && junction.crossing == Crossing::PassOver {
        return ("─", if junction.right { "─" } else { " " });
    }
    let (node, link) = box_junction_glyphs(junction);
    match junction.center {
        Center::Commit => ("○", link),
        Center::Merge => ("◎", link),
        _ => (node, link),
    }
}

fn branch_glyphs(junction: &LaneJunction) -> (&'static str, &'static str) {
    let link = if junction.right { BD_HORIZ } else { " " };

    match junction.center {
        Center::FadeOut => return (BD_FADE_DOWN, link),
        Center::FadeIn => return (BD_FADE_UP, link),
        Center::Commit | Center::Merge => {
            return (branch_commit_glyph(junction), link);
        }
        Center::PassThrough => {}
    }

    if junction.crossing == Crossing::PassOver {
        return (BD_HORIZ, link);
    }

    if junction.up == VerticalArm::Straight && junction.down == VerticalArm::Straight {
        let node = match junction.crossing {
            Crossing::JoinBoth => "\u{f5e6}",
            Crossing::JoinFromRight => "\u{f5db}",
            Crossing::JoinFromLeft => "\u{f5de}",
            _ => BD_VERT,
        };
        return (node, link);
    }

    let passes_across = junction.crossing.passes_across();
    let is_fork = junction.crossing == Crossing::JoinBoth
        || (junction.down == VerticalArm::FromRight && junction.left && !passes_across)
        || (junction.down == VerticalArm::FromLeft && junction.right && !passes_across);
    if !junction.up.is_present() && junction.down.is_present() && is_fork {
        return ("\u{f5e2}", link);
    }

    let fallback = plain_box_glyphs(junction).0;
    let node =
        branch_connection_glyph(junction.up, junction.down, passes_across).unwrap_or(fallback);
    (node, link)
}

const fn branch_commit_glyph(junction: &LaneJunction) -> &'static str {
    const GLYPHS: [&str; 32] = [
        "\u{f5ee}", "\u{f5ef}", "\u{f5f0}", "\u{f5f1}", "\u{f5f2}", "\u{f5f3}", "\u{f5f4}",
        "\u{f5f5}", "\u{f5f6}", "\u{f5f7}", "\u{f5fc}", "\u{f5fd}", "\u{f5fe}", "\u{f5ff}",
        "\u{f608}", "\u{f609}", "\u{f5f8}", "\u{f5f9}", "\u{f600}", "\u{f601}", "\u{f602}",
        "\u{f603}", "\u{f60a}", "\u{f60b}", "\u{f5fa}", "\u{f5fb}", "\u{f604}", "\u{f605}",
        "\u{f606}", "\u{f607}", "\u{f60c}", "\u{f60d}",
    ];
    let outline = matches!(junction.center, Center::Merge);
    let index = ((junction.up.is_present() as usize) << 4)
        | ((junction.down.is_present() as usize) << 3)
        | ((junction.left as usize) << 2)
        | ((junction.right as usize) << 1)
        | (outline as usize);
    GLYPHS[index]
}

const fn branch_connection_glyph(
    up: VerticalArm,
    down: VerticalArm,
    passes_across: bool,
) -> Option<&'static str> {
    match (up, down, passes_across) {
        (VerticalArm::None, VerticalArm::None, false) => Some(" "),
        (VerticalArm::None, VerticalArm::None, true) => Some(BD_HORIZ),
        (VerticalArm::Straight, VerticalArm::Straight, _) => Some(BD_VERT),
        (VerticalArm::FromLeft, VerticalArm::None, false) => Some("\u{f5d9}"),
        (VerticalArm::FromRight, VerticalArm::None, false) => Some("\u{f5d8}"),
        (VerticalArm::None, VerticalArm::FromLeft, false) => Some("\u{f5d7}"),
        (VerticalArm::None, VerticalArm::FromRight, false) => Some("\u{f5d6}"),
        (VerticalArm::FromLeft, VerticalArm::None, true) => Some("\u{f5e3}"),
        (VerticalArm::FromRight, VerticalArm::None, true) => Some("\u{f5e4}"),
        (VerticalArm::None, VerticalArm::FromLeft, true) => Some("\u{f5e0}"),
        (VerticalArm::None, VerticalArm::FromRight, true) => Some("\u{f5e1}"),
        (VerticalArm::FromLeft, VerticalArm::FromLeft, false) => Some("\u{f5df}"),
        (VerticalArm::FromRight, VerticalArm::FromRight, false) => Some("\u{f5dc}"),
        (VerticalArm::FromLeft, VerticalArm::FromLeft, true) => Some("\u{f5e8}"),
        (VerticalArm::FromRight, VerticalArm::FromRight, true) => Some("\u{f5e9}"),
        (VerticalArm::FromLeft, VerticalArm::FromRight, true) => Some("\u{f5ec}"),
        (VerticalArm::FromRight, VerticalArm::FromLeft, true) => Some("\u{f5ed}"),
        (VerticalArm::Straight, VerticalArm::FromRight, false) => Some("\u{f5db}"),
        (VerticalArm::Straight, VerticalArm::FromLeft, false) => Some("\u{f5de}"),
        (VerticalArm::FromRight, VerticalArm::Straight, false) => Some("\u{f5da}"),
        (VerticalArm::FromLeft, VerticalArm::Straight, false) => Some("\u{f5dd}"),
        _ => None,
    }
}

const fn box_junction_glyphs(junction: &LaneJunction) -> (&'static str, &'static str) {
    if junction.up.is_present() && junction.down.is_present() {
        match (junction.left, junction.right, junction.crossing) {
            (false, true, Crossing::JoinFromRight) => return ("├", "─"),
            (true, false, Crossing::JoinFromLeft) => return ("┤", " "),
            (true, true, crossing) if crossing.has_join() => return ("┼", "─"),
            _ => {}
        }
    }
    plain_box_glyphs(junction)
}

const fn plain_box_glyphs(junction: &LaneJunction) -> (&'static str, &'static str) {
    match (
        junction.up.is_present(),
        junction.down.is_present(),
        junction.left,
        junction.right,
    ) {
        (true, true, _, true) => ("│", "─"),
        (true, true, _, false) => ("│", " "),
        (true, false, true, true) => ("┴", "─"),
        (true, false, true, false) => ("╯", " "),
        (true, false, false, true) => ("╰", "─"),
        (true, false, false, false) => ("╵", " "),
        (false, true, true, true) => ("┬", "─"),
        (false, true, true, false) => ("╮", " "),
        (false, true, false, true) => ("╭", "─"),
        (false, true, false, false) => ("╷", " "),
        (false, false, true, true) => ("─", "─"),
        (false, false, true, false) => ("─", " "),
        (false, false, false, true) => ("╶", "─"),
        (false, false, false, false) => (" ", " "),
    }
}
