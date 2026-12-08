//! Public repository operations: open, list changes, list commits, count lines,
//! and read content.

mod commits;
mod fake;
pub(crate) mod list;
mod read;
mod revision_range;

pub use commits::{
    Commit, CommitDetail, CommitOrder, CommitScope, SearchCancel, SearchCursor, find_commit,
    head_commit, hydrate_commits, is_head_rev,
};
pub use revision_range::{RangeBase, RevisionRange};

use std::path::Path;
use std::sync::Mutex;

use file_types::Revs;

use crate::git::{self, cat_file, rev_parse, search, stage};
use crate::repo::Repo;

#[derive(Debug)]
enum Source {
    Git {
        /// Resolved lazily and cleared by [`Repository::invalidate`] when `HEAD` changes.
        revs: Mutex<Option<Revs>>,
        /// The `cat-file --batch` child for blob reads, opened on first use.
        blobs: Option<cat_file::Batch>,
        /// Persistent `cat-file --batch` child for instant commit-SHA lookups.
        commits_batch: Box<Mutex<Option<cat_file::Batch>>>,
        /// Repository short-hash length matching `git log %h` / `for-each-ref`.
        abbrev_len: usize,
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
        let repo = rev_parse::find_repo(path)?;
        let abbrev_len = search::abbrev_length(&repo);
        Ok(Self {
            repo,
            source: Source::Git {
                revs: Mutex::new(None),
                blobs: None,
                commits_batch: Box::new(Mutex::new(None)),
                abbrev_len,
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

    /// Clears cached working-tree `HEAD` revisions after a commit or branch switch.
    pub fn invalidate(&self) {
        if let Source::Git {
            revs,
            commits_batch,
            ..
        } = &self.source
        {
            *revs.lock().unwrap() = None;
            *commits_batch.lock().unwrap() = None;
        }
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
        if let Some(resolved) = revs.lock().unwrap().as_ref() {
            return Ok(resolved.clone());
        }
        let commit = rev_parse::resolve_or_empty(&self.repo, "HEAD")?;
        let next = Revs::worktree_against(commit);
        let mut guard = revs.lock().unwrap();
        Ok(guard.get_or_insert(next).clone())
    }
}
