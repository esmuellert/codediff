//! Turns raw filesystem events into a Refresh — pure logic, no IO.

use std::path::Path;

use ignore::gitignore::Gitignore;
use notify::EventKind;

use crate::Refresh;

pub struct Context {
    pub repo_root: std::path::PathBuf,
    pub worktree_git_dir: std::path::PathBuf,
    pub common_git_dir: std::path::PathBuf,
    pub ignorer: Gitignore,
}

/// Given a batch of filesystem events, returns what needs refreshing.
pub fn get_refresh(events: &[notify::Event], ctx: &Context) -> Refresh {
    events.iter().fold(Refresh::default(), |refresh, event| {
        refresh.union(refresh_for_event(event, ctx))
    })
}

pub(crate) fn refresh_for_event(event: &notify::Event, context: &Context) -> Refresh {
    event
        .paths
        .iter()
        .fold(Refresh::default(), |refresh, path| {
            refresh.union(refresh_for_path(path, event.kind, context))
        })
}

pub(crate) fn is_ignored_kind(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Access(_)
            | EventKind::Modify(notify::event::ModifyKind::Metadata(
                notify::event::MetadataKind::AccessTime,
            ))
    )
}

fn refresh_for_path(path: &Path, kind: EventKind, ctx: &Context) -> Refresh {
    // Read-only access (IN_OPEN, IN_CLOSE_NOWRITE, atime) is not a change.
    if is_ignored_kind(kind) {
        tracing::trace!(?path, ?kind, "skipped: read-only access");
        return Refresh::default();
    }

    // Skip .lock files — git renames foo.lock → foo atomically.
    if is_lock_file(path) {
        tracing::trace!(?path, "skipped: lock file");
        return Refresh::default();
    }

    // Ask the worktree-specific Git dir first: for a linked worktree it sits
    // inside the common one, at .git/worktrees/<name>.
    if let Ok(rel) = path.strip_prefix(&ctx.worktree_git_dir) {
        return refresh_for_git_path(rel, path);
    }
    if let Ok(rel) = path.strip_prefix(&ctx.common_git_dir) {
        return refresh_for_git_path(rel, path);
    }

    // Path in worktree — check if ignored.
    if let Ok(rel) = path.strip_prefix(&ctx.repo_root) {
        let is_dir = path.is_dir();
        if ctx.ignorer.matched(rel, is_dir).is_ignore() {
            tracing::trace!(?path, "skipped: gitignored");
            return Refresh::default();
        }
        // Also check if any parent component is ignored (e.g. target/foo/bar
        // when target/ is in .gitignore).
        for ancestor in rel.ancestors().skip(1) {
            if ancestor == Path::new("") {
                break;
            }
            if ctx.ignorer.matched(ancestor, true).is_ignore() {
                tracing::trace!(?path, "skipped: parent gitignored");
                return Refresh::default();
            }
        }
        tracing::debug!(?path, "worktree change");
        return Refresh {
            worktree: true,
            ..Default::default()
        };
    }

    // Path outside repo — shouldn't happen, ignore.
    Refresh::default()
}

fn refresh_for_git_path(rel: &Path, full: &Path) -> Refresh {
    let rel_str = rel.to_string_lossy();
    if rel_str == "info/exclude" {
        return Refresh {
            worktree: true,
            ..Default::default()
        };
    }

    let first = rel.components().next().map(|c| c.as_os_str());
    if matches!(
        first.and_then(|s| s.to_str()),
        Some("objects" | "logs" | "hooks" | "lfs" | "fsmonitor--daemon" | "info")
    ) {
        tracing::trace!(?full, "skipped: git internal");
        return Refresh::default();
    }

    if rel_str == "index" {
        tracing::debug!("git index changed");
        return Refresh {
            index: true,
            ..Default::default()
        };
    }

    if rel_str == "HEAD" {
        tracing::debug!("git HEAD changed");
        return Refresh {
            head: true,
            ..Default::default()
        };
    }

    if rel_str.starts_with("refs") || rel_str == "packed-refs" {
        tracing::debug!(path = %rel_str, "git refs changed");
        return Refresh {
            refs: true,
            ..Default::default()
        };
    }

    // MERGE_HEAD, CHERRY_PICK_HEAD, REVERT_HEAD, REBASE_HEAD, etc.
    if rel_str.ends_with("_HEAD") || rel_str.starts_with("rebase-") {
        tracing::debug!(path = %rel_str, "git operation state changed");
        return Refresh {
            index: true,
            ..Default::default()
        };
    }

    tracing::trace!(?full, "skipped: unrecognised git path");
    Refresh::default()
}

fn is_lock_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "lock")
}
