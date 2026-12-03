//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use file_types::{File, RepoPath, Rev, Revs};
use vcs::{Commit, CommitOrder, CommitScope, FakeOpener, Repository, RevisionRange, find_commit};

use super::{Resource, WorkPool};

const WARM_COMMIT_LIMIT: usize = 501;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(80);

struct RepoCache {
    requested_repo: PathBuf,
    repo_root: PathBuf,
    smart_page: Option<(usize, Vec<Commit>)>,
    all_page: Option<(usize, Vec<Commit>)>,
    refs: Option<Vec<Commit>>,
}

impl RepoCache {
    fn matches(&self, repo: &Path) -> bool {
        self.requested_repo == repo || self.repo_root == repo || repo.starts_with(&self.repo_root)
    }

    fn slot<'a>(g: &'a mut Option<Self>, req: &Path, root: &Path) -> &'a mut Self {
        if !g
            .as_ref()
            .is_some_and(|e| e.repo_root == root || e.matches(req))
        {
            *g = Some(Self {
                requested_repo: req.to_path_buf(),
                repo_root: root.to_path_buf(),
                smart_page: None,
                all_page: None,
                refs: None,
            });
        }
        g.as_mut().expect("just initialized")
    }

    fn store_page(&mut self, scope: CommitScope, limit: usize, commits: &[Commit]) {
        let slot = match scope {
            CommitScope::Smart => &mut self.smart_page,
            CommitScope::All => &mut self.all_page,
        };
        if !slot.as_ref().is_some_and(|(cached, _)| *cached > limit) {
            *slot = Some((limit, commits.to_vec()));
        }
    }

    fn read_page(&self, scope: CommitScope, limit: usize) -> Option<Vec<Commit>> {
        let (cached, commits) = match scope {
            CommitScope::Smart => self.smart_page.as_ref()?,
            CommitScope::All => self.all_page.as_ref()?,
        };
        (*cached >= limit).then(|| commits[..limit.min(commits.len())].to_vec())
    }

    fn resolve(&self, revs: &[String]) -> Option<Vec<Commit>> {
        let sources: Vec<&[Commit]> = [
            self.smart_page.as_ref().map(|(_, c)| c.as_slice()),
            self.all_page.as_ref().map(|(_, c)| c.as_slice()),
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

type SharedCache = Arc<Mutex<(u64, Option<RepoCache>)>>;
type OpenFn = dyn Fn(&Path) -> Result<Arc<Repository>, String> + Send + Sync;

#[derive(Clone)]
struct SharedRepo {
    open: Arc<OpenFn>,
    current: Arc<Mutex<Option<(PathBuf, Arc<Repository>)>>>,
}

impl SharedRepo {
    fn new(
        open: impl Fn(&Path) -> Result<Arc<Repository>, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            open: Arc::new(open),
            current: Arc::new(Mutex::new(None)),
        }
    }

    fn open(&self, path: &Path) -> Result<Arc<Repository>, String> {
        if let Some((_, repo)) = self.current.lock().unwrap().as_ref().filter(|(k, r)| {
            k == path || r.repo_path().root == path || path.starts_with(&r.repo_path().root)
        }) {
            return Ok(Arc::clone(repo));
        }
        let opened = (self.open)(path)?;
        *self.current.lock().unwrap() = Some((path.to_path_buf(), Arc::clone(&opened)));
        Ok(opened)
    }

    fn clear(&self) {
        *self.current.lock().unwrap() = None;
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
    repos: SharedRepo,
    debounce: Duration,
    cache: SharedCache,
    stage_queue: Arc<Mutex<StageQueue>>,
    search_gen: Arc<AtomicU64>,
}

impl VcsService {
    /// Creates a [`VcsService`] sharing `pool` backed by Git repositories.
    pub fn new(pool: WorkPool) -> Self {
        Self::build(
            pool,
            SEARCH_DEBOUNCE,
            SharedRepo::new(|path| {
                Repository::open(path)
                    .map(Arc::new)
                    .context("opening a repository")
                    .map_err(|e| format!("{e:#}"))
            }),
        )
    }

    /// Creates a [`VcsService`] sharing `pool` with in-memory fake repository callbacks.
    pub fn fake(
        pool: WorkPool,
        list_files: impl FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        let opener = FakeOpener::new(list_files, list_commits);
        Self::build(
            pool,
            Duration::ZERO,
            SharedRepo::new(move |path| Ok(Arc::new(opener.open(path)))),
        )
    }

    fn build(pool: WorkPool, debounce: Duration, repos: SharedRepo) -> Self {
        Self {
            pool,
            repos,
            debounce,
            cache: Arc::new(Mutex::new((0, None))),
            stage_queue: Arc::new(Mutex::new(StageQueue::default())),
            search_gen: Arc::new(AtomicU64::new(0)),
        }
    }

    fn cached<R>(&self, repo: &Path, read: impl FnOnce(&RepoCache) -> Option<R>) -> Option<R> {
        read(
            self.cache
                .lock()
                .unwrap()
                .1
                .as_ref()
                .filter(|e| e.matches(repo))?,
        )
    }

    fn store_if_current(
        cache: &SharedCache,
        epoch: u64,
        repo: &Path,
        root: &Path,
        write: impl FnOnce(&mut RepoCache),
    ) {
        let mut guard = cache.lock().unwrap();
        if guard.0 == epoch {
            write(RepoCache::slot(&mut guard.1, repo, root));
        }
    }

    fn spawn_cached<T: Send + 'static>(
        &self,
        repo: &Path,
        compute: impl FnOnce(&Repository) -> vcs::Result<T> + Send + 'static,
        write: impl FnOnce(&mut RepoCache, &T) + Send + 'static,
    ) -> Resource<T> {
        let path = repo.to_path_buf();
        let repos = self.repos.clone();
        let cache = Arc::clone(&self.cache);
        let epoch = cache.lock().unwrap().0;
        Resource::spawn(&self.pool, move || {
            let opened = repos.open(&path)?;
            let value = compute(&opened).map_err(|e| format!("{e:#}"))?;
            Self::store_if_current(&cache, epoch, &path, &opened.repo_path().root, |entry| {
                write(entry, &value);
            });
            Ok(value)
        })
    }

    fn warm_cached<T>(
        &self,
        epoch: u64,
        repo: &Path,
        compute: impl FnOnce(&Repository) -> vcs::Result<T> + Send + 'static,
        write: impl FnOnce(&mut RepoCache, T) + Send + 'static,
    ) {
        let path = repo.to_path_buf();
        let repos = self.repos.clone();
        let cache = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok(opened) = repos.open(&path)
                && let Ok(value) = compute(&opened)
            {
                Self::store_if_current(&cache, epoch, &path, &opened.repo_path().root, |entry| {
                    write(entry, value);
                });
            }
        });
    }

    pub fn list_files(&self, repo: &Path, range: RevisionRange) -> Resource<Vec<File>> {
        let path = repo.to_path_buf();
        let repos = self.repos.clone();
        Resource::spawn(&self.pool, move || {
            tracing::info!("listing files");
            let opened = repos.open(&path)?;
            let files = opened.get_changed_files(&range, &[]).map_err(|e| match e {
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
        repo: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Resource<Vec<Commit>> {
        if skip == 0
            && let Some(page) = self.cached(repo, |c| c.read_page(scope, limit))
        {
            return Resource::ready(Ok(page));
        }
        self.spawn_cached(
            repo,
            move |opened| opened.list_commits(CommitOrder::Topological, scope, skip, limit),
            move |entry, commits| {
                if skip == 0 {
                    entry.store_page(scope, limit, commits);
                }
            },
        )
    }

    pub fn list_refs(&self, repo: &Path) -> Resource<Vec<Commit>> {
        if let Some(refs) = self.cached(repo, |c| c.refs.clone()) {
            return Resource::ready(Ok(refs));
        }
        self.spawn_cached(repo, Repository::list_refs, |entry, refs| {
            entry.refs = Some(refs.clone())
        })
    }

    pub fn search_commits(
        &self,
        repo: &Path,
        query: String,
        limit: usize,
    ) -> Resource<Vec<Commit>> {
        let generation = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let trimmed = query.trim();
        if limit == 0 || trimmed.is_empty() {
            return Resource::ready(Ok(Vec::new()));
        }
        let path = repo.to_path_buf();
        let query = trimmed.to_owned();
        let repos = self.repos.clone();
        let search_gen = Arc::clone(&self.search_gen);
        Resource::spawn_after(
            &self.pool,
            self.debounce,
            move || search_gen.load(Ordering::SeqCst) != generation,
            move || {
                repos
                    .open(&path)?
                    .search_commits(&query, limit)
                    .map_err(|e| format!("{e:#}"))
            },
        )
    }

    pub fn warm_commits(&self, repo: &Path) {
        let epoch = self.cache.lock().unwrap().0;
        self.warm_cached(
            epoch,
            repo,
            |opened| {
                opened.list_commits(
                    CommitOrder::Topological,
                    CommitScope::Smart,
                    0,
                    WARM_COMMIT_LIMIT,
                )
            },
            |entry, commits| entry.store_page(CommitScope::Smart, WARM_COMMIT_LIMIT, &commits),
        );
        self.warm_cached(epoch, repo, Repository::list_refs, |entry, refs| {
            entry.refs = Some(refs);
        });
    }

    pub fn invalidate_commits(&self) {
        self.repos.clear();
        let mut guard = self.cache.lock().unwrap();
        guard.0 += 1;
        guard.1 = None;
    }

    pub fn resolve_commits(&self, repo: &Path, revs: Vec<String>) -> Resource<Vec<Commit>> {
        if let Some(resolved) = self.cached(repo, |c| c.resolve(&revs)) {
            return Resource::ready(Ok(resolved));
        }
        let path = repo.to_path_buf();
        let repos = self.repos.clone();
        Resource::spawn(&self.pool, move || {
            repos
                .open(&path)?
                .resolve_commits(&revs)
                .map_err(|e| format!("{e:#}"))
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

        let repos = self.repos.clone();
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
                if let Ok(repo) = repos.open(next.0.root()) {
                    let _ = match next.1 {
                        Rev::Index => repo.unstage(next.0.as_str()),
                        Rev::Worktree => repo.stage(next.0.as_str()),
                        Rev::Conflict(_) | Rev::Commit(_) => Ok(()),
                    };
                }
            }
        });
    }
}
