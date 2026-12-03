//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use file_types::{File, RepoPath, Rev, Revs};
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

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
type SharedRepo = Arc<Mutex<Option<(PathBuf, Arc<Repository>)>>>;
type FilesFn = Box<dyn FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send>;
type CommitsFn = Box<dyn FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String> + Send>;

#[derive(Clone)]
enum Backend {
    Git(SharedRepo),
    Fake {
        files: Arc<Mutex<FilesFn>>,
        commits: Arc<Mutex<CommitsFn>>,
    },
}

#[derive(Default)]
struct StageQueue {
    pending: VecDeque<(RepoPath, Rev)>,
    running: bool,
}

/// Lists changed files, lists commits, searches history, and toggles staging on a [`WorkPool`].
pub struct VcsService {
    pool: WorkPool,
    backend: Backend,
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
            Backend::Git(Arc::new(Mutex::new(None))),
        )
    }

    /// Creates a [`VcsService`] sharing `pool` with fake callbacks.
    pub fn fake(
        pool: WorkPool,
        list_files: impl FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        Self::build(
            pool,
            Duration::ZERO,
            Backend::Fake {
                files: Arc::new(Mutex::new(Box::new(list_files))),
                commits: Arc::new(Mutex::new(Box::new(list_commits))),
            },
        )
    }

    fn build(pool: WorkPool, debounce: Duration, backend: Backend) -> Self {
        Self {
            pool,
            backend,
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

    pub fn list_files(&self, repo: &Path, range: RevisionRange) -> Resource<Vec<File>> {
        let repo = repo.to_path_buf();
        let backend = self.backend.clone();
        Resource::spawn(&self.pool, move || match &backend {
            Backend::Git(slot) => {
                tracing::info!("listing files");
                let r = open_repo(slot, &repo)?;
                let files = r
                    .get_changed_files(&range, &[])
                    .context("listing changed files and line counts")
                    .map_err(|e| format!("{e:#}"))?;
                tracing::info!(count = files.len(), "listed files");
                Ok(files)
            }
            Backend::Fake { files, .. } => (files.lock().unwrap())(&repo, &range),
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
        let repo = repo.to_path_buf();
        let backend = self.backend.clone();
        let cache = Arc::clone(&self.cache);
        let epoch = cache.lock().unwrap().0;
        Resource::spawn(&self.pool, move || {
            let (root, commits) = list_page(&backend, &repo, scope, skip, limit)?;
            if skip == 0 {
                let mut guard = cache.lock().unwrap();
                if guard.0 == epoch {
                    RepoCache::slot(&mut guard.1, &repo, &root).store_page(scope, limit, &commits);
                }
            }
            Ok(commits)
        })
    }

    pub fn list_refs(&self, repo: &Path) -> Resource<Vec<Commit>> {
        if let Some(refs) = self.cached(repo, |c| c.refs.clone()) {
            return Resource::ready(Ok(refs));
        }
        let repo = repo.to_path_buf();
        let backend = self.backend.clone();
        let cache = Arc::clone(&self.cache);
        let epoch = cache.lock().unwrap().0;
        Resource::spawn(&self.pool, move || {
            let (root, refs) = list_all_refs(&backend, &repo)?;
            let mut guard = cache.lock().unwrap();
            if guard.0 == epoch {
                RepoCache::slot(&mut guard.1, &repo, &root).refs = Some(refs.clone());
            }
            Ok(refs)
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
        let debounce = self.debounce;
        let repo = repo.to_path_buf();
        let query = trimmed.to_owned();
        let pool = self.pool.clone();
        let backend = self.backend.clone();
        let search_gen = Arc::clone(&self.search_gen);
        let (resource, weak) = Resource::pending();
        self.pool.spawn(move || {
            if !debounce.is_zero() {
                std::thread::sleep(debounce);
            }
            if weak.strong_count() == 0 || search_gen.load(Ordering::SeqCst) != generation {
                return;
            }
            let value = match &backend {
                Backend::Git(slot) => open_repo(slot, &repo).and_then(|r| {
                    r.search_commits(&query, limit)
                        .map_err(|e| format!("{e:#}"))
                }),
                Backend::Fake { commits, .. } => {
                    (commits.lock().unwrap())(&repo, CommitScope::All, usize::MAX)
                        .map(|all| fake_search(&all, &query, limit))
                }
            };
            if search_gen.load(Ordering::SeqCst) == generation
                && let Some(slot) = weak.upgrade()
            {
                let mut guard = slot.lock().unwrap();
                guard.published_rev = 1;
                guard.value = Some(value);
                drop(guard);
                pool.notify();
            }
        });
        resource
    }

    pub fn warm_commits(&self, repo: &Path) {
        let epoch = self.cache.lock().unwrap().0;
        let repo_for_page = repo.to_path_buf();
        let backend_for_page = self.backend.clone();
        let cache_for_page = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok((root, c)) = list_page(
                &backend_for_page,
                &repo_for_page,
                CommitScope::Smart,
                0,
                WARM_COMMIT_LIMIT,
            ) {
                let mut guard = cache_for_page.lock().unwrap();
                if guard.0 == epoch {
                    RepoCache::slot(&mut guard.1, &repo_for_page, &root).store_page(
                        CommitScope::Smart,
                        WARM_COMMIT_LIMIT,
                        &c,
                    );
                }
            }
        });

        let repo_for_refs = repo.to_path_buf();
        let backend_for_refs = self.backend.clone();
        let cache_for_refs = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if let Ok((root, refs)) = list_all_refs(&backend_for_refs, &repo_for_refs) {
                let mut guard = cache_for_refs.lock().unwrap();
                if guard.0 == epoch {
                    RepoCache::slot(&mut guard.1, &repo_for_refs, &root).refs = Some(refs);
                }
            }
        });
    }

    pub fn invalidate_commits(&self) {
        let mut guard = self.cache.lock().unwrap();
        guard.0 += 1;
        guard.1 = None;
    }

    pub fn resolve_commits(&self, repo: &Path, revs: Vec<String>) -> Resource<Vec<Commit>> {
        if let Some(resolved) = self.cached(repo, |c| c.resolve(&revs)) {
            return Resource::ready(Ok(resolved));
        }
        let repo = repo.to_path_buf();
        let backend = self.backend.clone();
        Resource::spawn(&self.pool, move || match &backend {
            Backend::Git(slot) => open_repo(slot, &repo)
                .and_then(|r| r.resolve_commits(&revs).map_err(|e| format!("{e:#}"))),
            Backend::Fake { commits, .. } => {
                let all = (commits.lock().unwrap())(&repo, CommitScope::All, usize::MAX)?;
                let mut out = Vec::new();
                for rev in &revs {
                    if let Some(c) = find_commit(rev, &all)
                        && !out.iter().any(|s: &Commit| s.hash == c.hash)
                    {
                        out.push(c.clone());
                    }
                }
                Ok(out)
            }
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

        let backend = self.backend.clone();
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
                if let Backend::Git(slot) = &backend
                    && let Ok(repo) = open_repo(slot, next.0.root())
                {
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

fn open_repo(slot: &SharedRepo, path: &Path) -> Result<Arc<Repository>, String> {
    if let Some((_, repo)) = slot.lock().unwrap().as_ref().filter(|(k, r)| {
        k == path || r.repo_path().root == path || path.starts_with(&r.repo_path().root)
    }) {
        return Ok(Arc::clone(repo));
    }
    let opened = Arc::new(
        Repository::open(path)
            .context("opening a repository")
            .map_err(|e| format!("{e:#}"))?,
    );
    *slot.lock().unwrap() = Some((path.to_path_buf(), Arc::clone(&opened)));
    Ok(opened)
}

fn list_page(
    b: &Backend,
    repo: &Path,
    scope: CommitScope,
    skip: usize,
    limit: usize,
) -> Result<(PathBuf, Vec<Commit>), String> {
    match b {
        Backend::Git(slot) => {
            let r = open_repo(slot, repo)?;
            let root = r.repo_path().root.clone();
            let commits = r
                .list_commits(CommitOrder::Topological, scope, skip, limit)
                .map_err(|e| format!("{e:#}"))?;
            Ok((root, commits))
        }
        Backend::Fake { commits, .. } => {
            let listed = (commits.lock().unwrap())(repo, scope, skip.saturating_add(limit))?;
            Ok((
                repo.to_path_buf(),
                listed.into_iter().skip(skip).take(limit).collect(),
            ))
        }
    }
}

fn list_all_refs(b: &Backend, repo: &Path) -> Result<(PathBuf, Vec<Commit>), String> {
    match b {
        Backend::Git(slot) => {
            let r = open_repo(slot, repo)?;
            let root = r.repo_path().root.clone();
            let refs = r.list_refs().map_err(|e| format!("{e:#}"))?;
            Ok((root, refs))
        }
        Backend::Fake { commits, .. } => {
            let listed = (commits.lock().unwrap())(repo, CommitScope::All, usize::MAX)?;
            Ok((
                repo.to_path_buf(),
                listed
                    .into_iter()
                    .filter(|c| {
                        !c.branches.is_empty() || !c.remotes.is_empty() || !c.tags.is_empty()
                    })
                    .collect(),
            ))
        }
    }
}

fn fake_search(commits: &[Commit], query: &str, limit: usize) -> Vec<Commit> {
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
