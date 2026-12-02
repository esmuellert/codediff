//! Pipe routing and `BoxDrawing` / `BranchDrawing` (`U+F5D0..U+F60D`) glyph lookup.

use std::cmp::Ordering;
use std::rc::Rc;

use super::lanes::{CommitGraph, GraphPipe, LANE_COLOR_COUNT, PipeStep};
use crate::Commit;

pub const DEFAULT_COLOR: u8 = LANE_COLOR_COUNT as u8;
pub const HIGHLIGHT_COLOR: u8 = (LANE_COLOR_COUNT + 1) as u8;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphCell {
    pub node: &'static str,
    pub node_color: u8,
    pub link: &'static str,
    pub link_color: u8,
}

impl Default for GraphCell {
    fn default() -> Self {
        Self::new(" ", DEFAULT_COLOR, " ", DEFAULT_COLOR)
    }
}

impl GraphCell {
    const fn new(node: &'static str, node_color: u8, link: &'static str, link_color: u8) -> Self {
        Self {
            node,
            node_color,
            link,
            link_color,
        }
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
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let (Some(pipes), Some(commit)) = (self.pipe_sets.get(index), commits.get(index)) else {
            return Rc::from([]);
        };
        let selected_index = selected_hash
            .and_then(|hash| commits.iter().position(|entry| entry.hash.as_str() == hash));
        let junctions = build_junctions(
            pipes,
            index,
            self.commit_lanes[index],
            commit.parents.len() > 1,
            selected_index,
            symbol_set,
        );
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
        symbol_set: SymbolSet,
    ) -> Rc<[GraphCell]> {
        let mut tight = self
            .cells(index, commits, selected_hash, symbol_set)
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
        let fade_glyph = match symbol_set {
            SymbolSet::BranchDrawing => "\u{f5d2}",
            SymbolSet::BoxDrawing => "┈",
        };
        let is_merge = commits
            .get(index)
            .is_some_and(|commit| commit.parents.len() > 1);
        let commit_color = tight
            .get(commit_lane)
            .map_or(DEFAULT_COLOR, |cell| cell.node_color);

        tight.truncate(pipe_limit.min(tight.len()));
        let overflow_cell = if commit_lane >= pipe_limit {
            let rescued_dot = match (symbol_set, is_merge) {
                (SymbolSet::BranchDrawing, true) => "\u{f5f3}",
                (SymbolSet::BranchDrawing, false) => "\u{f5f2}",
                (SymbolSet::BoxDrawing, true) => "◎",
                (SymbolSet::BoxDrawing, false) => "○",
            };
            GraphCell::new(fade_glyph, commit_color, rescued_dot, commit_color)
        } else {
            let fade_color = tight
                .last()
                .filter(|cell| cell.link != " ")
                .map_or(DEFAULT_COLOR, |cell| cell.link_color);
            GraphCell::new(fade_glyph, fade_color, " ", DEFAULT_COLOR)
        };
        tight.push(overflow_cell);
        Rc::from(tight)
    }

    pub fn continuation_cells(&self, symbol_set: SymbolSet) -> Rc<[GraphCell]> {
        let Some(max_lane) = self.continuation_pipes.iter().map(|(lane, _)| *lane).max() else {
            return Rc::from([]);
        };
        let glyph = match symbol_set {
            SymbolSet::BranchDrawing => BD_FADE_DOWN,
            SymbolSet::BoxDrawing => "┆",
        };
        let mut out = vec![GraphCell::default(); max_lane + 1];
        for &(lane, color) in &self.continuation_pipes {
            out[lane] = GraphCell::new(glyph, color, " ", DEFAULT_COLOR);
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
    /// Highlighted horizontal pipe paints on top of a straight vertical lane (`──`).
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
    node_color: u8,
    link_color: Option<u8>,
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
            node_color: DEFAULT_COLOR,
            link_color: None,
        }
    }
}

impl LaneJunction {
    fn connect_left(&mut self, color: u8) {
        self.left = true;
        if !self.up.is_present() && !self.down.is_present() {
            self.node_color = color;
        }
    }

    fn connect_right(&mut self, color: u8) {
        self.right = true;
        self.link_color = Some(color);
    }

    fn pass_horizontally(&mut self, color: u8) {
        self.crossing.pass_under();
        self.connect_left(color);
        self.connect_right(color);
    }
}

