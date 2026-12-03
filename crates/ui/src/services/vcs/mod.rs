//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use file_types::{File, RepoPath, Rev, Revs};
use loom::Resolver;
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::WorkPool;

mod hooks;

const PREFETCH_COMMIT_LIMIT: usize = 501;
const FILE_LIST_CACHE_CAPACITY: usize = 8;

#[derive(Default)]
struct CommitCache {
    epoch: u64,
    smart: Option<(usize, Vec<Commit>)>,
    all: Option<(usize, Vec<Commit>)>,
    refs: Option<Vec<Commit>>,
    files: VecDeque<(RevisionRange, Vec<File>)>,
}

impl CommitCache {
    fn store_files(&mut self, range: RevisionRange, listed: &[File]) {
        if let Some(index) = self.files.iter().position(|(cached, _)| cached == &range) {
            self.files.remove(index);
        } else if self.files.len() >= FILE_LIST_CACHE_CAPACITY {
            self.files.pop_front();
        }
        self.files.push_back((range, listed.to_vec()));
    }

    fn read_files(&mut self, range: &RevisionRange) -> Option<Vec<File>> {
        let index = self.files.iter().position(|(cached, _)| cached == range)?;
        let entry = self.files.remove(index).expect("found index");
        let files = entry.1.clone();
        self.files.push_back(entry);
        Some(files)
    }

    fn invalidate_files(&mut self, refresh: watcher::Refresh) {
        self.files
            .retain(|(range, _)| !range_matches_refresh(range, refresh));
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
    pub(crate) fn cached_files(&self, range: &RevisionRange) -> Option<Vec<File>> {
        self.cache.lock().unwrap().read_files(range)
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

fn range_matches_refresh(range: &RevisionRange, refresh: watcher::Refresh) -> bool {
    match range {
        RevisionRange::Worktree => !refresh.is_empty(),
        RevisionRange::Against(_) => refresh.worktree || refresh.head || refresh.refs,
        RevisionRange::Staged(_) => refresh.index || refresh.head || refresh.refs,
        RevisionRange::Between(_, _) | RevisionRange::MergeBase(_, _) => {
            refresh.head || refresh.refs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vcs_service_caches_file_listings_and_invalidates_mutable_ranges_selectively() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let pool = WorkPool::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_in_worker = Arc::clone(&calls);
        let vcs = VcsService::fake(
            pool.clone(),
            move |range| {
                calls_in_worker.fetch_add(1, Ordering::SeqCst);
                Ok(match range {
                    RevisionRange::Worktree => vec![File::unchanged_path(
                        RepoPath::new("worktree.rs", std::path::Path::new("/repo")),
                        Revs::worktree_against(file_types::CommitHash::new("base")),
                    )],
                    RevisionRange::Between(_, _) => vec![File::unchanged_path(
                        RepoPath::new("between.rs", std::path::Path::new("/repo")),
                        Revs::worktree_against(file_types::CommitHash::new("base")),
                    )],
                    _ => Vec::new(),
                })
            },
            |_, _| Ok(Vec::new()),
        );

        let between = RevisionRange::Between("c1".to_owned(), "c2".to_owned());
        #[loom::component]
        fn Runner(
            scope: &mut loom::Scope,
            vcs: std::rc::Rc<VcsService>,
            between: RevisionRange,
        ) -> loom::Node {
            let vcs = std::rc::Rc::clone(vcs);
            let between = between.clone();
            loom::use_effect(scope, (), move || {
                let (r1, p1) = loom::promise();
                let (r2, p2) = loom::promise();
                p1.then(|_| {});
                p2.then(|_| {});
                vcs.list_files(RevisionRange::Worktree, r1);
                vcs.list_files(between, r2);
            });
            loom::rsx! { loom::Column {} }
        }
        let mut h = loom::testing::Harness::new::<Runner>(
            RunnerProps {
                vcs: std::rc::Rc::new(vcs.clone()),
                between: between.clone(),
            },
            1,
            1,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let idle = !pool.is_busy();
            h.force_draw();
            if idle && !pool.is_busy() && !h.needs_draw() {
                break;
            }
            assert!(Instant::now() < deadline, "pool never went idle");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            vcs.cached_files(&RevisionRange::Worktree).map(|v| v.len()),
            Some(1)
        );
        assert_eq!(vcs.cached_files(&between).map(|v| v.len()), Some(1));

        vcs.invalidate(watcher::Refresh {
            worktree: true,
            ..watcher::Refresh::default()
        });
        assert!(vcs.cached_files(&RevisionRange::Worktree).is_none());
        assert_eq!(vcs.cached_files(&between).map(|v| v.len()), Some(1));
    }
}
