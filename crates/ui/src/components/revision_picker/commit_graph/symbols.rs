//! Pipe routing and `BoxDrawing` / `BranchDrawing` (`U+F5D0..U+F60D`) glyph lookup.

use std::cmp::Ordering;
use std::rc::Rc;

use super::lanes::{Graph, GraphPipe, LANE_COLOUR_COUNT, PipeStep};
use crate::Commit;

pub const MARKER_COLOUR: u8 = LANE_COLOUR_COUNT as u8;
pub const HIGHLIGHT_COLOUR: u8 = (LANE_COLOUR_COUNT + 1) as u8;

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
    pub first: &'static str,
    pub first_colour: u8,
    pub second: &'static str,
    pub second_colour: u8,
}

impl Default for GraphCell {
    fn default() -> Self {
        Self::new(" ", MARKER_COLOUR, " ", MARKER_COLOUR)
    }
}

impl GraphCell {
    const fn new(
        first: &'static str,
        first_colour: u8,
        second: &'static str,
        second_colour: u8,
    ) -> Self {
        Self {
            first,
            first_colour,
            second,
            second_colour,
        }
    }
}

pub fn format_cells(cells: &[GraphCell]) -> String {
    let mut text = String::with_capacity(cells.len() * 6);
    for cell in cells {
        text.push_str(cell.first);
        text.push_str(cell.second);
    }
    text.trim_end().to_owned()
}

impl Graph {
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
        let selected_row = selected_hash
            .and_then(|hash| commits.iter().position(|entry| entry.hash.as_str() == hash));
        let routed = route_row(
            pipes,
            index,
            self.commit_positions[index],
            commit.parents.len() > 1,
            selected_row,
            symbol_set,
        );
        let mut out: Vec<GraphCell> = routed
            .iter()
            .map(|cell| resolve_cell(cell, symbol_set))
            .collect();
        out.resize(out.len().max(self.lane_count), GraphCell::default());
        Rc::from(out)
    }

    pub fn row_cells(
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
                .is_some_and(|cell| cell.first == " " && cell.second == " ")
        {
            tight.pop();
        }

        let cap_columns = usize::from(pane_width / 3).max(6);
        let max_cells = (cap_columns / 2).max(3);
        let commit_lane = self.commit_positions.get(index).copied().unwrap_or(0);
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
        let commit_colour = tight
            .get(commit_lane)
            .map_or(MARKER_COLOUR, |cell| cell.first_colour);

        tight.truncate(pipe_limit.min(tight.len()));
        let overflow_cell = if commit_lane >= pipe_limit {
            let rescued_dot = match (symbol_set, is_merge) {
                (SymbolSet::BranchDrawing, true) => "\u{f5f3}",
                (SymbolSet::BranchDrawing, false) => "\u{f5f2}",
                (SymbolSet::BoxDrawing, true) => "◎",
                (SymbolSet::BoxDrawing, false) => "○",
            };
            GraphCell::new(fade_glyph, commit_colour, rescued_dot, commit_colour)
        } else {
            let fade_colour = tight
                .last()
                .filter(|cell| cell.second != " ")
                .map_or(MARKER_COLOUR, |cell| cell.second_colour);
            GraphCell::new(fade_glyph, fade_colour, " ", MARKER_COLOUR)
        };
        tight.push(overflow_cell);
        Rc::from(tight)
    }

    pub fn boundary_cells(&self, symbol_set: SymbolSet) -> Rc<[GraphCell]> {
        let Some(max_lane) = self.boundary_pipes.iter().map(|(lane, _)| *lane).max() else {
            return Rc::from([]);
        };
        let glyph = match symbol_set {
            SymbolSet::BranchDrawing => BD_FADE_DOWN,
            SymbolSet::BoxDrawing => "┆",
        };
        let mut out = vec![GraphCell::default(); max_lane + 1];
        for &(lane, colour) in &self.boundary_pipes {
            out[lane] = GraphCell::new(glyph, colour, " ", MARKER_COLOUR);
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
    colour: u8,
    right_colour: Option<u8>,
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
            colour: MARKER_COLOUR,
            right_colour: None,
        }
    }
}

