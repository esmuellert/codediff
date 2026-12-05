//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use file_types::{CommitHash, File, RepoPath, Rev, Revs};
use loom::Resolver;
use vcs::{Commit, CommitDetail, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::WorkPool;
use super::lru::Lru;

mod hooks;

const PREFETCH_COMMIT_LIMIT: usize = 501;
const FILE_LIST_CACHE_CAPACITY: usize = 8;
const COMMIT_DETAIL_CACHE_CAPACITY: usize = 32;

struct CommitCache {
    epoch: u64,
    smart: Option<(usize, Vec<Commit>)>,
    all: Option<(usize, Vec<Commit>)>,
    refs: Option<Vec<Commit>>,
    files: Lru<RevisionRange, Vec<File>>,
    details: Lru<CommitHash, CommitDetail>,
}

impl Default for CommitCache {
    fn default() -> Self {
        Self {
            epoch: 0,
            smart: None,
            all: None,
            refs: None,
            files: Lru::new(FILE_LIST_CACHE_CAPACITY),
            details: Lru::new(COMMIT_DETAIL_CACHE_CAPACITY),
        }
    }
}

impl CommitCache {
    fn store_files(&mut self, range: RevisionRange, listed: &[File]) {
        self.files.insert(range, listed.to_vec());
    }

    fn read_files(&mut self, range: &RevisionRange) -> Option<Vec<File>> {
        self.files.get(range).cloned()
    }

    fn invalidate_files(&mut self, refresh: watcher::Refresh) {
        self.files
            .retain(|range, _| !range_matches_refresh(range, refresh));
    }

    fn store_page(&mut self, scope: CommitScope, limit: usize, commits: &[Commit]) {
        let slot = match scope {
            CommitScope::Smart => &mut self.smart,
            CommitScope::All => &mut self.all,
        };
        if !slot.as_ref().is_some_and(|(cached, _)| *cached > limit) {
            *slot = Some((limit, commits.to_vec()));
        }
    }

    fn read_page(&self, scope: CommitScope, limit: usize) -> Option<Vec<Commit>> {
        let (cached, commits) = match scope {
            CommitScope::Smart => self.smart.as_ref()?,
            CommitScope::All => self.all.as_ref()?,
        };
        (*cached >= limit).then(|| commits[..limit.min(commits.len())].to_vec())
    }

    fn resolve(&self, revs: &[String]) -> Option<Vec<Commit>> {
        let sources: Vec<&[Commit]> = [
            self.smart.as_ref().map(|(_, c)| c.as_slice()),
            self.all.as_ref().map(|(_, c)| c.as_slice()),
            self.refs.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!sources.is_empty()).then_some(())?;
        let mut out = Vec::new();
        for rev in revs {
            let c = sources.iter().find_map(|s| find_commit(rev, s))?;
            if !out.iter().any(|seen: &Commit| seen.hash == c.hash) {
                out.push(c.clone());
            }
        }
        Some(out)
    }
}

#[derive(Default)]
struct StageQueue {
    pending: VecDeque<(RepoPath, Rev)>,
    running: bool,
}

/// Lists changed files, lists commits, searches history, and toggles staging on a [`WorkPool`].
#[derive(Clone)]
pub struct VcsService {
    pool: WorkPool,
    repo: Arc<Repository>,
    cache: Arc<Mutex<CommitCache>>,
    stage_queue: Arc<Mutex<StageQueue>>,
}

impl VcsService {
    /// Creates a [`VcsService`] sharing `pool` backed by `repo`.
    pub fn new(pool: WorkPool, repo: Repository) -> Self {
        Self {
            pool,
            repo: Arc::new(repo),
            cache: Arc::new(Mutex::new(CommitCache::default())),
            stage_queue: Arc::new(Mutex::new(StageQueue::default())),
        }
    }

    /// Creates a [`VcsService`] sharing `pool` with in-memory fake repository callbacks.
    pub fn fake(
        pool: WorkPool,
        list_files: impl FnMut(&RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(CommitScope, usize) -> Result<Vec<Commit>, String> + Send + 'static,
    ) -> Self {
        Self::new(pool, Repository::fake(list_files, list_commits))
    }

    fn cached_commits(&self, scope: CommitScope, skip: usize, limit: usize) -> Option<Vec<Commit>> {
        (skip == 0)
            .then(|| self.cache.lock().unwrap().read_page(scope, limit))
            .flatten()
    }

    /// Reads cached changed files synchronously on Frame 0 when available.
    fn cached_files(&self, range: &RevisionRange) -> Option<Vec<File>> {
        self.cache.lock().unwrap().read_files(range)
    }

    /// Reads a cached commit detail synchronously on Frame 0 when available.
    fn cached_commit_detail(&self, hash: &CommitHash) -> Option<CommitDetail> {
        self.cache.lock().unwrap().details.get(hash).cloned()
    }

    /// Reads prefetched repository refs synchronously on Frame 0 when cached.
    fn cached_refs(&self) -> Option<Vec<Commit>> {
        self.cache.lock().unwrap().refs.clone()
    }

    /// Resolves `revs` synchronously on Frame 0 when every revision is already cached.
    fn cached_resolved_commits(&self, revs: &[String]) -> Option<Vec<Commit>> {
        self.cache.lock().unwrap().resolve(revs)
    }

    fn spawn_query<T: Send + 'static>(
        &self,
        resolver: Resolver<Result<T, String>>,
        compute: impl FnOnce(&Repository) -> Result<T, String> + Send + 'static,
    ) {
        let repo = Arc::clone(&self.repo);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let _ = resolver.resolve(compute(&repo));
        });
    }

    fn spawn_prefetch<T: Send + 'static>(
        &self,
        epoch: u64,
        compute: impl FnOnce(&Repository) -> vcs::Result<T> + Send + 'static,
        store: impl FnOnce(&mut CommitCache, T) + Send + 'static,
    ) {
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok(value) = compute(&repo) {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    store(&mut guard, value);
                }
            }
        });
    }

    /// Lists changed files on the normal queue and delivers into `resolver`.
    pub fn list_files(&self, range: RevisionRange, resolver: Resolver<Result<Vec<File>, String>>) {
        let epoch = self.cache.lock().unwrap().epoch;
        let cache = Arc::clone(&self.cache);
        self.spawn_query(resolver, move |repo| {
            tracing::info!("listing files");
            let result = repo
                .get_changed_files(&range, &[])
                .map_err(|e| match e {
                    vcs::Error::Fake(msg) => msg,
                    other => format!(
                        "{:#}",
                        anyhow::Error::new(other).context("listing changed files and line counts")
                    ),
                })
                .inspect(|files| tracing::info!(count = files.len(), "listed files"));
            if let Ok(files) = &result {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.store_files(range, files);
                }
            }
            result
        });
    }

    /// Lists commits on the normal queue and delivers into `resolver`.
    pub fn list_commits(
        &self,
        scope: CommitScope,
        skip: usize,
        limit: usize,
        resolver: Resolver<Result<Vec<Commit>, String>>,
    ) {
        if let Some(page) = self.cached_commits(scope, skip, limit) {
            let _ = resolver.resolve(Ok(page));
            return;
        }
        let epoch = self.cache.lock().unwrap().epoch;
        let cache = Arc::clone(&self.cache);
        self.spawn_query(resolver, move |repo| {
            let result = repo
                .list_commits(CommitOrder::Topological, scope, skip, limit)
                .map_err(|e| format!("{e:#}"));
            if skip == 0
                && let Ok(commits) = &result
            {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.store_page(scope, limit, commits);
                }
            }
            result
        });
    }

    /// Lists repository refs on the normal queue and delivers into `resolver`.
    pub fn list_refs(&self, resolver: Resolver<Result<Vec<Commit>, String>>) {
        if let Some(refs) = self.cached_refs() {
            let _ = resolver.resolve(Ok(refs));
            return;
        }
        let epoch = self.cache.lock().unwrap().epoch;
        let cache = Arc::clone(&self.cache);
        self.spawn_query(resolver, move |repo| {
            let result = repo.list_refs().map_err(|e| format!("{e:#}"));
            if let Ok(refs) = &result {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.refs = Some(refs.clone());
                }
            }
            result
        });
    }

    /// Searches commits on the normal queue and delivers into `resolver`.
    pub fn search_commits(
        &self,
        query: String,
        limit: usize,
        resolver: Resolver<Result<Vec<Commit>, String>>,
    ) {
        let trimmed = query.trim();
        if limit == 0 || trimmed.is_empty() {
            let _ = resolver.resolve(Ok(Vec::new()));
            return;
        }
        let query = trimmed.to_owned();
        self.spawn_query(resolver, move |repo| {
            repo.search_commits(&query, limit)
                .map_err(|e| format!("{e:#}"))
        });
    }

    pub fn prefetch_commits(&self) {
        let epoch = self.cache.lock().unwrap().epoch;
        self.spawn_prefetch(
            epoch,
            |repo| {
                repo.list_commits(
                    CommitOrder::Topological,
                    CommitScope::Smart,
                    0,
                    PREFETCH_COMMIT_LIMIT,
                )
            },
            |guard, commits| {
                guard.store_page(CommitScope::Smart, PREFETCH_COMMIT_LIMIT, &commits);
            },
        );
        self.spawn_prefetch(
            epoch,
            |repo| repo.list_refs(),
            |guard, refs| {
                guard.refs = Some(refs);
            },
        );
    }

    pub fn invalidate(&self, refresh: watcher::Refresh) {
        if refresh.head || refresh.refs {
            self.invalidate_commits();
        } else if refresh.worktree || refresh.index {
            self.cache.lock().unwrap().invalidate_files(refresh);
        }
    }

    pub fn invalidate_commits(&self) {
        self.repo.invalidate();
        let mut guard = self.cache.lock().unwrap();
        guard.epoch += 1;
        guard.smart = None;
        guard.all = None;
        guard.refs = None;
        guard.files.clear();
        guard.details.clear();
    }

    /// Loads full metadata, message body, and changed files for `hash` on the normal queue.
    pub fn commit_detail(
        &self,
        hash: CommitHash,
        resolver: Resolver<Result<CommitDetail, String>>,
    ) {
        if let Some(detail) = self.cached_commit_detail(&hash) {
            let _ = resolver.resolve(Ok(detail));
            return;
        }
        let epoch = self.cache.lock().unwrap().epoch;
        let cache = Arc::clone(&self.cache);
        self.spawn_query(resolver, move |repo| {
            let result = repo.commit_detail(&hash).map_err(|e| match e {
                vcs::Error::Fake(msg) => msg,
                other => format!("{other:#}"),
            });
            if let Ok(detail) = &result {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.details.insert(hash, detail.clone());
                }
            }
            result
        });
    }

    /// Resolves `revs` on the normal queue and delivers into `resolver`.
    pub fn resolve_commits(
        &self,
        revs: Vec<String>,
        resolver: Resolver<Result<Vec<Commit>, String>>,
    ) {
        if let Some(resolved) = self.cached_resolved_commits(&revs) {
            let _ = resolver.resolve(Ok(resolved));
            return;
        }
        self.spawn_query(resolver, move |repo| {
            repo.resolve_commits(&revs).map_err(|e| format!("{e:#}"))
        });
    }

    pub fn toggle_stage(&self, path: &RepoPath, revs: &Revs) {
        if !matches!(revs.after, Rev::Index | Rev::Worktree) {
            return;
        }
        self.invalidate(watcher::Refresh {
            worktree: true,
            index: true,
            ..watcher::Refresh::default()
        });
        let mut queue = self.stage_queue.lock().unwrap();
        queue.pending.push_back((path.clone(), revs.after.clone()));
        if queue.running {
            return;
        }
        queue.running = true;
        drop(queue);

        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        let stage_queue = Arc::clone(&self.stage_queue);
        self.pool.spawn(move || {
            loop {
                let next = {
                    let mut queue = stage_queue.lock().unwrap();
                    match queue.pending.pop_front() {
                        Some(item) => item,
                        None => {
                            queue.running = false;
                            return;
                        }
                    }
                };
                let _ = match next.1 {
                    Rev::Index => repo.unstage(next.0.as_str()),
                    Rev::Worktree => repo.stage(next.0.as_str()),
                    Rev::Conflict(_) | Rev::Commit(_) => Ok(()),
                };
                cache.lock().unwrap().invalidate_files(watcher::Refresh {
                    worktree: true,
                    index: true,
                    ..watcher::Refresh::default()
                });
            }
        });
    }
}

pub(super) fn range_matches_refresh(range: &RevisionRange, refresh: watcher::Refresh) -> bool {
    match range {
        RevisionRange::Worktree => !refresh.is_empty(),
        RevisionRange::Against(_) => refresh.worktree || refresh.head || refresh.refs,
        RevisionRange::Staged(_) => refresh.index || refresh.head || refresh.refs,
        RevisionRange::Between(_, _) | RevisionRange::MergeBase(_, _) => {
            refresh.head || refresh.refs
        }
    }
}
