//! Public repository operations: open, list changes, list commits, count lines,
//! and read content.

mod commits;
mod fake;
pub(crate) mod list;
mod read;
mod revision_range;

pub use commits::{Commit, CommitOrder, CommitScope, find_commit};
pub use fake::FakeOpener;
pub use revision_range::RevisionRange;

use std::path::Path;
use std::sync::OnceLock;

use file_types::Revs;

use crate::git::{self, cat_file, rev_parse, stage};
use crate::repo::Repo;

#[derive(Debug)]
enum Source {
    Git {
        /// Resolved once on first use — a mid-review commit must not split naming.
        revs: OnceLock<Revs>,
        /// The `cat-file --batch` child, opened on first use.
        blobs: Option<cat_file::Batch>,
    },
    Fake(fake::Fake),
}

/// An open repository.
#[derive(Debug)]
pub struct Repository {
    repo: Repo,
    source: Source,
}

impl Repository {
    /// Opens the repository containing `path`.
    ///
    /// `path` is a place to start looking, not the root: the backend discovers
    /// that, and every path built afterwards is relative to what it found.
    pub fn open(path: &Path) -> crate::Result<Self> {
        Ok(Self {
            repo: rev_parse::find_repo(path)?,
            source: Source::Git {
                revs: OnceLock::new(),
                blobs: None,
            },
        })
    }

    /// Where the repository is.
    ///
    /// The root is what paths are relative to; the control directory is what a
    /// file watcher needs to notice a branch switch.
    pub fn repo_path(&self) -> &Repo {
        &self.repo
    }

    /// Checks that the revisions named by `revision_range` resolve in this repository.
    pub fn check_revision_range(&self, revision_range: &RevisionRange) -> crate::Result<()> {
        match &self.source {
            Source::Git { .. } => git::resolve_command(&self.repo, revision_range).map(|_| ()),
            Source::Fake(_) => Ok(()),
        }
    }

    /// Stages a file or directory: `git add -- <path>`.
    pub fn stage(&self, path: &str) -> crate::Result<()> {
        match &self.source {
            Source::Git { .. } => stage::stage(&self.repo.root, path),
            Source::Fake(_) => Ok(()),
        }
    }

    /// Unstages a file or directory: `git reset HEAD -- <path>`.
    pub fn unstage(&self, path: &str) -> crate::Result<()> {
        match &self.source {
            Source::Git { .. } => stage::unstage(&self.repo.root, path),
            Source::Fake(_) => Ok(()),
        }
    }

    /// What the two sides of the working-tree comparison are, resolved.
    pub(crate) fn revs(&self) -> crate::Result<Revs> {
        let Source::Git { revs, .. } = &self.source else {
            return Ok(Revs::worktree_against(file_types::CommitHash::new("HEAD")));
        };
        if let Some(resolved) = revs.get() {
            return Ok(resolved.clone());
        }
        let commit = rev_parse::resolve_or_empty(&self.repo, "HEAD")?;
        let _ = revs.set(Revs::worktree_against(commit));
        Ok(revs.get().expect("just resolved").clone())
    }
}
