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
        let routed = route_cells(
            pipes,
            index,
            self.commit_lanes[index],
            commit.parents.len() > 1,
            selected_index,
            symbol_set,
        );
        let mut out: Vec<GraphCell> = routed
            .iter()
            .map(|cell| resolve_cell(cell, symbol_set))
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
enum Marker {
    #[default]
    Connection,
    Commit,
    Merge,
    FadeOut,
    FadeIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Vertical {
    #[default]
    None,
    Straight,
    ToLeft,
    ToRight,
}

#[derive(Debug, Clone, Copy)]
struct RoutedCell {
    up: Vertical,
    down: Vertical,
    left: bool,
    right: bool,
    horizontal: bool,
    horizontal_on_top: bool,
    coalesced_left: bool,
    coalesced_right: bool,
    marker: Marker,
    color: u8,
    right_color: Option<u8>,
}

impl Default for RoutedCell {
    fn default() -> Self {
        Self {
            up: Vertical::None,
            down: Vertical::None,
            left: false,
            right: false,
            horizontal: false,
            horizontal_on_top: false,
            coalesced_left: false,
            coalesced_right: false,
            marker: Marker::Connection,
            color: DEFAULT_COLOR,
            right_color: None,
        }
    }
}

impl RoutedCell {
    fn set_left(&mut self, color: u8) {
        self.left = true;
        if self.up == Vertical::None && self.down == Vertical::None {
            self.color = color;
        }
    }

    fn set_right(&mut self, color: u8) {
        self.right = true;
        self.right_color = Some(color);
    }

