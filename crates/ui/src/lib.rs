#![doc = include_str!("../README.md")]

pub mod components;
mod keybindings;
pub mod services;
pub mod theme;

pub use keybindings::{Action, KeyMap};
pub use theme::{Flavour, Rgb, TerminalProbe, Theme, blend, catppuccin, probe};
pub use vcs::{Commit, CommitScope, RevisionRange, find_commit};

pub use crossterm;
pub use ratatui;

use loom::{Flow, Tree};
use std::path::Path;
use std::rc::Rc;
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicBool, Ordering};

use components::{App, AppProps};
use services::{DiffService, SyntaxService, VcsService, WatcherService, WorkPool};

#[cfg(debug_assertions)]
static REBUILD_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(debug_assertions)]
pub(crate) fn request_rebuild() {
    REBUILD_REQUESTED.store(true, Ordering::Relaxed);
}

enum Event {
    RepositoryChanged(watcher::Refresh),
    PrefetchCommits,
    /// A background thread changed a file list, file diff, or syntax spans.
    Redraw,
}

fn open_repository(
    cwd: &Path,
    revision_range: &vcs::RevisionRange,
) -> std::io::Result<vcs::Repository> {
    let repository = vcs::Repository::open(cwd).map_err(std::io::Error::other)?;
    repository
        .check_revision_range(revision_range)
        .map_err(std::io::Error::other)?;
    Ok(repository)
}

pub fn main(
    cwd: &Path,
    mut config: config::Config,
    revision_range: vcs::RevisionRange,
) -> std::io::Result<i32> {
    #[cfg(debug_assertions)]
    REBUILD_REQUESTED.store(false, Ordering::Relaxed);

    let repository = open_repository(cwd, &revision_range)?;
    let repo_root = repository.repo_path().root.clone();
    let repo_name: Option<Rc<str>> = repo_root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(Rc::from);
    let probed = probe();
    if config.ui.theme == "auto" || Theme::named(&config.ui.theme).is_none() {
        config.ui.theme = Theme::resolve(probed, |key| std::env::var(key).ok())
            .name
            .to_owned();
    }
    let config = Rc::new(config);
    let keybindings =
        Rc::new(KeyMap::from_config(&config.keybindings).map_err(std::io::Error::other)?);
    let diff_settings = diff::Settings {
        ignore_trim_whitespace: config.diff.ignore_trim_whitespace,
    };
    let (events_tx, events_rx) = loom::channel::<Event>();

    let redraw_tx = events_tx.clone();
    let pool = WorkPool::new(move || {
        let _ = redraw_tx.send(Event::Redraw);
    });
    let vcs = Rc::new(VcsService::new(pool.clone(), repository));
    let diff = Rc::new(DiffService::new(
        pool.clone(),
        repo_root.clone(),
        diff_settings,
    ));
    let syntax = Rc::new(SyntaxService::new(pool));
    let watcher_tx = events_tx.clone();
    let watcher = Rc::new(
        WatcherService::start(
            &repo_root,
            channel::Emitter::from_fn(move |refresh| {
                watcher_tx.send(Event::RepositoryChanged(refresh)).is_ok()
            }),
        )
        .map_err(std::io::Error::other)?,
    );

    let vcs_for_loop = Rc::clone(&vcs);
    let mut tree = Tree::new::<App>(AppProps {
        repo_name,
        revision_range,
        config,
        keybindings,
        vcs,
        diff,
        syntax,
        watcher: Rc::clone(&watcher),
    });

    // Enqueued onto `events_rx` so `loom::run` draws Frame 0 first (queuing
    // `Explorer::list_files` and `RevisionHeader::resolve_commits` onto the normal
    // queue) before `prefetch_commits` enters the background queue.
    let _ = events_tx.send(Event::PrefetchCommits);

    let prefetch_tx = events_tx.clone();
    loom::run_with(&mut tree, events_rx, move |event, tree| match event {
        Event::RepositoryChanged(refresh) => {
            if refresh.head || refresh.refs {
                vcs_for_loop.invalidate_commits();
            }
            watcher.notify(refresh);
            if refresh.head || refresh.refs {
                let _ = prefetch_tx.send(Event::PrefetchCommits);
            }
            Flow::Continue
        }
        Event::PrefetchCommits => {
            vcs_for_loop.prefetch_commits();
            Flow::Continue
        }
        Event::Redraw => {
            tree.redraw_all();
            Flow::Continue
        }
    })?;

    #[cfg(debug_assertions)]
    if REBUILD_REQUESTED.swap(false, Ordering::Relaxed) {
        return Ok(42);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn repository_root_is_discovered_from_a_nested_directory() {
        let repo = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success()
        );
        let nested = repo.path().join("nested/deep");
        std::fs::create_dir_all(&nested).unwrap();

        assert_eq!(
            open_repository(&nested, &vcs::RevisionRange::Worktree)
                .unwrap()
                .repo_path()
                .root
                .canonicalize()
                .unwrap(),
            repo.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn invalid_revision_is_rejected_when_opening_repository() {
        let repo = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(repo.path())
                .status()
                .unwrap()
                .success()
        );

        let error = open_repository(
            repo.path(),
            &vcs::RevisionRange::Against("nonexistent-rev".to_owned()),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("nonexistent-rev"),
            "unexpected error: {error}"
        );
    }
}
