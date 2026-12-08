//! Lists commit history as VCS-agnostic [`Commit`] records.

use std::collections::HashMap;

use file_types::{CommitHash, File, Rev, Revs};

use crate::git::diff::{name_status, numstat};
use crate::git::log::{self, Entry, Order, Scope};
use crate::git::{refs, rev_parse, search};

pub use crate::git::search::{SearchCancel, SearchCursor};

use super::Repository;
use super::list::{GitLineStats, apply_stats_to_file, diff_entry_to_file};

/// Ordering for [`Repository::list_commits`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitOrder {
    /// Keeps branches grouped together (`--topo-order`).
    #[default]
    Topological,
    /// Orders by committer timestamp while keeping parents below children (`--date-order`).
    CommitDate,
    /// Orders by author timestamp while keeping parents below children (`--author-date-order`).
    AuthorDate,
}

impl CommitOrder {
    fn git_order(self) -> Order {
        match self {
            CommitOrder::Topological => Order::Topological,
            CommitOrder::CommitDate => Order::CommitDate,
            CommitOrder::AuthorDate => Order::AuthorDate,
        }
    }
}

/// One commit in repository history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: CommitHash,
    pub parents: Vec<CommitHash>,
    /// Whether this commit is currently checked out.
    pub current: bool,
    /// Whether `refs/remotes/origin/HEAD` points to this commit.
    pub origin_head: bool,
    pub branches: Vec<String>,
    pub remotes: Vec<String>,
    pub tags: Vec<String>,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub timestamp: i64,
}

impl Commit {
    /// Whether this commit matches `rev` by `HEAD`, commit hash/prefix, branch, remote, or tag.
    pub fn matches_rev(&self, rev: &str) -> bool {
        if rev == "HEAD" {
            return self.current;
        }
        let hash = self.hash.as_str();
        hash == rev
            || hash.starts_with(rev)
            || rev.starts_with(hash)
            || self.branches.iter().any(|branch| branch == rev)
            || self.remotes.iter().any(|remote| remote == rev)
            || self.tags.iter().any(|tag| tag == rev)
    }

    /// Merges non-empty metadata fields from `source` into `self`.
    pub fn merge_metadata(&mut self, source: &Self) {
        if !self.current && source.current {
            self.current = true;
        }
        if !self.origin_head && source.origin_head {
            self.origin_head = true;
        }
        if self.parents.is_empty() && !source.parents.is_empty() {
            self.parents = source.parents.clone();
        }
        if self.branches.is_empty() && !source.branches.is_empty() {
            self.branches = source.branches.clone();
        }
        if self.remotes.is_empty() && !source.remotes.is_empty() {
            self.remotes = source.remotes.clone();
        }
        if self.tags.is_empty() && !source.tags.is_empty() {
            self.tags = source.tags.clone();
        }
    }

    /// Whether `token` (lowercase) matches `HEAD`, a branch, a remote, or a tag on this commit.
    pub fn matches_ref_token(&self, token: &str) -> bool {
        (self.current && "head".contains(token))
            || self
                .branches
                .iter()
                .any(|b| b.to_lowercase().contains(token))
            || self
                .remotes
                .iter()
                .any(|r| r.to_lowercase().contains(token))
            || self.tags.iter().any(|tag| {
                let tl = tag.to_lowercase();
                tl.contains(token) || format!("tag: {tl}").contains(token)
            })
    }

    /// Whether all lowercase `tokens` match this commit's locally stored fields.
    pub fn matches_tokens(&self, tokens: &[String]) -> bool {
        if tokens.is_empty() {
            return true;
        }
        let hash_lower = self.hash.as_str().to_lowercase();
        let subject_lower = self.subject.to_lowercase();
        let author_lower = self.author.to_lowercase();
        let date_lower = self.date.to_lowercase();

        tokens.iter().all(|token| {
            let t = token.as_str();
            self.matches_ref_token(t)
                || hash_matches_token(&hash_lower, t)
                || subject_lower.contains(t)
                || author_lower.contains(t)
                || date_lower.contains(t)
        })
    }
}