    fn set_horizontal(&mut self, color: u8) {
        self.horizontal = true;
        self.set_left(color);
        self.set_right(color);
    }
}

fn route_cells(
    pipes: &[GraphPipe],
    commit_index: usize,
    commit_lane: usize,
    is_merge: bool,
    selected_index: Option<usize>,
    symbol_set: SymbolSet,
) -> Vec<RoutedCell> {
    let max_lane = pipes
        .iter()
        .map(|pipe| pipe.right())
        .max()
        .unwrap_or(0)
        .max(commit_lane);
    let mut cells = vec![RoutedCell::default(); max_lane + 1];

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

    draw_pipe_layer(&mut cells, &normal_pipes, commit_lane, None);
    if let Some(color) = commit_color
        && normal_pipes
            .iter()
            .any(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        cells[commit_lane].color = color;
    }

    draw_pipe_layer(
        &mut cells,
        &selected_pipes,
        commit_lane,
        Some(HIGHLIGHT_COLOR),
    );

    if symbol_set == SymbolSet::BranchDrawing {
        for pipe in selected_pipes
            .iter()
            .filter(|pipe| pipe.left() + 1 < pipe.right())
        {
            for cell in &mut cells[(pipe.left() + 1)..pipe.right()] {
                if cell.marker == Marker::Connection
                    && cell.up == Vertical::Straight
                    && cell.down == Vertical::Straight
                    && !cell.coalesced_left
                    && !cell.coalesced_right
                    && cell.color != HIGHLIGHT_COLOR
                {
                    cell.horizontal_on_top = true;
                    cell.color = HIGHLIGHT_COLOR;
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
        cells[commit_lane].down = Vertical::None;
    }

    cells[commit_lane].marker = if is_merge {
        Marker::Merge
    } else {
        Marker::Commit
    };
    if selected_index == Some(commit_index) {
        cells[commit_lane].color = HIGHLIGHT_COLOR;
    } else if cells[commit_lane].color != HIGHLIGHT_COLOR
        && let Some(color) = commit_color
    {
        cells[commit_lane].color = color;
    }

    cells
}

fn draw_pipe_layer(
    cells: &mut [RoutedCell],
    group: &[&GraphPipe],
    commit_lane: usize,
    override_color: Option<u8>,
) {
    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        render_pipe(cells, pipe, override_color.unwrap_or(pipe.color));
    }

    for pipe in group.iter().filter(|pipe| pipe.step != PipeStep::Starts) {
        let color = override_color.unwrap_or(pipe.color);
        if pipe.step == PipeStep::Terminates && pipe.from == commit_lane && pipe.to == commit_lane {
            if pipe.source.is_some() {
                cells[commit_lane].up = Vertical::Straight;
                if let Some(forced) = override_color {
                    cells[commit_lane].color = forced;
                }
            }
            continue;
        }
        render_pipe(cells, pipe, color);
        if override_color.is_some() && pipe.to == commit_lane {
            cells[commit_lane].color = color;
        }
    }

    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && pipe.coalesced)
    {
        render_pipe(cells, pipe, override_color.unwrap_or(pipe.color));
    }
}

fn render_pipe(cells: &mut [RoutedCell], pipe: &GraphPipe, color: u8) {
    let left = pipe.left();
    let right = pipe.right();
    if left != right {
        for cell in &mut cells[(left + 1)..right] {
            cell.set_horizontal(color);
        }
        cells[left].set_right(color);
        cells[right].set_left(color);
    }

    let destination = &mut cells[pipe.to];
    match pipe.step {
        PipeStep::FadeOut => {
            destination.marker = Marker::FadeOut;
            destination.up = Vertical::Straight;
            destination.down = Vertical::None;
            destination.color = color;
        }
        PipeStep::FadeIn => {
            destination.marker = Marker::FadeIn;
            destination.up = Vertical::None;
            destination.down = Vertical::Straight;
            destination.color = color;
        }
        PipeStep::Starts if pipe.coalesced => {
            if pipe.from > pipe.to {
                destination.coalesced_right = true;
            } else if pipe.from < pipe.to {
                destination.coalesced_left = true;
            }
            destination.color = color;
        }
        _ => {
            if matches!(pipe.step, PipeStep::Starts | PipeStep::Continues) && pipe.has_target {
                cells[pipe.to].down = direction_towards(pipe.to, pipe.from);
                cells[pipe.to].color = color;
            }
            if matches!(pipe.step, PipeStep::Terminates | PipeStep::Continues)
                && pipe.source.is_some()
            {
                cells[pipe.from].up = direction_towards(pipe.from, pipe.to);
                cells[pipe.from].color = color;
            }
        }
    }
}

fn direction_towards(from_lane: usize, towards_lane: usize) -> Vertical {
    match towards_lane.cmp(&from_lane) {
        Ordering::Less => Vertical::ToLeft,
        Ordering::Equal => Vertical::Straight,
        Ordering::Greater => Vertical::ToRight,
    }
}

fn resolve_cell(cell: &RoutedCell, symbol_set: SymbolSet) -> GraphCell {
    let (node, link) = match symbol_set {
        SymbolSet::BoxDrawing => box_cell_glyphs(cell),
        SymbolSet::BranchDrawing => branch_cell_glyphs(cell),
    };
    let link_color = if link == " " {
        DEFAULT_COLOR
    } else {
        cell.right_color.unwrap_or(cell.color)
    };
    GraphCell::new(node, cell.color, link, link_color)
}

fn box_cell_glyphs(cell: &RoutedCell) -> (&'static str, &'static str) {
    if matches!(cell.marker, Marker::FadeOut | Marker::FadeIn) {
        return ("┆", if cell.right { "─" } else { " " });
    }
    let (node, link) = box_connection_glyphs(
        cell.up != Vertical::None,
        cell.down != Vertical::None,
        cell.left,
        cell.right,
        cell.coalesced_left,
        cell.coalesced_right,
    );
    match cell.marker {
        Marker::Commit => ("○", link),
        Marker::Merge => ("◎", link),
        _ => (node, link),
    }
}

fn branch_cell_glyphs(cell: &RoutedCell) -> (&'static str, &'static str) {
    let has_up = cell.up != Vertical::None;
    let has_down = cell.down != Vertical::None;
    let link = if cell.right { BD_HORIZ } else { " " };

    match cell.marker {
        Marker::FadeOut => return (BD_FADE_DOWN, link),
        Marker::FadeIn => return (BD_FADE_UP, link),
        Marker::Commit | Marker::Merge => {
            let outline = cell.marker == Marker::Merge;
            let node = branch_commit_glyph(has_up, has_down, cell.left, cell.right, outline);
            return (node, link);
        }
        Marker::Connection => {}
    }

    if cell.horizontal_on_top {
        return (BD_HORIZ, link);
    }

    if cell.up == Vertical::Straight && cell.down == Vertical::Straight {
        let node = if cell.coalesced_left && cell.coalesced_right {
            "\u{f5e6}"
        } else if cell.coalesced_right && !cell.horizontal {
            "\u{f5db}"
        } else if cell.coalesced_left && !cell.horizontal {
            "\u{f5de}"
        } else {
            BD_VERT
        };
        return (node, link);
    }

    let is_fork = (cell.coalesced_left && cell.coalesced_right)
        || (cell.down == Vertical::ToRight && cell.left && !cell.horizontal)
        || (cell.down == Vertical::ToLeft && cell.right && !cell.horizontal);
    if !has_up && has_down && is_fork {
        return ("\u{f5e2}", link);
    }

    let fallback = box_connection_glyphs(has_up, has_down, cell.left, cell.right, false, false).0;
    let node = branch_connection_glyph(cell.up, cell.down, cell.horizontal).unwrap_or(fallback);
    (node, link)
}

const fn branch_commit_glyph(
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    outline: bool,
) -> &'static str {
    const GLYPHS: [&str; 32] = [
        "\u{f5ee}", "\u{f5ef}", "\u{f5f0}", "\u{f5f1}", "\u{f5f2}", "\u{f5f3}", "\u{f5f4}",
        "\u{f5f5}", "\u{f5f6}", "\u{f5f7}", "\u{f5fc}", "\u{f5fd}", "\u{f5fe}", "\u{f5ff}",
        "\u{f608}", "\u{f609}", "\u{f5f8}", "\u{f5f9}", "\u{f600}", "\u{f601}", "\u{f602}",
        "\u{f603}", "\u{f60a}", "\u{f60b}", "\u{f5fa}", "\u{f5fb}", "\u{f604}", "\u{f605}",
        "\u{f606}", "\u{f607}", "\u{f60c}", "\u{f60d}",
    ];
    let index = ((up as usize) << 4)
        | ((down as usize) << 3)
        | ((left as usize) << 2)
        | ((right as usize) << 1)
        | (outline as usize);
    GLYPHS[index]
}

const fn branch_connection_glyph(
    up: Vertical,
    down: Vertical,
    horizontal: bool,
) -> Option<&'static str> {
    match (up, down, horizontal) {
        (Vertical::None, Vertical::None, false) => Some(" "),
        (Vertical::None, Vertical::None, true) => Some(BD_HORIZ),
        (Vertical::Straight, Vertical::Straight, _) => Some(BD_VERT),
        (Vertical::ToLeft, Vertical::None, false) => Some("\u{f5d9}"),
        (Vertical::ToRight, Vertical::None, false) => Some("\u{f5d8}"),
        (Vertical::None, Vertical::ToLeft, false) => Some("\u{f5d7}"),
        (Vertical::None, Vertical::ToRight, false) => Some("\u{f5d6}"),
        (Vertical::ToLeft, Vertical::None, true) => Some("\u{f5e3}"),
        (Vertical::ToRight, Vertical::None, true) => Some("\u{f5e4}"),
        (Vertical::None, Vertical::ToLeft, true) => Some("\u{f5e0}"),
        (Vertical::None, Vertical::ToRight, true) => Some("\u{f5e1}"),
        (Vertical::ToLeft, Vertical::ToLeft, false) => Some("\u{f5df}"),
        (Vertical::ToRight, Vertical::ToRight, false) => Some("\u{f5dc}"),
        (Vertical::ToLeft, Vertical::ToLeft, true) => Some("\u{f5e8}"),
        (Vertical::ToRight, Vertical::ToRight, true) => Some("\u{f5e9}"),
        (Vertical::ToLeft, Vertical::ToRight, true) => Some("\u{f5ec}"),
        (Vertical::ToRight, Vertical::ToLeft, true) => Some("\u{f5ed}"),
        (Vertical::Straight, Vertical::ToRight, false) => Some("\u{f5db}"),
        (Vertical::Straight, Vertical::ToLeft, false) => Some("\u{f5de}"),
        (Vertical::ToRight, Vertical::Straight, false) => Some("\u{f5da}"),
        (Vertical::ToLeft, Vertical::Straight, false) => Some("\u{f5dd}"),
        _ => None,
    }
}

const fn box_connection_glyphs(
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    coalesced_left: bool,
    coalesced_right: bool,
) -> (&'static str, &'static str) {
    if up && down && !left && right && coalesced_right {
        return ("├", "─");
    }
    if up && down && left && !right && coalesced_left {
        return ("┤", " ");
    }
    if up && down && left && right && (coalesced_left || coalesced_right) {
        return ("┼", "─");
    }
    match (up, down, left, right) {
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
