//! Runs repository queries and staging on one background thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::Context;
use file_types::{File, RepoPath, Rev, Revs};
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::{Resource, Writer};

const WARM_COMMIT_LIMIT: usize = 501;

struct RepoCache {
    requested_repo: PathBuf,
    repo_root: PathBuf,
    smart_page: Option<(usize, Vec<Commit>)>,
    all_page: Option<(usize, Vec<Commit>)>,
}

impl RepoCache {
    fn matches(&self, repo: &Path) -> bool {
        self.requested_repo == repo || self.repo_root == repo || repo.starts_with(&self.repo_root)
    }

    fn page_slot(&mut self, scope: CommitScope) -> &mut Option<(usize, Vec<Commit>)> {
        match scope {
            CommitScope::Smart => &mut self.smart_page,
            CommitScope::All => &mut self.all_page,
        }
    }

    fn page(&self, scope: CommitScope) -> Option<&(usize, Vec<Commit>)> {
        match scope {
            CommitScope::Smart => self.smart_page.as_ref(),
            CommitScope::All => self.all_page.as_ref(),
        }
    }
}

type SharedCache = Arc<Mutex<Option<RepoCache>>>;

enum Request {
    ListFiles {
        repo: PathBuf,
        revision_range: RevisionRange,
        out: Writer<Vec<File>>,
    },
    ListCommits {
        repo: PathBuf,
        scope: CommitScope,
        skip: usize,
        limit: usize,
        out: Writer<Vec<Commit>>,
    },
    WarmCommits {
        repo: PathBuf,
    },
    ResolveCommits {
        repo: PathBuf,
        revs: Vec<String>,
        out: Writer<Vec<Commit>>,
    },
    ToggleStage {
        path: RepoPath,
        after: Rev,
    },
}

trait Backend: Send {
    fn list_files(
        &mut self,
        repo: &Path,
        revision_range: &RevisionRange,
    ) -> Result<Vec<File>, String>;

    fn list_commits(
        &mut self,
        repo: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Result<(PathBuf, Vec<Commit>), String>;

    fn resolve_commits(&mut self, repo: &Path, revs: &[String]) -> Result<Vec<Commit>, String>;

    fn toggle_stage(&mut self, path: &RepoPath, after: &Rev);
}

struct GitBackend {
    cached: Option<(PathBuf, Repository)>,
}

impl GitBackend {
    fn open(&mut self, path: &Path) -> anyhow::Result<&mut Repository> {
        let matches = self
            .cached
            .as_ref()
            .is_some_and(|(key, repo)| key == path || repo.repo_path().root == path);
        if !matches {
            let opened = Repository::open(path).context("opening a repository")?;
            self.cached = Some((path.to_path_buf(), opened));
        }
        Ok(&mut self.cached.as_mut().expect("just populated").1)
    }
}

impl Backend for GitBackend {
    fn list_files(
        &mut self,
        repo: &Path,
        revision_range: &RevisionRange,
    ) -> Result<Vec<File>, String> {
        tracing::info!("listing files");
        let files = self
            .open(repo)
            .and_then(|r| {
                r.get_changed_files(revision_range, &[])
                    .context("listing changed files and line counts")
            })
            .map_err(|why| format!("{why:#}"))?;
        tracing::info!(count = files.len(), "listed files");
        Ok(files)
    }

