//! Runs repository queries and staging on one background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use file_types::{File, RepoPath, Rev, Revs};
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::{Resource, Writer};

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

type SharedCache = Arc<Mutex<Option<RepoCache>>>;
type PendingSearch = (PathBuf, String, usize, Writer<Vec<Commit>>);
type FilesFn = Box<dyn FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send>;
type CommitsFn = Box<dyn FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String> + Send>;

enum Request {
    ListFiles(PathBuf, RevisionRange, Writer<Vec<File>>),
    ListCommits(PathBuf, CommitScope, usize, usize, Writer<Vec<Commit>>),
    ListRefs(PathBuf, Writer<Vec<Commit>>),
    SearchCommits(Option<PendingSearch>),
    WarmCommits(PathBuf),
    ResolveCommits(PathBuf, Vec<String>, Writer<Vec<Commit>>),
    ToggleStage(RepoPath, Rev),
}

enum Backend {
    Git(Option<Box<(PathBuf, Repository)>>),
    Fake(FilesFn, CommitsFn),
}

/// Lists changed files, lists commits, searches history, and toggles staging on one `"vcs"` thread.
pub struct VcsService {
    requests: Sender<Request>,
    pending_jobs: Arc<AtomicUsize>,
    cache: SharedCache,
}

impl VcsService {
    pub fn start(redraw: impl Fn() + Send + Sync + 'static) -> Self {
        Self::spawn(redraw, SEARCH_DEBOUNCE, Backend::Git(None))
    }

    pub fn fake(
        redraw: impl Fn() + Send + Sync + 'static,
        list_files: impl FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        Self::spawn(
            redraw,
            Duration::ZERO,
            Backend::Fake(Box::new(list_files), Box::new(list_commits)),
        )
    }

    fn spawn(
        redraw: impl Fn() + Send + Sync + 'static,
        debounce: Duration,
        backend: Backend,
    ) -> Self {
        let redraw: Arc<dyn Fn() + Send + Sync> = Arc::new(redraw);
        let pending_jobs = Arc::new(AtomicUsize::new(0));
        let cache: SharedCache = Arc::new(Mutex::new(None));
        let (requests, rx) = channel();
        let (pending, worker_cache) = (Arc::clone(&pending_jobs), Arc::clone(&cache));
        thread::Builder::new()
            .name("vcs".to_owned())
            .spawn(move || worker(backend, rx, debounce, &worker_cache, &redraw, &pending))
            .expect("the vcs thread starts");
        Self {
            requests,
            pending_jobs,
            cache,
        }
    }

    fn cached<R>(&self, repo: &Path, read: impl FnOnce(&RepoCache) -> Option<R>) -> Option<R> {
        read(
            self.cache
                .lock()
                .unwrap()
                .as_ref()
                .filter(|e| e.matches(repo))?,
        )
    }

    pub fn list_files(&self, repo: &Path, range: RevisionRange) -> Resource<Vec<File>> {
        self.request(|out| Request::ListFiles(repo.to_path_buf(), range, out))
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
        self.request(|out| Request::ListCommits(repo.to_path_buf(), scope, skip, limit, out))
    }

    pub fn list_refs(&self, repo: &Path) -> Resource<Vec<Commit>> {
        if let Some(refs) = self.cached(repo, |c| c.refs.clone()) {
            return Resource::ready(Ok(refs));
        }
        self.request(|out| Request::ListRefs(repo.to_path_buf(), out))
    }

    pub fn search_commits(
        &self,
        repo: &Path,
        query: String,
        limit: usize,
    ) -> Resource<Vec<Commit>> {
        if limit == 0 || query.trim().is_empty() {
            self.send(Request::SearchCommits(None));
            return Resource::ready(Ok(Vec::new()));
        }
        self.request(|out| Request::SearchCommits(Some((repo.to_path_buf(), query, limit, out))))
    }

    pub fn warm_commits(&self, repo: &Path) {
        self.send(Request::WarmCommits(repo.to_path_buf()));
    }

    pub fn invalidate_commits(&self) {
        *self.cache.lock().unwrap() = None;
    }

    pub fn resolve_commits(&self, repo: &Path, revs: Vec<String>) -> Resource<Vec<Commit>> {
        if let Some(resolved) = self.cached(repo, |c| c.resolve(&revs)) {
            return Resource::ready(Ok(resolved));
        }
        self.request(|out| Request::ResolveCommits(repo.to_path_buf(), revs, out))
    }

    pub fn toggle_stage(&self, path: &RepoPath, revs: &Revs) {
        if matches!(revs.after, Rev::Index | Rev::Worktree) {
            self.send(Request::ToggleStage(path.clone(), revs.after.clone()));
        }
    }

    pub fn is_busy(&self) -> bool {
        self.pending_jobs.load(Ordering::SeqCst) > 0
    }

    fn request<T>(&self, make: impl FnOnce(Writer<T>) -> Request) -> Resource<T> {
        let (resource, out) = Resource::pending();
        self.send(make(out));
        resource
    }

    fn send(&self, request: Request) {
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(request)
            .expect("the vcs thread is running");
    }
}

fn open_repo<'a>(
    cached: &'a mut Option<Box<(PathBuf, Repository)>>,
    path: &Path,
) -> Result<&'a mut Repository, String> {
    if !cached
        .as_deref()
        .is_some_and(|(k, r)| k == path || r.repo_path().root == path)
    {
        let r = Repository::open(path)
            .context("opening a repository")
            .map_err(|e| format!("{e:#}"))?;
        *cached = Some(Box::new((path.to_path_buf(), r)));
    }
    Ok(&mut cached.as_deref_mut().expect("just populated").1)
}