fn is_hex_sha(token: &str) -> bool {
    (4..=40).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hash_matches_token(hash_lower: &str, token: &str) -> bool {
    hash_lower.contains(token)
        || (is_hex_sha(token) && (hash_lower.starts_with(token) || token.starts_with(hash_lower)))
}

/// Merges ref and parent metadata from `sources` into `commits` by hash.
pub fn hydrate_commits(commits: &mut [Commit], sources: &[Commit]) {
    if commits.is_empty() || sources.is_empty() {
        return;
    }
    let mut by_hash: HashMap<&CommitHash, &Commit> = HashMap::with_capacity(sources.len());
    for source in sources {
        by_hash.entry(&source.hash).or_insert(source);
    }
    for commit in commits {
        if let Some(tip) = by_hash.get(&commit.hash) {
            commit.merge_metadata(tip);
        }
    }
}

/// Full metadata, message, and first-parent changed files for one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub commit: Commit,
    pub full_hash: CommitHash,
    pub author_email: String,
    /// Commit message body after the subject line (trimmed of trailing whitespace; empty when none).
    pub body: String,
    /// First-parent changed files with line stats (`--root` for root commits, `-m --first-parent` for merges).
    pub files: Vec<File>,
}

/// Finds the first commit in `commits` matching `rev`.
pub fn find_commit<'a>(rev: &str, commits: &'a [Commit]) -> Option<&'a Commit> {
    commits.iter().find(|commit| commit.matches_rev(rev))
}

/// Returns the currently checked-out commit, if present in `commits`.
pub fn head_commit(commits: &[Commit]) -> Option<&Commit> {
    commits.iter().find(|commit| commit.current)
}

/// Whether `rev` names the currently checked-out commit (`HEAD` or a ref/hash on it).
pub fn is_head_rev(rev: &str, commits: &[Commit]) -> bool {
    rev == "HEAD" || find_commit(rev, commits).is_some_and(|commit| commit.current)
}

/// Reference scope for [`Repository::list_commits`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CommitScope {
    /// Walks `HEAD`, `@{upstream}`, and default trunk branches (`main`/`master` + `origin/*`),
    /// falling back to all refs when none of those exist.
    #[default]
    Smart,
    /// Walks `--branches --tags --remotes` (and `HEAD` when detached).
    All,
}

impl CommitScope {
    fn git_scope(self) -> Scope {
        match self {
            CommitScope::Smart => Scope::Smart,
            CommitScope::All => Scope::All,
        }
    }
}

