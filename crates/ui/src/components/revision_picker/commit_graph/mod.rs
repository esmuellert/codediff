//! Topological commit graph lane layout and glyph cell routing.

mod lanes;
mod spotlight;
mod symbols;
mod trunk;

pub use lanes::{CommitGraph, DEFAULT_MAX_EDGE_SPAN, LANE_COLOR_COUNT};
pub use spotlight::{Spotlight, SpotlightTarget};
pub use symbols::{DEFAULT_COLOR, GraphCell, HIGHLIGHT_COLOR, SymbolSet, format_cells};