fn list_page(
    b: &mut Backend,
    repo: &Path,
    scope: CommitScope,
    skip: usize,
    limit: usize,
) -> Result<(PathBuf, Vec<Commit>), String> {
    match b {
        Backend::Git(c) => {
            let r = open_repo(c, repo)?;
            Ok((
                r.repo_path().root.clone(),
                r.list_commits(CommitOrder::Topological, scope, skip, limit)
                    .map_err(|e| format!("{e:#}"))?,
            ))
        }
        Backend::Fake(_, f) => Ok((
            repo.to_path_buf(),
            f(repo, scope, skip.saturating_add(limit))?
                .into_iter()
                .skip(skip)
                .take(limit)
                .collect(),
        )),
    }
}

fn list_all_refs(b: &mut Backend, repo: &Path) -> Result<(PathBuf, Vec<Commit>), String> {
    match b {
        Backend::Git(c) => {
            let r = open_repo(c, repo)?;
            Ok((
                r.repo_path().root.clone(),
                r.list_refs().map_err(|e| format!("{e:#}"))?,
            ))
        }
        Backend::Fake(_, f) => Ok((
            repo.to_path_buf(),
            f(repo, CommitScope::All, usize::MAX)?
                .into_iter()
                .filter(|c| !c.branches.is_empty() || !c.remotes.is_empty() || !c.tags.is_empty())
                .collect(),
        )),
    }
}

fn worker(
    mut backend: Backend,
    requests: Receiver<Request>,
    debounce: Duration,
    cache: &SharedCache,
    redraw: &Arc<dyn Fn() + Send + Sync>,
    pending_jobs: &AtomicUsize,
) {
    let mut pending_search: Option<(Instant, PendingSearch)> = None;
    let finish_search = |b: &mut Backend, (repo, q, limit, out): PendingSearch| {
        out.fill(|| match b {
            Backend::Git(c) => open_repo(c, &repo)?
                .search_commits(&q, limit)
                .map_err(|e| format!("{e:#}")),
            Backend::Fake(_, f) => Ok(fake_search(
                &f(&repo, CommitScope::All, usize::MAX)?,
                &q,
                limit,
            )),
        });
        redraw();
        pending_jobs.fetch_sub(1, Ordering::SeqCst);
    };

    loop {
        let next = match pending_search.as_ref() {
            None => requests.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some((at, _)) => requests.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match next {
            Ok(Request::SearchCommits(replacement)) => {
                if pending_search.take().is_some() {
                    pending_jobs.fetch_sub(1, Ordering::SeqCst);
                }
                match replacement {
                    None => {
                        pending_jobs.fetch_sub(1, Ordering::SeqCst);
                    }
                    Some(s) if debounce.is_zero() => finish_search(&mut backend, s),
                    Some(s) => pending_search = Some((Instant::now() + debounce, s)),
                }
            }
            Ok(req) => {
                if dispatch(&mut backend, cache, req) {
                    redraw();
                }
                pending_jobs.fetch_sub(1, Ordering::SeqCst);
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some((_, s)) = pending_search.take() {
                    finish_search(&mut backend, s);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn dispatch(b: &mut Backend, cache: &SharedCache, req: Request) -> bool {
    match req {
        Request::ListFiles(repo, range, out) => {
            out.fill(|| match b {
                Backend::Git(c) => {
                    tracing::info!("listing files");
                    let files = open_repo(c, &repo)?
                        .get_changed_files(&range, &[])
                        .context("listing changed files and line counts")
                        .map_err(|e| format!("{e:#}"))?;
                    tracing::info!(count = files.len(), "listed files");
                    Ok(files)
                }
                Backend::Fake(f, _) => f(&repo, &range),
            });
            true
        }
        Request::ListCommits(repo, scope, skip, limit, out) => {
            out.fill(|| {
                let (root, commits) = list_page(b, &repo, scope, skip, limit)?;
                if skip == 0 {
                    RepoCache::slot(&mut cache.lock().unwrap(), &repo, &root)
                        .store_page(scope, limit, &commits);
                }
                Ok(commits)
            });
            true
        }
        Request::ListRefs(repo, out) => {
            out.fill(|| {
                let (root, refs) = list_all_refs(b, &repo)?;
                RepoCache::slot(&mut cache.lock().unwrap(), &repo, &root).refs = Some(refs.clone());
                Ok(refs)
            });
            true
        }
        Request::SearchCommits(_) => unreachable!(),
        Request::WarmCommits(repo) => {
            if let Ok((root, c)) = list_page(b, &repo, CommitScope::Smart, 0, WARM_COMMIT_LIMIT) {
                RepoCache::slot(&mut cache.lock().unwrap(), &repo, &root).store_page(
                    CommitScope::Smart,
                    WARM_COMMIT_LIMIT,
                    &c,
                );
            }
            if let Ok((root, refs)) = list_all_refs(b, &repo) {
                RepoCache::slot(&mut cache.lock().unwrap(), &repo, &root).refs = Some(refs);
            }
            false
        }
        Request::ResolveCommits(repo, revs, out) => {
            out.fill(|| match b {
                Backend::Git(c) => open_repo(c, &repo)?
                    .resolve_commits(&revs)
                    .map_err(|e| format!("{e:#}")),
                Backend::Fake(_, f) => {
                    let all = f(&repo, CommitScope::All, usize::MAX)?;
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
            });
            true
        }
        Request::ToggleStage(path, after) => {
            if let Backend::Git(c) = b
                && let Ok(r) = open_repo(c, path.root())
            {
                let _ = match after {
                    Rev::Index => r.unstage(path.as_str()),
                    Rev::Worktree => r.stage(path.as_str()),
                    Rev::Conflict(_) | Rev::Commit(_) => Ok(()),
                };
            }
            false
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
