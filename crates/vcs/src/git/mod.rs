//! Git command runners and parsers.
//!
//! Each module handles one Git command. The repository layer converts parsed
//! records into the shared `file-types` vocabulary.

pub mod cat_file;
pub mod diff;
pub mod log;
pub mod merge_base;
pub mod refs;
pub mod rev_parse;
pub mod run;
pub mod search;
pub mod stage;
pub mod status;
pub mod worktree;

use file_types::{CommitHash, DiffVersion, File, FileContent, Rev, Revs};

use crate::Repo;
use crate::error::Result;
use crate::repository::{RangeBase, RevisionRange};
use status::{Entry, Untracked};

/// Which git command answers a comparison.
pub enum GitCommand {
    /// `git status` — yields two comparisons (index vs HEAD, worktree vs index).
    Worktree,
    /// `git diff <args>` — one comparison.
    Diff { args: Vec<String>, revs: Revs },
}

/// Returns the first parent commit, or the empty tree hash for a root commit.
pub(crate) fn parent_or_empty(first_parent: Option<&str>) -> CommitHash {
    first_parent
        .map(CommitHash::new)
        .unwrap_or_else(|| CommitHash::new(rev_parse::EMPTY_TREE))
}

/// Resolves revision names to commit hashes and picks the command shape.
pub fn resolve_command(repo: &Repo, revision_range: &RevisionRange) -> Result<GitCommand> {
    Ok(match revision_range {
        RevisionRange::Worktree => GitCommand::Worktree,
        RevisionRange::Commit(rev) => {
            let oid = rev_parse::resolve(repo, rev)?;
            let detail = log::detail(repo, oid.as_str())?;
            let before = parent_or_empty(detail.entry.parents.first().map(String::as_str));
            GitCommand::Diff {
                args: vec![before.as_str().to_owned(), oid.as_str().to_owned()],
                revs: Revs::new(Rev::Commit(before), Rev::Commit(oid)),
            }
        }
        RevisionRange::WorkingTree { from, base } => {
            let from_oid = rev_parse::resolve(repo, from)?;
            let start = match base {
                RangeBase::Direct => from_oid,
                RangeBase::MergeBase => {
                    let head_oid = rev_parse::resolve(repo, "HEAD")?;
                    merge_base::run(repo, from_oid.as_str(), head_oid.as_str())?
                }
            };
            GitCommand::Diff {
                args: vec![start.as_str().to_owned()],
                revs: Revs::new(Rev::Commit(start), Rev::Worktree),
            }
        }
        RevisionRange::Range { from, to, base } => {
            // Resolve both sides first so unknown revisions report `UnknownRevision`
            // and `merge-base` plus `diff` see immutable commit hashes.
            let first = rev_parse::resolve(repo, from)?;
            let second = rev_parse::resolve(repo, to)?;
            let start = match base {
                RangeBase::Direct => first,
                RangeBase::MergeBase => merge_base::run(repo, first.as_str(), second.as_str())?,
            };
            GitCommand::Diff {
                args: vec![start.as_str().to_owned(), second.as_str().to_owned()],
                revs: Revs::new(Rev::Commit(start), Rev::Commit(second)),
            }
        }
        RevisionRange::Staged(rev) => {
            let hash = rev_parse::resolve(repo, rev)?;
            GitCommand::Diff {
                args: vec!["--cached".to_owned(), hash.as_str().to_owned()],
                revs: Revs::new(Rev::Commit(hash), Rev::Index),
            }
        }
    })
}

/// Lists changed paths using Git's porcelain-v2 status format.
pub fn status_entries(
    repo: &Repo,
    untracked: Untracked,
    pathspec: &[String],
) -> Result<Vec<Entry>> {
    let mut args = vec![
        "status",
        "--porcelain=v2",
        "-z",
        untracked.flag(),
        // Keep rename detection consistent with diff commands.
        "--find-renames",
    ];
    if !pathspec.is_empty() {
        args.push("--");
        args.extend(pathspec.iter().map(String::as_str));
    }
    status::parse(&run::run(&repo.root, &args)?)
}

/// Reads one file side from disk or Git, applying checkout filters when needed.
pub fn read(
    repo: &Repo,
    blobs: &mut cat_file::Batch,
    file: &File,
    version: DiffVersion,
) -> Result<FileContent> {
    let Some(path) = file.path_of_version(version).cloned() else {
        return Ok(FileContent::Absent);
    };
    match file.rev(version).stored() {
        None => Ok(FileContent::from_bytes(worktree::read(&path)?)),
        Some(rev) => {
            // When comparing against the worktree, apply checkout filters
            // (CRLF, smudge) so the stored side matches what's on disk.
            if file.rev(version.other()) == &Rev::Worktree {
                return Ok(FileContent::from_bytes(cat_file::read_filtered(
                    repo, rev, &path,
                )?));
            }
            Ok(FileContent::from_bytes(blobs.read(rev, &path)?))
        }
    }
}
