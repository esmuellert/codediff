//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use file_types::{File, RepoPath, Rev, Revs};
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::{Resource, WorkPool};

const PREFETCH_COMMIT_LIMIT: usize = 501;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(80);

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
pub struct VcsService {
    pool: WorkPool,
    repo: Arc<Repository>,
    debounce: Duration,
    cache: Arc<Mutex<CommitCache>>,
    stage_queue: Arc<Mutex<StageQueue>>,
    search_gen: Arc<AtomicU64>,
}

impl VcsService {
    /// Creates a [`VcsService`] sharing `pool` backed by `repo`.
    pub fn new(pool: WorkPool, repo: Repository) -> Self {
        Self::build(pool, SEARCH_DEBOUNCE, repo)
    }

    /// Creates a [`VcsService`] sharing `pool` with in-memory fake repository callbacks.
    pub fn fake(
        pool: WorkPool,
        list_files: impl FnMut(&RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(CommitScope, usize) -> Result<Vec<Commit>, String> + Send + 'static,
    ) -> Self {
        Self::build(
            pool,
            Duration::ZERO,
            Repository::fake(list_files, list_commits),
        )
    }

    fn build(pool: WorkPool, debounce: Duration, repo: Repository) -> Self {
        Self {
            pool,
            repo: Arc::new(repo),
            debounce,
            cache: Arc::new(Mutex::new(CommitCache::default())),
            stage_queue: Arc::new(Mutex::new(StageQueue::default())),
            search_gen: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn list_files(&self, range: RevisionRange) -> Resource<Vec<File>> {
        let repo = Arc::clone(&self.repo);
        Resource::spawn(&self.pool, move || {
            tracing::info!("listing files");
            let files = repo.get_changed_files(&range, &[]).map_err(|e| match e {
                vcs::Error::Fake(msg) => msg,
                other => format!(
                    "{:#}",
                    anyhow::Error::new(other).context("listing changed files and line counts")
                ),
            })?;
            tracing::info!(count = files.len(), "listed files");
            Ok(files)
        })
    }

    pub fn list_commits(
        &self,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Resource<Vec<Commit>> {
        let epoch = {
            let guard = self.cache.lock().unwrap();
            if skip == 0
                && let Some(page) = guard.read_page(scope, limit)
            {
                return Resource::ready(Ok(page));
            }
            guard.epoch
        };
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        Resource::spawn(&self.pool, move || {
            let commits = repo
                .list_commits(CommitOrder::Topological, scope, skip, limit)
                .map_err(|e| format!("{e:#}"))?;
            if skip == 0 {
                let mut guard = cache.lock().unwrap();
                if guard.epoch == epoch {
                    guard.store_page(scope, limit, &commits);
                }
            }
            Ok(commits)
        })
    }

    pub fn list_refs(&self) -> Resource<Vec<Commit>> {
        let epoch = {
            let guard = self.cache.lock().unwrap();
            if let Some(refs) = guard.refs.clone() {
                return Resource::ready(Ok(refs));
            }
            guard.epoch
        };
        let repo = Arc::clone(&self.repo);
        let cache = Arc::clone(&self.cache);
        Resource::spawn(&self.pool, move || {
            let refs = repo.list_refs().map_err(|e| format!("{e:#}"))?;
            let mut guard = cache.lock().unwrap();
            if guard.epoch == epoch {
                guard.refs = Some(refs.clone());
            }
            Ok(refs)
        })
    }

    pub fn search_commits(&self, query: String, limit: usize) -> Resource<Vec<Commit>> {
        let generation = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let trimmed = query.trim();
        if limit == 0 || trimmed.is_empty() {
            return Resource::ready(Ok(Vec::new()));
        }
        let query = trimmed.to_owned();
        let repo = Arc::clone(&self.repo);
        let search_gen = Arc::clone(&self.search_gen);
        Resource::spawn_after(
            &self.pool,
            self.debounce,
            move || search_gen.load(Ordering::SeqCst) != generation,
            move || {
                repo.search_commits(&query, limit)
                    .map_err(|e| format!("{e:#}"))
            },
        )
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

    pub fn resolve_commits(&self, revs: Vec<String>) -> Resource<Vec<Commit>> {
        if let Some(resolved) = self.cache.lock().unwrap().resolve(&revs) {
            return Resource::ready(Ok(resolved));
        }
        let repo = Arc::clone(&self.repo);
        Resource::spawn(&self.pool, move || {
            repo.resolve_commits(&revs).map_err(|e| format!("{e:#}"))
        })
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
