//! Public repository operations: open, list changes, list commits, count lines,
//! and read content.

mod commits;
pub(crate) mod list;
mod read;
mod revision_range;

pub use commits::{Commit, CommitOrder, CommitScope, find_commit};
pub use revision_range::RevisionRange;

use std::path::Path;
use std::sync::OnceLock;

use file_types::Revs;

use crate::git::{self, cat_file, rev_parse, stage};
use crate::repo::Repo;

/// An open repository.
#[derive(Debug)]
pub struct Repository {
    repo: Repo,
    /// Resolved once on first use — a mid-review commit must not split naming.
    revs: OnceLock<Revs>,
    /// The `cat-file --batch` child, opened on first use.
    blobs: Option<cat_file::Batch>,
}

impl Repository {
    /// Opens the repository containing `path`.
    ///
    /// `path` is a place to start looking, not the root: the backend discovers
    /// that, and every path built afterwards is relative to what it found.
    pub fn open(path: &Path) -> crate::Result<Self> {
        Ok(Self {
            repo: rev_parse::find_repo(path)?,
            revs: OnceLock::new(),
            blobs: None,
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
        git::resolve_command(&self.repo, revision_range).map(|_| ())
    }

    /// Stages a file or directory: `git add -- <path>`.
    pub fn stage(&self, path: &str) -> crate::Result<()> {
        stage::stage(&self.repo.root, path)
    }

    /// Unstages a file or directory: `git reset HEAD -- <path>`.
    pub fn unstage(&self, path: &str) -> crate::Result<()> {
        stage::unstage(&self.repo.root, path)
    }

    /// What the two sides of the working-tree comparison are, resolved.
    pub(crate) fn revs(&self) -> crate::Result<Revs> {
        if let Some(revs) = self.revs.get() {
            return Ok(revs.clone());
        }
        let commit = rev_parse::resolve_or_empty(&self.repo, "HEAD")?;
        let revs = Revs::worktree_against(commit);
        let _ = self.revs.set(revs);
        Ok(self.revs.get().expect("just resolved").clone())
    }
}
