//! The components the interface is built from.

mod app;
pub mod border;
mod context;
pub mod diff_viewer;
pub mod explorer;
pub mod pill;
pub mod revision;
pub mod search_bar;
mod split;

pub use app::{App, AppProps};
pub use context::{Context, DirectorySelection, Ui, UiProps};
pub use diff_viewer::{
    DiffCard, DiffCardProps, DiffCards, DiffCardsProps, DiffHeader, DiffHeaderProps, DiffViewMenu,
    DiffViewMenuProps, DiffViewer, DiffViewerProps, TerminalLine, terminal_line_pairs,
};
pub use explorer::{Explorer, ExplorerProps, letter};
pub use pill::{Pill, PillFill, PillProps, PillSegment};
pub use revision::{
    CommitInspector, CommitInspectorProps, PickerTarget, RevisionBrowser, RevisionBrowserProps,
    RevisionHeader, RevisionHeaderProps, RevisionPicker, RevisionPickerProps,
};
pub use search_bar::{
    SearchBar, SearchBarProps, SearchPill, SearchPillProps, TextInput, apply_paste,
    apply_text_input,
};
pub use split::{Split, SplitProps};
