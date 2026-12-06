//! `git merge-base` — where two branches parted.

use file_types::CommitHash;

use crate::Repo;
use crate::error::{Error, Result};
use crate::git::run as runner;

/// Returns the merge base used for an `a...b` comparison.
pub fn run(repo: &Repo, a: &str, b: &str) -> Result<CommitHash> {
    match runner::run_line(&repo.root, &["merge-base", "--end-of-options", a, b]) {
        Ok(text) => Ok(CommitHash::new(text)),
        Err(Error::Git {
            command,
            code: Some(1),
            stderr,
        }) if stderr.is_empty() => Err(Error::Git {
            command,
            code: Some(1),
            stderr: format!("no merge base between {a} and {b}"),
        }),
        Err(err) => Err(err),
    }
}
