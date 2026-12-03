//! In-memory fake repository operations for tests and stories.

use std::path::Path;
use std::sync::{Arc, Mutex};

use file_types::File;

use crate::error::Error;
use crate::repo::Repo;

use super::{Commit, CommitScope, Repository, RevisionRange, Source, find_commit};

type FilesCallback = Box<
    dyn FnMut(&Path, &RevisionRange) -> std::result::Result<Vec<File>, String> + Send + 'static,
>;
type CommitsCallback = Box<
    dyn FnMut(&Path, CommitScope, usize) -> std::result::Result<Vec<Commit>, String>
        + Send
        + 'static,
>;

#[derive(Clone)]
pub(super) struct Fake {
    files: Arc<Mutex<FilesCallback>>,
    commits: Arc<Mutex<CommitsCallback>>,
}

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake").finish_non_exhaustive()
    }
}

/// Shared callbacks for opening in-memory [`Repository`] instances at arbitrary paths.
#[derive(Clone)]
pub struct FakeOpener(Fake);

impl FakeOpener {
    /// Wraps `list_files` and `list_commits` callbacks so any requested path opens a fake [`Repository`].
    pub fn new(
        list_files: impl FnMut(&Path, &RevisionRange) -> std::result::Result<Vec<File>, String>
        + Send
        + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> std::result::Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        Self(Fake {
            files: Arc::new(Mutex::new(Box::new(list_files))),
            commits: Arc::new(Mutex::new(Box::new(list_commits))),
        })
    }

    /// Opens an in-memory [`Repository`] rooted at `path` backed by these callbacks.
    pub fn open(&self, path: &Path) -> Repository {
        Repository {
            repo: Repo {
                root: path.to_path_buf(),
                control_dir: path.join(".git"),
            },
            source: Source::Fake(self.0.clone()),
        }
    }
}

impl Repository {
    /// Creates an in-memory [`Repository`] rooted at `path` backed by `list_files` and `list_commits`.
    pub fn fake(
        path: &Path,
        list_files: impl FnMut(&Path, &RevisionRange) -> std::result::Result<Vec<File>, String>
        + Send
        + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> std::result::Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        FakeOpener::new(list_files, list_commits).open(path)
    }
}

impl Fake {
    pub(super) fn list_files(
        &self,
        root: &Path,
        range: &RevisionRange,
    ) -> crate::Result<Vec<File>> {
        (self.files.lock().unwrap())(root, range).map_err(Error::Fake)
    }

    pub(super) fn list_commits(
        &self,
        root: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> crate::Result<Vec<Commit>> {
        let listed = (self.commits.lock().unwrap())(root, scope, skip.saturating_add(limit))
            .map_err(Error::Fake)?;
        Ok(listed.into_iter().skip(skip).take(limit).collect())
    }

    pub(super) fn list_refs(&self, root: &Path) -> crate::Result<Vec<Commit>> {
        let listed = (self.commits.lock().unwrap())(root, CommitScope::All, usize::MAX)
            .map_err(Error::Fake)?;
        Ok(listed
            .into_iter()
            .filter(|c| !c.branches.is_empty() || !c.remotes.is_empty() || !c.tags.is_empty())
            .collect())
    }

    pub(super) fn search_commits(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
    ) -> crate::Result<Vec<Commit>> {
        let all = (self.commits.lock().unwrap())(root, CommitScope::All, usize::MAX)
            .map_err(Error::Fake)?;
        Ok(search_slice(&all, query, limit))
    }

    pub(super) fn resolve_commits(
        &self,
        root: &Path,
        revs: &[String],
    ) -> crate::Result<Vec<Commit>> {
        let all = (self.commits.lock().unwrap())(root, CommitScope::All, usize::MAX)
            .map_err(Error::Fake)?;
        let mut out = Vec::new();
        for rev in revs {
            if let Some(c) = find_commit(rev, &all)
                && !out.iter().any(|seen: &Commit| seen.hash == c.hash)
            {
                out.push(c.clone());
            }
        }
        Ok(out)
    }
}

fn search_slice(commits: &[Commit], query: &str, limit: usize) -> Vec<Commit> {
    let needle = query.trim().to_lowercase();
    if limit == 0 || needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if (4..=40).contains(&needle.len())
        && needle.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(exact) = commits.iter().find(|c| {
            let h = c.hash.as_str().to_lowercase();
            h.starts_with(&needle) || needle.starts_with(&h)
        })
    {
        out.push(exact.clone());
    }
    for c in commits {
        if out.len() >= limit {
            break;
        }
        let hit = c.subject.to_lowercase().contains(&needle)
            || c.author.to_lowercase().contains(&needle)
            || c.hash.as_str().to_lowercase().contains(&needle);
        if hit && !out.iter().any(|seen| seen.hash == c.hash) {
            out.push(c.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use file_types::CommitHash;

    use crate::{Commit, CommitOrder, CommitScope, Repository, RevisionRange};

    fn commit(hash: &str, subject: &str, branches: &[&str], tags: &[&str]) -> Commit {
        Commit {
            hash: CommitHash::new(hash),
            parents: Vec::new(),
            current: branches.contains(&"main"),
            branches: branches.iter().map(|s| (*s).to_owned()).collect(),
            remotes: Vec::new(),
            tags: tags.iter().map(|s| (*s).to_owned()).collect(),
            subject: subject.to_owned(),
            author: "Alice".to_owned(),
            date: "2026-12-03".to_owned(),
        }
    }

    #[test]
    fn fake_repository_applies_pagination_ref_filtering_search_and_resolution() {
        let history = vec![
            commit("aaaa1111", "feat: add pool", &["main"], &[]),
            commit("bbbb2222", "chore: internal", &[], &[]),
            commit("cccc3333", "release v1", &[], &["v1.0.0"]),
        ];
        let repo = Repository::fake(
            Path::new("/virtual"),
            |_, _| Err("disk offline".to_owned()),
            move |_, _, limit| Ok(history.iter().take(limit).cloned().collect()),
        );
        assert_eq!(repo.repo_path().root, Path::new("/virtual"));
        assert_eq!(
            repo.get_changed_files(&RevisionRange::Worktree, &[])
                .unwrap_err()
                .to_string(),
            "disk offline"
        );

        let page = repo
            .list_commits(CommitOrder::Topological, CommitScope::Smart, 1, 1)
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].hash.as_str(), "bbbb2222");

        let refs = repo.list_refs().unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].hash.as_str(), "aaaa1111");
        assert_eq!(refs[1].hash.as_str(), "cccc3333");

        let hits = repo.search_commits("cccc", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].subject, "release v1");

        let resolved = repo
            .resolve_commits(&["HEAD".to_owned(), "v1.0.0".to_owned()])
            .unwrap();
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].hash.as_str(), "aaaa1111");
        assert_eq!(resolved[1].hash.as_str(), "cccc3333");
    }
}
