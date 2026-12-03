//! Topological commit graph lane layout and glyph cell routing.

mod lanes;
mod spotlight;
mod symbols;
mod trunk;

pub use lanes::{CommitGraph, DEFAULT_MAX_EDGE_SPAN};
pub use spotlight::{Spotlight, SpotlightTarget};
pub use symbols::{GraphCell, GraphColor, SymbolSet, format_cells};