impl RoutedCell {
    fn set_left(&mut self, colour: u8) {
        self.left = true;
        if self.up == Vertical::None && self.down == Vertical::None {
            self.colour = colour;
        }
    }

    fn set_right(&mut self, colour: u8) {
        self.right = true;
        self.right_colour = Some(colour);
    }

    fn set_horizontal(&mut self, colour: u8) {
        self.horizontal = true;
        self.set_left(colour);
        self.set_right(colour);
    }
}

fn route_row(
    pipes: &[GraphPipe],
    row: usize,
    commit_lane: usize,
    is_merge: bool,
    selected_row: Option<usize>,
    symbol_set: SymbolSet,
) -> Vec<RoutedCell> {
    let max_lane = pipes
        .iter()
        .map(|pipe| pipe.right())
        .max()
        .unwrap_or(0)
        .max(commit_lane);
    let mut cells = vec![RoutedCell::default(); max_lane + 1];

    let commit_colour = pipes
        .iter()
        .find(|pipe| pipe.step == PipeStep::Starts && pipe.from == pipe.to)
        .or_else(|| pipes.iter().find(|pipe| pipe.step == PipeStep::Starts))
        .map(|pipe| pipe.colour);

    let highlight_selected = row
        .checked_sub(1)
        .is_none_or(|prev| Some(prev) != selected_row)
        || pipes.iter().any(|pipe| {
            pipe.source_row == selected_row
                && (pipe.step != PipeStep::Terminates || pipe.from != pipe.to)
        });

    let (selected_pipes, normal_pipes): (Vec<_>, Vec<_>) = pipes.iter().partition(|pipe| {
        highlight_selected && selected_row.is_some() && pipe.source_row == selected_row
    });

    draw_pipe_layer(&mut cells, &normal_pipes, commit_lane, None);
    if let Some(colour) = commit_colour
        && normal_pipes
            .iter()
            .any(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        cells[commit_lane].colour = colour;
    }

    draw_pipe_layer(
        &mut cells,
        &selected_pipes,
        commit_lane,
        Some(HIGHLIGHT_COLOUR),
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
                    && cell.colour != HIGHLIGHT_COLOUR
                {
                    cell.horizontal_on_top = true;
                    cell.colour = HIGHLIGHT_COLOUR;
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
    if selected_row == Some(row) {
        cells[commit_lane].colour = HIGHLIGHT_COLOUR;
    } else if cells[commit_lane].colour != HIGHLIGHT_COLOUR
        && let Some(colour) = commit_colour
    {
        cells[commit_lane].colour = colour;
    }

    cells
}

fn draw_pipe_layer(
    cells: &mut [RoutedCell],
    group: &[&GraphPipe],
    commit_lane: usize,
    override_colour: Option<u8>,
) {
    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && !pipe.coalesced)
    {
        render_pipe(cells, pipe, override_colour.unwrap_or(pipe.colour));
    }

    for pipe in group.iter().filter(|pipe| pipe.step != PipeStep::Starts) {
        let colour = override_colour.unwrap_or(pipe.colour);
        if pipe.step == PipeStep::Terminates && pipe.from == commit_lane && pipe.to == commit_lane {
            if pipe.source_row.is_some() {
                cells[commit_lane].up = Vertical::Straight;
                if let Some(forced) = override_colour {
                    cells[commit_lane].colour = forced;
                }
            }
            continue;
        }
        render_pipe(cells, pipe, colour);
        if override_colour.is_some() && pipe.to == commit_lane {
            cells[commit_lane].colour = colour;
        }
    }

    for pipe in group
        .iter()
        .filter(|pipe| pipe.step == PipeStep::Starts && pipe.coalesced)
    {
        render_pipe(cells, pipe, override_colour.unwrap_or(pipe.colour));
    }
}

fn render_pipe(cells: &mut [RoutedCell], pipe: &GraphPipe, colour: u8) {
    let left = pipe.left();
    let right = pipe.right();
    if left != right {
        for cell in &mut cells[(left + 1)..right] {
            cell.set_horizontal(colour);
        }
        cells[left].set_right(colour);
        cells[right].set_left(colour);
    }

    let destination = &mut cells[pipe.to];
    match pipe.step {
        PipeStep::FadeOut => {
            destination.marker = Marker::FadeOut;
            destination.up = Vertical::Straight;
            destination.down = Vertical::None;
            destination.colour = colour;
        }
        PipeStep::FadeIn => {
            destination.marker = Marker::FadeIn;
            destination.up = Vertical::None;
            destination.down = Vertical::Straight;
            destination.colour = colour;
        }
        PipeStep::Starts if pipe.coalesced => {
            if pipe.from > pipe.to {
                destination.coalesced_right = true;
            } else if pipe.from < pipe.to {
                destination.coalesced_left = true;
            }
            destination.colour = colour;
        }
        _ => {
            if matches!(pipe.step, PipeStep::Starts | PipeStep::Continues) && pipe.has_target {
                cells[pipe.to].down = direction_towards(pipe.to, pipe.from);
                cells[pipe.to].colour = colour;
            }
            if matches!(pipe.step, PipeStep::Terminates | PipeStep::Continues)
                && pipe.source_row.is_some()
            {
                cells[pipe.from].up = direction_towards(pipe.from, pipe.to);
                cells[pipe.from].colour = colour;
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
    let (first, second) = match symbol_set {
        SymbolSet::BoxDrawing => box_cell_glyphs(cell),
        SymbolSet::BranchDrawing => branch_cell_glyphs(cell),
    };
    let second_colour = if second == " " {
        MARKER_COLOUR
    } else {
        cell.right_colour.unwrap_or(cell.colour)
    };
    GraphCell::new(first, cell.colour, second, second_colour)
}

fn box_cell_glyphs(cell: &RoutedCell) -> (&'static str, &'static str) {
    if matches!(cell.marker, Marker::FadeOut | Marker::FadeIn) {
        return ("┆", if cell.right { "─" } else { " " });
    }
    let (first, second) = box_connection_glyphs(
        cell.up != Vertical::None,
        cell.down != Vertical::None,
        cell.left,
        cell.right,
        cell.coalesced_left,
        cell.coalesced_right,
    );
    match cell.marker {
        Marker::Commit => ("○", second),
        Marker::Merge => ("◎", second),
        _ => (first, second),
    }
}

fn branch_cell_glyphs(cell: &RoutedCell) -> (&'static str, &'static str) {
    let has_up = cell.up != Vertical::None;
    let has_down = cell.down != Vertical::None;
    let second = if cell.right { BD_HORIZ } else { " " };

    match cell.marker {
        Marker::FadeOut => return (BD_FADE_DOWN, second),
        Marker::FadeIn => return (BD_FADE_UP, second),
        Marker::Commit | Marker::Merge => {
            let outline = cell.marker == Marker::Merge;
            let first = branch_commit_glyph(has_up, has_down, cell.left, cell.right, outline);
            return (first, second);
        }
        Marker::Connection => {}
    }

    if cell.horizontal_on_top {
        return (BD_HORIZ, second);
    }

    if cell.up == Vertical::Straight && cell.down == Vertical::Straight {
        let first = if cell.coalesced_left && cell.coalesced_right {
            "\u{f5e6}"
        } else if cell.coalesced_right && !cell.horizontal {
            "\u{f5db}"
        } else if cell.coalesced_left && !cell.horizontal {
            "\u{f5de}"
        } else {
            BD_VERT
        };
        return (first, second);
    }

    let is_fork = (cell.coalesced_left && cell.coalesced_right)
        || (cell.down == Vertical::ToRight && cell.left && !cell.horizontal)
        || (cell.down == Vertical::ToLeft && cell.right && !cell.horizontal);
    if !has_up && has_down && is_fork {
        return ("\u{f5e2}", second);
    }

    let fallback = box_connection_glyphs(has_up, has_down, cell.left, cell.right, false, false).0;
    let first = branch_connection_glyph(cell.up, cell.down, cell.horizontal).unwrap_or(fallback);
    (first, second)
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
