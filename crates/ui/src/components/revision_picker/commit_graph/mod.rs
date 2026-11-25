//! Topological commit graph layout, glyph resolution, and single-row painting.

mod entry;
mod lanes;
mod symbols;
mod trunk;

pub use entry::{BoundaryEntry, BoundaryEntryProps, Entry, EntryProps};
pub use lanes::{Graph, LANE_COLOUR_COUNT, LONG_EDGE_THRESHOLD, graph, graph_with_threshold};
pub use symbols::{GraphCell, HIGHLIGHT_COLOUR, MARKER_COLOUR, SymbolSet, format_cells};