    fn list_commits(
        &mut self,
        repo: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Result<(PathBuf, Vec<Commit>), String> {
        let repository = self.open(repo).map_err(|why| format!("{why:#}"))?;
        let root = repository.repo_path().root.clone();
        let commits = repository
            .list_commits(CommitOrder::Topological, scope, skip, limit)
            .context("listing commits")
            .map_err(|why| format!("{why:#}"))?;
        Ok((root, commits))
    }

    fn resolve_commits(&mut self, repo: &Path, revs: &[String]) -> Result<Vec<Commit>, String> {
        self.open(repo)
            .and_then(|r| r.resolve_commits(revs).context("resolving commits"))
            .map_err(|why| format!("{why:#}"))
    }

    fn toggle_stage(&mut self, path: &RepoPath, after: &Rev) {
        let Ok(repo) = self.open(path.root()) else {
            return;
        };
        match after {
            Rev::Index => {
                let _ = repo.unstage(path.as_str());
            }
            Rev::Worktree => {
                let _ = repo.stage(path.as_str());
            }
            Rev::Conflict(_) | Rev::Commit(_) => {}
        }
    }
}

struct FakeBackend<F, C> {
    list_files: F,
    list_commits: C,
}

impl<F, C> Backend for FakeBackend<F, C>
where
    F: FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send,
    C: FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String> + Send,
{
    fn list_files(
        &mut self,
        repo: &Path,
        revision_range: &RevisionRange,
    ) -> Result<Vec<File>, String> {
        (self.list_files)(repo, revision_range)
    }

    fn list_commits(
        &mut self,
        repo: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Result<(PathBuf, Vec<Commit>), String> {
        let all = (self.list_commits)(repo, scope, skip.saturating_add(limit))?;
        let page = all.into_iter().skip(skip).take(limit).collect();
        Ok((repo.to_path_buf(), page))
    }

    fn resolve_commits(&mut self, repo: &Path, revs: &[String]) -> Result<Vec<Commit>, String> {
        let all = (self.list_commits)(repo, CommitScope::All, usize::MAX)?;
        let mut resolved = Vec::new();
        for rev in revs {
            if let Some(commit) = find_commit(rev, &all)
                && !resolved
                    .iter()
                    .any(|seen: &Commit| seen.hash == commit.hash)
            {
                resolved.push(commit.clone());
            }
        }
        Ok(resolved)
    }

    fn toggle_stage(&mut self, _path: &RepoPath, _after: &Rev) {}
}

/// Lists changed files, lists commits, and toggles staging on one `"vcs"` thread.
pub struct VcsService {
    requests: Sender<Request>,
    pending_jobs: Arc<AtomicUsize>,
    cache: SharedCache,
}

impl VcsService {
    /// Starts the `"vcs"` worker thread backed by real Git repositories.
    pub fn start(redraw: impl Fn() + Send + Sync + 'static) -> Self {
        Self::spawn(redraw, GitBackend { cached: None })
    }

    /// Starts the `"vcs"` worker thread with fake file and commit closures for tests and stories.
    pub fn fake(
        redraw: impl Fn() + Send + Sync + 'static,
        list_files: impl FnMut(&Path, &RevisionRange) -> Result<Vec<File>, String> + Send + 'static,
        list_commits: impl FnMut(&Path, CommitScope, usize) -> Result<Vec<Commit>, String>
        + Send
        + 'static,
    ) -> Self {
        Self::spawn(
            redraw,
            FakeBackend {
                list_files,
                list_commits,
            },
        )
    }

    fn spawn(redraw: impl Fn() + Send + Sync + 'static, backend: impl Backend + 'static) -> Self {
        let redraw: Arc<dyn Fn() + Send + Sync> = Arc::new(redraw);
        let pending_jobs = Arc::new(AtomicUsize::new(0));
        let cache: SharedCache = Arc::new(Mutex::new(None));
        let (requests, receiver) = channel();
        let worker_pending = Arc::clone(&pending_jobs);
        let worker_cache = Arc::clone(&cache);
        thread::Builder::new()
            .name("vcs".to_owned())
            .spawn(move || worker(backend, receiver, &worker_cache, &redraw, &worker_pending))
            .expect("the vcs thread starts");
        Self {
            requests,
            pending_jobs,
            cache,
        }
    }

    /// Starts listing changed files for `revision_range` under `repo`.
    pub fn list_files(&self, repo: &Path, revision_range: RevisionRange) -> Resource<Vec<File>> {
        let (resource, out) = Resource::pending();
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(Request::ListFiles {
                repo: repo.to_path_buf(),
                revision_range,
                out,
            })
            .expect("the vcs thread is running");
        resource
    }

    /// Starts listing up to `limit` commits under `repo` in `scope`, skipping the first `skip`.
    pub fn list_commits(
        &self,
        repo: &Path,
        scope: CommitScope,
        skip: usize,
        limit: usize,
    ) -> Resource<Vec<Commit>> {
        if skip == 0
            && let Some(cached) = read_page(&self.cache, repo, scope, limit)
        {
            return Resource::ready(Ok(cached));
        }
        let (resource, out) = Resource::pending();
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(Request::ListCommits {
                repo: repo.to_path_buf(),
                scope,
                skip,
                limit,
                out,
            })
            .expect("the vcs thread is running");
        resource
    }

    /// Queues a quiet background prewarm of the default `Smart` first commit page under `repo`.
    pub fn warm_commits(&self, repo: &Path) {
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(Request::WarmCommits {
                repo: repo.to_path_buf(),
            })
            .expect("the vcs thread is running");
    }

    /// Clears the cached commit pages so the next lookup or prewarm reads fresh refs.
    pub fn invalidate_commits(&self) {
        *self.cache.lock().unwrap() = None;
    }

    /// Starts resolving `revs` under `repo` into deduplicated commits, returning synchronously when
    /// every requested revision resolves in the warm cache.
    pub fn resolve_commits(&self, repo: &Path, revs: Vec<String>) -> Resource<Vec<Commit>> {
        if let Some(resolved) = resolve_from_cache(&self.cache, repo, &revs) {
            return Resource::ready(Ok(resolved));
        }
        let (resource, out) = Resource::pending();
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(Request::ResolveCommits {
                repo: repo.to_path_buf(),
                revs,
                out,
            })
            .expect("the vcs thread is running");
        resource
    }

    /// Stages or unstages `path` according to `revs` on the `"vcs"` worker thread.
    pub fn toggle_stage(&self, path: &RepoPath, revs: &Revs) {
        if !matches!(revs.after, Rev::Index | Rev::Worktree) {
            return;
        }
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(Request::ToggleStage {
                path: path.clone(),
                after: revs.after.clone(),
            })
            .expect("the vcs thread is running");
    }

    /// Whether the `"vcs"` thread still has work queued or running.
    pub fn is_busy(&self) -> bool {
        self.pending_jobs.load(Ordering::SeqCst) > 0
    }
}

fn worker(
    mut backend: impl Backend,
    requests: Receiver<Request>,
    cache: &SharedCache,
    redraw: &Arc<dyn Fn() + Send + Sync>,
    pending_jobs: &AtomicUsize,
) {
    for request in requests {
        let should_redraw = match request {
            Request::ListFiles {
                repo,
                revision_range,
                out,
            } => {
                out.fill(|| backend.list_files(&repo, &revision_range));
                true
            }
            Request::ListCommits {
                repo,
                scope,
                skip,
                limit,
                out,
            } => {
                out.fill(|| {
                    let (root, commits) = backend.list_commits(&repo, scope, skip, limit)?;
                    if skip == 0 {
                        store_page(cache, &repo, &root, scope, limit, &commits);
                    }
                    Ok(commits)
                });
                true
            }
            Request::WarmCommits { repo } => {
                if let Ok((root, commits)) =
                    backend.list_commits(&repo, CommitScope::Smart, 0, WARM_COMMIT_LIMIT)
                {
                    store_page(
                        cache,
                        &repo,
                        &root,
                        CommitScope::Smart,
                        WARM_COMMIT_LIMIT,
                        &commits,
                    );
                }
                false
            }
            Request::ResolveCommits { repo, revs, out } => {
                out.fill(|| backend.resolve_commits(&repo, &revs));
                true
            }
            Request::ToggleStage { path, after } => {
                backend.toggle_stage(&path, &after);
                false
            }
        };
        if should_redraw {
            redraw();
        }
        pending_jobs.fetch_sub(1, Ordering::SeqCst);
    }
}

fn repo_slot<'a>(
    guard: &'a mut Option<RepoCache>,
    requested_repo: &Path,
    repo_root: &Path,
) -> &'a mut RepoCache {
    let matches = guard
        .as_ref()
        .is_some_and(|entry| entry.repo_root == repo_root || entry.matches(requested_repo));
    if !matches {
        *guard = Some(RepoCache {
            requested_repo: requested_repo.to_path_buf(),
            repo_root: repo_root.to_path_buf(),
            smart_page: None,
            all_page: None,
        });
    }
    guard.as_mut().expect("just initialized")
}

fn store_page(
    cache: &SharedCache,
    requested_repo: &Path,
    repo_root: &Path,
    scope: CommitScope,
    limit: usize,
    commits: &[Commit],
) {
    let mut guard = cache.lock().unwrap();
    let slot = repo_slot(&mut guard, requested_repo, repo_root).page_slot(scope);
    if !slot
        .as_ref()
        .is_some_and(|(cached_limit, _)| *cached_limit > limit)
    {
        *slot = Some((limit, commits.to_vec()));
    }
}

fn read_page(
    cache: &SharedCache,
    repo: &Path,
    scope: CommitScope,
    limit: usize,
) -> Option<Vec<Commit>> {
    let guard = cache.lock().unwrap();
    let entry = guard.as_ref().filter(|entry| entry.matches(repo))?;
    let (cached_limit, commits) = entry.page(scope)?;
    (*cached_limit >= limit).then(|| commits[..limit.min(commits.len())].to_vec())
}

fn resolve_from_cache(cache: &SharedCache, repo: &Path, revs: &[String]) -> Option<Vec<Commit>> {
    let guard = cache.lock().unwrap();
    let entry = guard.as_ref().filter(|entry| entry.matches(repo))?;
    let pages: Vec<&[Commit]> = [entry.smart_page.as_ref(), entry.all_page.as_ref()]
        .into_iter()
        .flatten()
        .map(|(_, commits)| commits.as_slice())
        .collect();
    if pages.is_empty() {
        return None;
    }
    let mut resolved = Vec::new();
    for rev in revs {
        let commit = pages.iter().find_map(|commits| find_commit(rev, commits))?;
        if !resolved
            .iter()
            .any(|seen: &Commit| seen.hash == commit.hash)
        {
            resolved.push(commit.clone());
        }
    }
    Some(resolved)
}
