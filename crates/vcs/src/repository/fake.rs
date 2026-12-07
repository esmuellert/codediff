//! In-memory fake repository operations for tests and stories.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use file_types::{CommitHash, File};

use crate::error::Error;
use crate::repo::Repo;

use super::{
    Commit, CommitDetail, CommitScope, RangeBase, Repository, RevisionRange, SearchCancel,
    SearchCursor, Source, find_commit,
};

type FilesCallback =
    Box<dyn FnMut(&RevisionRange) -> std::result::Result<Vec<File>, String> + Send + 'static>;
type CommitsCallback =
    Box<dyn FnMut(CommitScope, usize) -> std::result::Result<Vec<Commit>, String> + Send + 'static>;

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

impl Repository {
    /// Creates an in-memory [`Repository`] backed by `list_files` and `list_commits`.
    pub fn fake(
        list_files: impl FnMut(&RevisionRange) -> std::result::Result<Vec<File>, String>
        + Send
        + 'static,
        list_commits: impl FnMut(CommitScope, usize) -> std::result::Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        Self {
            repo: Repo {
                root: PathBuf::new(),
                control_dir: PathBuf::new(),
            },
            source: Source::Fake(Fake {
                files: Arc::new(Mutex::new(Box::new(list_files))),
                commits: Arc::new(Mutex::new(Box::new(list_commits))),
            }),
        }
    }
}

impl Fake {
    pub(super) fn list_files(&self, range: &RevisionRange) -> crate::Result<Vec<File>> {
        (self.files.lock().unwrap())(range).map_err(Error::Fake)
    }

    pub(super) fn list_commits(
        &self,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> crate::Result<Vec<Commit>> {
        let listed = (self.commits.lock().unwrap())(scope, skip.saturating_add(limit))
            .map_err(Error::Fake)?;
        Ok(listed.into_iter().skip(skip).take(limit).collect())
    }

    pub(super) fn list_refs(&self) -> crate::Result<Vec<Commit>> {
        let listed =
            (self.commits.lock().unwrap())(CommitScope::All, usize::MAX).map_err(Error::Fake)?;
        Ok(listed
            .into_iter()
            .filter(|c| !c.branches.is_empty() || !c.remotes.is_empty() || !c.tags.is_empty())
            .collect())
    }

    pub(super) fn search_commits_page(
        &self,
        query: &str,
        cursor: Option<&SearchCursor>,
        limit: usize,
        cancel: &SearchCancel,
        mut on_batch: impl FnMut(Vec<Commit>),
    ) -> crate::Result<Option<SearchCursor>> {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let all =
            (self.commits.lock().unwrap())(CommitScope::All, usize::MAX).map_err(Error::Fake)?;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let skip = cursor.map_or(0, |c| c.stage_skip);
        let all_hits = search_slice(&all, query, usize::MAX);
        if limit == 0 || skip >= all_hits.len() {
            return Ok(None);
        }
        let end = skip.saturating_add(limit).min(all_hits.len());
        let page = all_hits[skip..end].to_vec();
        if !page.is_empty() && !cancel.is_cancelled() {
            on_batch(page);
        }
        if end < all_hits.len() && !cancel.is_cancelled() {
            Ok(Some(SearchCursor {
                stage: 1,
                stage_skip: end,
                seen: Default::default(),
            }))
        } else {
            Ok(None)
        }
    }

    pub(super) fn resolve_commits(&self, revs: &[String]) -> crate::Result<Vec<Commit>> {
        let all =
            (self.commits.lock().unwrap())(CommitScope::All, usize::MAX).map_err(Error::Fake)?;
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

    pub(super) fn commit_detail(&self, hash: &CommitHash) -> crate::Result<CommitDetail> {
        let all =
            (self.commits.lock().unwrap())(CommitScope::All, usize::MAX).map_err(Error::Fake)?;
        let found = find_commit(hash.as_str(), &all).ok_or_else(|| Error::UnknownRevision {
            rev: hash.as_str().to_owned(),
        })?;
        let base = found
            .parents
            .first()
            .map(|parent| parent.as_str().to_owned())
            .unwrap_or_else(|| crate::git::rev_parse::EMPTY_TREE.to_owned());
        let range = RevisionRange::Range {
            from: base,
            to: found.hash.as_str().to_owned(),
            base: RangeBase::Direct,
        };
        let files = self.list_files(&range)?;
        Ok(CommitDetail {
            commit: found.clone(),
            full_hash: found.hash.clone(),
            author_email: String::new(),
            body: String::new(),
            files,
        })
    }
}

fn search_slice(commits: &[Commit], query: &str, limit: usize) -> Vec<Commit> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if limit == 0 || tokens.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if tokens.len() == 1 {
        let needle = &tokens[0];
        if (4..=40).contains(&needle.len())
            && needle.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some(exact) = commits.iter().find(|c| {
                let h = c.hash.as_str().to_lowercase();
                h.starts_with(needle) || needle.starts_with(&h)
            })
        {
            out.push(exact.clone());
        }
    }
    for c in commits {
        if out.len() >= limit {
            break;
        }
        if commit_matches_tokens(c, &tokens) && !out.iter().any(|seen| seen.hash == c.hash) {
            out.push(c.clone());
        }
    }
    out
}

fn commit_matches_tokens(commit: &Commit, tokens: &[String]) -> bool {
    tokens.iter().all(|token| {
        let t = token.as_str();
        commit.subject.to_lowercase().contains(t)
            || commit.author.to_lowercase().contains(t)
            || commit.date.to_lowercase().contains(t)
            || commit.hash.as_str().to_lowercase().contains(t)
            || commit.branches.iter().any(|b| b.to_lowercase().contains(t))
            || commit.remotes.iter().any(|r| r.to_lowercase().contains(t))
            || commit.tags.iter().any(|tag| tag.to_lowercase().contains(t))
    })
}

#[cfg(test)]
mod tests {
    use file_types::CommitHash;

    use crate::{Commit, CommitOrder, CommitScope, Repository, RevisionRange};

    fn commit(hash: &str, subject: &str, branches: &[&str], tags: &[&str]) -> Commit {
        Commit {
            hash: CommitHash::new(hash),
            parents: Vec::new(),
            current: branches.contains(&"main"),
            origin_head: false,
            branches: branches.iter().map(|s| (*s).to_owned()).collect(),
            remotes: Vec::new(),
            tags: tags.iter().map(|s| (*s).to_owned()).collect(),
            subject: subject.to_owned(),
            author: "Alice".to_owned(),
            date: "2026-12-03".to_owned(),
            timestamp: 0,
        }
    }

    #[test]
    fn fake_repository_applies_pagination_ref_filtering_search_and_resolution() {
        let history = [
            commit("aaaa1111", "feat: add pool", &["main"], &[]),
            commit("bbbb2222", "chore: internal", &[], &[]),
            commit("cccc3333", "release v1", &[], &["v1.0.0"]),
        ];
        let repo = Repository::fake(
            |_| Err("disk offline".to_owned()),
            move |_, limit| Ok(history.iter().take(limit).cloned().collect()),
        );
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