fn build_junctions(
    pipes: &[GraphPipe],
    commit_index: usize,
    commit_lane: usize,
    is_merge: bool,
    selected_index: Option<usize>,
    symbol_set: SymbolSet,
) -> Vec<LaneJunction> {
    let max_lane = pipes
        .iter()
        .map(|pipe| pipe.right())
        .max()
        .unwrap_or(0)
        .max(commit_lane);
    let mut junctions = vec![LaneJunction::default(); max_lane + 1];

    let commit_color = pipes
        .iter()
        .find(|pipe| pipe.step == PipeStep::Starts && pipe.from == pipe.to)
        .or_else(|| pipes.iter().find(|pipe| pipe.step == PipeStep::Starts))
        .map(|pipe| pipe.color);

    let highlight_selected = commit_index
        .checked_sub(1)
        .is_none_or(|prev| Some(prev) != selected_index)
        || pipes.iter().any(|pipe| {
            pipe.source == selected_index
                && (pipe.step != PipeStep::Terminates || pipe.from != pipe.to)
        });

    let (selected_pipes, normal_pipes): (Vec<_>, Vec<_>) = pipes.iter().partition(|pipe| {
        highlight_selected && selected_index.is_some() && pipe.source == selected_index
    });

    draw_pipe_layer(&mut junctions, &normal_pipes, commit_lane, None);
    if let Some(color) = commit_color
        && normal_pipes
            .iter()
            .any(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        junctions[commit_lane].node_color = color;
    }

    draw_pipe_layer(
        &mut junctions,
        &selected_pipes,
        commit_lane,
        Some(HIGHLIGHT_COLOR),
    );

    if symbol_set == SymbolSet::BranchDrawing {
        for pipe in selected_pipes
            .iter()
            .filter(|pipe| pipe.left() + 1 < pipe.right())
        {
            for junction in &mut junctions[(pipe.left() + 1)..pipe.right()] {
                if junction.center == Center::PassThrough
                    && junction.up == VerticalArm::Straight
                    && junction.down == VerticalArm::Straight
                    && !junction.crossing.has_join()
                    && junction.node_color != HIGHLIGHT_COLOR
                {
                    junction.crossing = Crossing::PassOver;
                    junction.node_color = HIGHLIGHT_COLOR;
                }
            }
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
        junctions[commit_lane].node_color = HIGHLIGHT_COLOR;
    } else if junctions[commit_lane].node_color != HIGHLIGHT_COLOR
        && let Some(color) = commit_color
    {
        junctions[commit_lane].node_color = color;
    }

    junctions
}

fn draw_pipe_layer(
    junctions: &mut [LaneJunction],
    group: &[&GraphPipe],
    commit_lane: usize,
    override_color: Option<u8>,
) {
    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        render_pipe(junctions, pipe, override_color.unwrap_or(pipe.color));
    }

    for pipe in group.iter().filter(|pipe| pipe.step != PipeStep::Starts) {
        let color = override_color.unwrap_or(pipe.color);
        if pipe.step == PipeStep::Terminates && pipe.from == commit_lane && pipe.to == commit_lane {
            if pipe.source.is_some() {
                junctions[commit_lane].up = VerticalArm::Straight;
                if let Some(forced) = override_color {
                    junctions[commit_lane].node_color = forced;
                }
            }
            continue;
        }
        render_pipe(junctions, pipe, color);
        if override_color.is_some() && pipe.to == commit_lane {
            junctions[commit_lane].node_color = color;
        }
    }

    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && pipe.coalesced)
    {
        render_pipe(junctions, pipe, override_color.unwrap_or(pipe.color));
    }
}

fn render_pipe(junctions: &mut [LaneJunction], pipe: &GraphPipe, color: u8) {
    let left = pipe.left();
    let right = pipe.right();
    if left != right {
        for junction in &mut junctions[(left + 1)..right] {
            junction.pass_horizontally(color);
        }
        junctions[left].connect_right(color);
        junctions[right].connect_left(color);
    }

    let destination = &mut junctions[pipe.to];
    match pipe.step {
        PipeStep::FadeOut => {
            destination.center = Center::FadeOut;
            destination.up = VerticalArm::Straight;
            destination.down = VerticalArm::None;
            destination.node_color = color;
        }
        PipeStep::FadeIn => {
            destination.center = Center::FadeIn;
            destination.up = VerticalArm::None;
            destination.down = VerticalArm::Straight;
            destination.node_color = color;
        }
        PipeStep::Starts if pipe.coalesced => {
            if pipe.from > pipe.to {
                destination.crossing.join_from_right();
            } else if pipe.from < pipe.to {
                destination.crossing.join_from_left();
            }
            destination.node_color = color;
        }
        _ => {
            if matches!(pipe.step, PipeStep::Starts | PipeStep::Continues) && pipe.has_target {
                junctions[pipe.to].down = arm_towards(pipe.to, pipe.from);
                junctions[pipe.to].node_color = color;
            }
            if matches!(pipe.step, PipeStep::Terminates | PipeStep::Continues)
                && pipe.source.is_some()
            {
                junctions[pipe.from].up = arm_towards(pipe.from, pipe.to);
                junctions[pipe.from].node_color = color;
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
    let link_color = if link == " " {
        DEFAULT_COLOR
    } else {
        junction.link_color.unwrap_or(junction.node_color)
    };
    GraphCell::new(node, junction.node_color, link, link_color)
}

fn box_glyphs(junction: &LaneJunction) -> (&'static str, &'static str) {
    if matches!(junction.center, Center::FadeOut | Center::FadeIn) {
        return ("┆", if junction.right { "─" } else { " " });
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
