#![doc = include_str!("../README.md")]

pub mod components;
mod keybindings;
pub mod services;
pub mod theme;

pub use keybindings::{Action, KeyMap};
pub use theme::{Flavour, Rgb, TerminalProbe, Theme, blend, catppuccin, probe};
pub use vcs::{
    Commit, CommitDetail, CommitScope, RangeBase, RevisionRange, find_commit, head_commit,
    is_head_rev,
};

pub use crossterm;
pub use ratatui;

use std::path::Path;
use std::rc::Rc;
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicBool, Ordering};

use loom::Tree;

use components::{App, AppProps};
use services::{DiffService, SyntaxService, VcsService, WatcherService, WorkPool};

#[cfg(debug_assertions)]
static REBUILD_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(debug_assertions)]
pub(crate) fn request_rebuild() {
    REBUILD_REQUESTED.store(true, Ordering::Relaxed);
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

    let pool = WorkPool::new();
    let vcs_service = VcsService::new(pool.clone(), repository);
    let vcs = Rc::new(vcs_service.clone());
    let diff_service = DiffService::new(pool.clone(), repo_root.clone(), diff_settings);
    let syntax = Rc::new(SyntaxService::new(pool));
    let diff = Rc::new(diff_service.clone());

    let vcs_for_watcher = vcs_service;
    let diff_for_watcher = diff_service;
    let watcher = Rc::new(
        WatcherService::start(&repo_root, move |refresh| {
            vcs_for_watcher.invalidate(refresh);
            if refresh.head || refresh.refs {
                vcs_for_watcher.prefetch_commits();
            }
            diff_for_watcher.invalidate(refresh);
        })
        .map_err(std::io::Error::other)?,
    );

    let mut tree = Tree::new::<App>(AppProps {
        repo_name,
        revision_range,
        config,
        keybindings,
        vcs,
        diff,
        syntax,
        watcher,
    });

    loom::run(&mut tree)?;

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
            &vcs::RevisionRange::WorkingTree {
                from: "nonexistent-rev".to_owned(),
                base: vcs::RangeBase::Direct,
            },
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("nonexistent-rev"),
            "unexpected error: {error}"
        );
    }
}