impl Repository {
    /// Lists up to `limit` commits in `order` and `scope`, skipping the first `skip`.
    pub fn list_commits(
        &self,
        order: CommitOrder,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> crate::Result<Vec<Commit>> {
        if let super::Source::Fake(fake) = &self.source {
            return fake.list_commits(scope, skip, limit);
        }
        Ok(log::list(
            &self.repo,
            order.git_order(),
            scope.git_scope(),
            skip,
            limit,
        )?
        .into_iter()
        .map(entry_to_commit)
        .collect())
    }

    /// Resolves `revs` to deduplicated commits in caller order.
    pub fn resolve_commits(&self, revs: &[String]) -> crate::Result<Vec<Commit>> {
        if let super::Source::Fake(fake) = &self.source {
            return fake.resolve_commits(revs);
        }
        Ok(log::resolve(&self.repo, revs)?
            .into_iter()
            .map(entry_to_commit)
            .collect())
    }

    /// Lists all branches, remote-tracking refs, and tags sorted newest-first,
    /// coalesced in `O(N)` by target commit so ref badges render identically to commit rows.
    pub fn list_refs(&self) -> crate::Result<Vec<Commit>> {
        if let super::Source::Fake(fake) = &self.source {
            return fake.list_refs();
        }
        Ok(entries_to_ref_commits(refs::list(&self.repo)?))
    }

    /// Streams up to `limit` commit search matches for `query` starting from `cursor`,
    /// returning `Some(next_cursor)` when additional matches remain.
    pub fn search_commits_page(
        &self,
        query: &str,
        cursor: Option<&SearchCursor>,
        limit: usize,
        cancel: &SearchCancel,
        mut on_batch: impl FnMut(Vec<Commit>),
    ) -> crate::Result<Option<SearchCursor>> {
        match &self.source {
            super::Source::Fake(fake) => {
                fake.search_commits_page(query, cursor, limit, cancel, on_batch)
            }
            super::Source::Git {
                commits_batch,
                abbrev_len,
                ..
            } => search::stream_page(
                &self.repo,
                commits_batch,
                *abbrev_len,
                search::PageQuery {
                    query,
                    cursor,
                    limit,
                    cancel,
                },
                &mut |entries| {
                    on_batch(entries.into_iter().map(entry_to_commit).collect());
                },
            ),
        }
    }

    /// Searches the entire repository by commit message, author, or revision/hash prefix.
    pub fn search_commits(&self, query: &str, limit: usize) -> crate::Result<Vec<Commit>> {
        if let super::Source::Fake(fake) = &self.source {
            let mut results = Vec::new();
            fake.search_commits_page(query, None, limit, &SearchCancel::new(), |batch| {
                results.extend(batch);
            })?;
            return Ok(results);
        }
        let mut results = Vec::new();
        self.search_commits_page(query, None, limit, &SearchCancel::new(), |batch| {
            results.extend(batch);
        })?;
        // Keep `search_commits` returning full ref badges for standalone callers.
        if let Ok(refs) = self.list_refs() {
            hydrate_commits(&mut results, &refs);
        }
        Ok(results)
    }

    /// Loads full metadata, message body, and first-parent changed files for `hash`.
    pub fn commit_detail(&self, hash: &CommitHash) -> crate::Result<CommitDetail> {
        if let super::Source::Fake(fake) = &self.source {
            return fake.commit_detail(hash);
        }
        let oid = rev_parse::resolve(&self.repo, hash.as_str())?;
        let detail = log::detail(&self.repo, oid.as_str())?;
        let commit = entry_to_commit(detail.entry);
        let before = crate::git::parent_or_empty(commit.parents.first().map(CommitHash::as_str));
        let revs = Revs::new(
            Rev::Commit(before.clone()),
            Rev::Commit(commit.hash.clone()),
        );
        let diff_args = [before.as_str(), oid.as_str()];
        let counts = numstat::diff(&self.repo, &diff_args, &[])?;
        let stats = GitLineStats::new([(revs.after.clone(), counts)]);
        let files = name_status::run(&self.repo, &diff_args, &[])?
            .into_iter()
            .map(|change| {
                let file = diff_entry_to_file(change, &self.repo.root, revs.clone());
                apply_stats_to_file(file, &stats)
            })
            .collect();

        Ok(CommitDetail {
            commit,
            full_hash: CommitHash::new(detail.full_hash),
            author_email: detail.author_email,
            body: detail.body,
            files,
        })
    }
}

fn entries_to_ref_commits(entries: Vec<refs::Entry>) -> Vec<Commit> {
    let mut commits: Vec<Commit> = Vec::with_capacity(entries.len());
    let mut by_hash: HashMap<String, usize> = HashMap::with_capacity(entries.len());

    for entry in entries {
        let index = match by_hash.get(&entry.hash).copied() {
            Some(index) => index,
            None => {
                let index = commits.len();
                by_hash.insert(entry.hash.clone(), index);
                commits.push(Commit {
                    hash: CommitHash::new(entry.hash),
                    parents: Vec::new(),
                    current: false,
                    origin_head: false,
                    branches: Vec::new(),
                    remotes: Vec::new(),
                    tags: Vec::new(),
                    subject: entry.subject,
                    author: entry.author,
                    date: entry.date,
                    timestamp: entry.timestamp,
                });
                index
            }
        };
        let commit = &mut commits[index];
        if let Some(branch) = entry.refname.strip_prefix("refs/heads/") {
            if entry.current {
                commit.current = true;
                commit.branches.insert(0, branch.to_owned());
            } else {
                commit.branches.push(branch.to_owned());
            }
        } else if entry.refname == "refs/remotes/origin/HEAD" {
            commit.origin_head = true;
        } else if let Some(remote) = entry.refname.strip_prefix("refs/remotes/") {
            if !remote.ends_with("/HEAD") {
                commit.remotes.push(remote.to_owned());
            }
        } else if let Some(tag) = entry.refname.strip_prefix("refs/tags/") {
            commit.tags.push(tag.to_owned());
        }
    }
    commits
}

fn entry_to_commit(entry: Entry) -> Commit {
    let mut current = false;
    let mut origin_head = false;
    let mut branches = Vec::new();
    let mut remotes = Vec::new();
    let mut tags = Vec::new();

    for decoration in entry.decorations {
        if decoration == "HEAD" {
            current = true;
        } else if let Some(target) = decoration.strip_prefix("HEAD -> ") {
            current = true;
            if let Some(branch) = target.strip_prefix("refs/heads/") {
                branches.push(branch.to_owned());
            } else {
                branches.push(target.to_owned());
            }
        } else if let Some(tag) = decoration.strip_prefix("tag: ") {
            let name = tag.strip_prefix("refs/tags/").unwrap_or(tag);
            tags.push(name.to_owned());
        } else if let Some(branch) = decoration.strip_prefix("refs/heads/") {
            branches.push(branch.to_owned());
        } else if decoration == "refs/remotes/origin/HEAD"
            || decoration.starts_with("refs/remotes/origin/HEAD -> ")
        {
            origin_head = true;
            if let Some(remote) = decoration
                .strip_prefix("refs/remotes/origin/HEAD -> ")
                .and_then(|target| target.strip_prefix("refs/remotes/"))
                && !remotes.iter().any(|seen| seen == remote)
            {
                remotes.push(remote.to_owned());
            }
        } else if let Some(remote) = decoration.strip_prefix("refs/remotes/")
            && !remote.ends_with("/HEAD")
            && !remotes.iter().any(|seen| seen == remote)
        {
            remotes.push(remote.to_owned());
        }
    }

    Commit {
        hash: CommitHash::new(entry.hash),
        parents: entry.parents.into_iter().map(CommitHash::new).collect(),
        current,
        origin_head,
        branches,
        remotes,
        tags,
        subject: entry.subject,
        author: entry.author,
        date: entry.date,
        timestamp: entry.timestamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(decorations: &[&str]) -> Entry {
        Entry {
            hash: "8339837".to_owned(),
            parents: vec!["09d43b9".to_owned()],
            decorations: decorations.iter().map(|s| (*s).to_owned()).collect(),
            subject: "subject".to_owned(),
            author: "Author".to_owned(),
            date: "2026-09-09".to_owned(),
            timestamp: 0,
        }
    }

    #[test]
    fn strips_git_decoration_prefixes_and_marks_checked_out_branch() {
        let commit = entry_to_commit(entry(&[
            "HEAD -> refs/heads/feat/revs",
            "tag: refs/tags/v1.0.0",
            "refs/remotes/origin/main",
            "refs/remotes/origin/HEAD",
            "refs/heads/main",
        ]));
        assert!(commit.current);
        assert!(commit.origin_head);
        assert_eq!(commit.branches, vec!["feat/revs", "main"]);
        assert_eq!(commit.remotes, vec!["origin/main"]);
        assert_eq!(commit.tags, vec!["v1.0.0"]);
    }

    #[test]
    fn detached_checkout_marks_current_without_inventing_a_branch() {
        let commit = entry_to_commit(entry(&[
            "HEAD",
            "refs/remotes/upstream/feat/topic",
            "refs/heads/origin-local",
        ]));
        assert!(commit.current);
        assert_eq!(commit.branches, vec!["origin-local"]);
        assert_eq!(commit.remotes, vec!["upstream/feat/topic"]);
        assert!(commit.tags.is_empty());
    }
}
