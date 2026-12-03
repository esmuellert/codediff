//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use file_types::{File, RepoPath, Rev, Revs};
use loom::Resolver;
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::WorkPool;

const PREFETCH_COMMIT_LIMIT: usize = 501;

#[derive(Default)]
struct CommitCache {
    epoch: u64,
    smart: Option<(usize, Vec<Commit>)>,
    all: Option<(usize, Vec<Commit>)>,
    refs: Option<Vec<Commit>>,
}

impl CommitCache {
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

    /// Reads a prefetched commit page synchronously on Frame 0 when cached.
    pub fn cached_commits(
        &self,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Option<Vec<Commit>> {
        (skip == 0)
            .then(|| self.cache.lock().unwrap().read_page(scope, limit))
            .flatten()
    }

    /// Reads prefetched repository refs synchronously on Frame 0 when cached.
    pub fn cached_refs(&self) -> Option<Vec<Commit>> {
        self.cache.lock().unwrap().refs.clone()
    }

    /// Resolves `revs` synchronously on Frame 0 when every revision is already cached.
    pub fn cached_resolved_commits(&self, revs: &[String]) -> Option<Vec<Commit>> {
        self.cache.lock().unwrap().resolve(revs)
    }

    /// Lists changed files on the normal queue and delivers into `resolver`.
    pub fn list_files(&self, range: RevisionRange, resolver: Resolver<Result<Vec<File>, String>>) {
        let repo = Arc::clone(&self.repo);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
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
            let _ = resolver.resolve(result);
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
        let epoch = {
            let guard = self.cache.lock().unwrap();
            if skip == 0
                && let Some(page) = guard.read_page(scope, limit)
            {
                let _ = resolver.resolve(Ok(page));
                return;
            }
            guard.epoch
        };
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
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
            let _ = resolver.resolve(result);
        });
    }

    /// Lists repository refs on the normal queue and delivers into `resolver`.
    pub fn list_refs(&self, resolver: Resolver<Result<Vec<Commit>, String>>) {
        let epoch = {
            let guard = self.cache.lock().unwrap();
            if let Some(refs) = guard.refs.clone() {
                let _ = resolver.resolve(Ok(refs));
                return;
            }
            guard.epoch
        };
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let result = repo.list_refs().map_err(|e| format!("{e:#}"));
            if let Ok(refs) = &result {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.refs = Some(refs.clone());
                }
            }
            let _ = resolver.resolve(result);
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
        let repo = Arc::clone(&self.repo);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let result = repo
                .search_commits(&query, limit)
                .map_err(|e| format!("{e:#}"));
            let _ = resolver.resolve(result);
        });
    }

    pub fn prefetch_commits(&self) {
        let epoch = self.cache.lock().unwrap().epoch;
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok(commits) = repo.list_commits(
                CommitOrder::Topological,
                CommitScope::Smart,
                0,
                PREFETCH_COMMIT_LIMIT,
            ) {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.store_page(CommitScope::Smart, PREFETCH_COMMIT_LIMIT, &commits);
                }
            }
        });

        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok(refs) = repo.list_refs() {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.refs = Some(refs);
                }
            }
        });
    }

    pub fn invalidate_commits(&self) {
        self.repo.invalidate();
        let mut guard = self.cache.lock().unwrap();
        guard.epoch += 1;
        guard.smart = None;
        guard.all = None;
        guard.refs = None;
    }

    /// Resolves `revs` on the normal queue and delivers into `resolver`.
    pub fn resolve_commits(
        &self,
        revs: Vec<String>,
        resolver: Resolver<Result<Vec<Commit>, String>>,
    ) {
        if let Some(resolved) = self.cache.lock().unwrap().resolve(&revs) {
            let _ = resolver.resolve(Ok(resolved));
            return;
        }
        let repo = Arc::clone(&self.repo);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let result = repo.resolve_commits(&revs).map_err(|e| format!("{e:#}"));
            let _ = resolver.resolve(result);
        });
    }

    pub fn toggle_stage(&self, path: &RepoPath, revs: &Revs) {
        if !matches!(revs.after, Rev::Index | Rev::Worktree) {
            return;
        }
        let mut queue = self.stage_queue.lock().unwrap();
        queue.pending.push_back((path.clone(), revs.after.clone()));
        if queue.running {
            return;
        }
        queue.running = true;
        drop(queue);

        let repo = Arc::clone(&self.repo);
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
            }
        });
    }
}
