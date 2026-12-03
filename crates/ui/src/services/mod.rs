//! Bridges between components and worker threads.

mod diff;
mod lru;
mod pool;
mod syntax;
mod vcs;
mod watcher;

pub use self::diff::DiffService;
pub use self::pool::WorkPool;
pub use self::syntax::{SideSpans, SyntaxService};
pub use self::vcs::VcsService;
pub use self::watcher::WatcherService;
