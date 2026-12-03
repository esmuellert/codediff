//! Runs repository queries and staging on the shared [`WorkPool`].

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use file_types::{File, RepoPath, Rev, Revs};
use loom::{Resolver, Scope, promise, use_effect, use_memo, use_state};
use vcs::{Commit, CommitOrder, CommitScope, Repository, RevisionRange, find_commit};

use super::{WatcherService, WorkPool};

const COMMIT_BATCH_SIZE: usize = 500;
const PREFETCH_COMMIT_LIMIT: usize = COMMIT_BATCH_SIZE + 1;
const SEARCH_COMMIT_LIMIT: usize = 200;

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
    pub const COMMIT_BATCH_SIZE: usize = COMMIT_BATCH_SIZE;

    /// Loads commit history in batches when `RevisionPicker` is mounted.
    #[allow(clippy::type_complexity)]
    pub fn use_commits(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        commit_scope: CommitScope,
    ) -> (Rc<Vec<Commit>>, Option<Rc<dyn Fn()>>, bool) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct BatchKey {
            generation: u32,
            commit_scope: CommitScope,
            skip: usize,
        }

        let (commits, set_commits) = use_state(scope, || Rc::new(Vec::<Commit>::new()));
        let (has_more, set_has_more) = use_state(scope, || false);
        let (settled_first, set_settled_first) = use_state(scope, || None::<(CommitScope, u32)>);
        let (extra_batch, set_extra_batch) = use_state(scope, || None::<BatchKey>);

        let vcs_for_watcher = vcs.map(Rc::clone);
        let refreshes = WatcherService::use_refresh(scope, watcher, (), move |refresh| {
            if refresh.head || refresh.refs {
                if let Some(vcs) = vcs_for_watcher.as_ref() {
                    vcs.invalidate_commits();
                }
                true
            } else {
                false
            }
        });

        let mut effective_commits = Rc::clone(&commits);
        let mut effective_has_more = has_more;
        let mut first_settled = settled_first == Some((commit_scope, refreshes));
        if !first_settled
            && let Some(vcs) = vcs
            && let Some(mut listed) = vcs.cached_commits(commit_scope, 0, COMMIT_BATCH_SIZE + 1)
        {
            first_settled = true;
            set_settled_first.set(Some((commit_scope, refreshes)));
            let more = listed.len() > COMMIT_BATCH_SIZE;
            if more {
                listed.truncate(COMMIT_BATCH_SIZE);
            }
            if effective_has_more != more {
                effective_has_more = more;
                set_has_more.set(more);
            }
            if *effective_commits != listed {
                let next = Rc::new(listed);
                effective_commits = Rc::clone(&next);
                set_commits.set(next);
            }
        }

        let vcs_for_first = vcs.map(Rc::clone);
        use_effect(scope, (commit_scope, refreshes, first_settled), move || {
            set_extra_batch.update(|pending| {
                if pending.as_ref().is_some_and(|req| {
                    req.generation != refreshes || req.commit_scope != commit_scope
                }) {
                    *pending = None;
                }
            });
            if first_settled {
                return;
            }
            let Some(vcs) = vcs_for_first else {
                return;
            };
            let (resolver, reply) = promise();
            reply.then(move |result: Result<Vec<Commit>, String>| {
                set_settled_first.set(Some((commit_scope, refreshes)));
                let Ok(mut listed) = result else {
                    set_has_more.set(false);
                    return;
                };
                let more = listed.len() > COMMIT_BATCH_SIZE;
                if more {
                    listed.truncate(COMMIT_BATCH_SIZE);
                }
                set_has_more.set(more);
                set_commits.update(|current| {
                    if **current != listed {
                        *current = Rc::new(listed);
                    }
                });
            });
            vcs.list_commits(commit_scope, 0, COMMIT_BATCH_SIZE + 1, resolver);
        });

        let active_extra = extra_batch
            .filter(|req| req.generation == refreshes && req.commit_scope == commit_scope);

        let vcs_for_extra = vcs.map(Rc::clone);
        use_effect(scope, active_extra, move || {
            let (Some(req), Some(vcs)) = (active_extra, vcs_for_extra) else {
                return;
            };
            let (resolver, reply) = promise();
            reply.then(move |result: Result<Vec<Commit>, String>| {
                set_extra_batch.set(None);
                let Ok(mut listed) = result else {
                    set_has_more.set(false);
                    return;
                };
                let more = listed.len() > COMMIT_BATCH_SIZE;
                if more {
                    listed.truncate(COMMIT_BATCH_SIZE);
                }
                set_has_more.set(more);
                if !listed.is_empty() {
                    set_commits.update(|current| {
                        if current.len() == req.skip {
                            let mut combined = (**current).clone();
                            combined.extend(listed);
                            *current = Rc::new(combined);
                        }
                    });
                }
            });
            vcs.list_commits(req.commit_scope, req.skip, COMMIT_BATCH_SIZE + 1, resolver);
        });

        let first_pending = vcs.is_some() && !first_settled;
        let initial_loading = effective_commits.is_empty() && first_pending;
        let loading = first_pending || active_extra.is_some();

        let load_more = if effective_has_more && !loading && vcs.is_some() {
            let current_len = effective_commits.len();
            Some(Rc::new(move || {
                set_extra_batch.update(|pending| {
                    if pending.is_some_and(|req| {
                        req.generation == refreshes && req.commit_scope == commit_scope
                    }) {
                        return;
                    }
                    *pending = Some(BatchKey {
                        generation: refreshes,
                        commit_scope,
                        skip: current_len,
                    });
                });
            }) as Rc<dyn Fn()>)
        } else {
            None
        };

        (effective_commits, load_more, initial_loading)
    }

    pub fn use_refs(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
    ) -> Rc<Vec<Commit>> {
        use_vcs_commits(
            scope,
            (),
            vcs,
            watcher,
            |vcs, ()| vcs.cached_refs(),
            |vcs, (), resolver| vcs.list_refs(resolver),
        )
        .0
    }

    pub fn use_search_commits(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        query: &str,
    ) -> (Rc<Vec<Commit>>, bool) {
        let empty = use_memo(scope, (), Vec::<Commit>::new);
        let trimmed = query.trim().to_owned();
        let (results, matched_query) = use_vcs_commits(
            scope,
            trimmed.clone(),
            vcs,
            watcher,
            |_, _| None,
            |vcs, q, resolver| {
                if !q.is_empty() {
                    vcs.search_commits(q.clone(), SEARCH_COMMIT_LIMIT, resolver);
                }
            },
        );
        if trimmed.is_empty() {
            (empty, false)
        } else {
            let exact = matched_query.as_deref() == Some(trimmed.as_str());
            (results, exact)
        }
    }

    pub fn use_resolved_commits(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        revs: Vec<String>,
    ) -> Rc<Vec<Commit>> {
        use_vcs_commits(
            scope,
            revs,
            vcs,
            watcher,
            |vcs, revs| vcs.cached_resolved_commits(revs),
            |vcs, revs, resolver| vcs.resolve_commits(revs.clone(), resolver),
        )
        .0
    }

    pub fn use_worktree_files(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        enabled: bool,
    ) -> Option<Rc<Vec<File>>> {
        use_vcs_query(
            scope,
            enabled,
            vcs,
            watcher,
            true,
            |_, _| None,
            |vcs, &on, resolver| {
                if on {
                    vcs.list_files(RevisionRange::Worktree, resolver);
                }
            },
        )
        .0
    }

    fn cached_commits(&self, scope: CommitScope, skip: usize, limit: usize) -> Option<Vec<Commit>> {
        (skip == 0)
            .then(|| self.cache.lock().unwrap().read_page(scope, limit))
            .flatten()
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
        self.spawn_query(resolver, move |repo| {
            tracing::info!("listing files");
            repo.get_changed_files(&range, &[])
                .map_err(|e| match e {
                    vcs::Error::Fake(msg) => msg,
                    other => format!(
                        "{:#}",
                        anyhow::Error::new(other).context("listing changed files and line counts")
                    ),
                })
                .inspect(|files| tracing::info!(count = files.len(), "listed files"))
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

fn use_vcs_query<T: Clone + PartialEq + Send + 'static, K: Clone + PartialEq + 'static>(
    scope: &mut Scope,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    watch_worktree: bool,
    read_cached: impl FnOnce(&VcsService, &K) -> Option<T>,
    fetch: impl FnOnce(&VcsService, &K, Resolver<Result<T, String>>) + 'static,
) -> (Option<Rc<T>>, Option<K>) {
    let (loaded, set_loaded) = use_state(scope, || (None::<K>, None::<Rc<T>>));
    let refreshes = WatcherService::use_refresh(scope, watcher, (), move |refresh| {
        (watch_worktree && !refresh.is_empty()) || refresh.head || refresh.refs
    });

    let mut matched_key = loaded.0.clone();
    let mut effective = loaded.1.clone();
    let mut cache_hit = false;
    if let Some(vcs) = vcs
        && let Some(cached) = read_cached(vcs, &key)
    {
        cache_hit = true;
        let next = Rc::new(cached);
        if matched_key.as_ref() != Some(&key) || effective.as_deref() != Some(next.as_ref()) {
            set_loaded.set((Some(key.clone()), Some(Rc::clone(&next))));
        }
        matched_key = Some(key.clone());
        effective = Some(next);
    }

    let vcs_for_effect = vcs.map(Rc::clone);
    let key_for_effect = key;
    use_effect(
        scope,
        (key_for_effect.clone(), refreshes, cache_hit),
        move || {
            if cache_hit {
                return;
            }
            let Some(vcs) = vcs_for_effect else {
                return;
            };
            let settled_key = key_for_effect.clone();
            let (resolver, reply) = promise();
            reply.then(move |result: Result<T, String>| {
                let Ok(listed) = result else {
                    return;
                };
                set_loaded.update(|current| {
                    if current.0.as_ref() != Some(&settled_key)
                        || current.1.as_deref() != Some(&listed)
                    {
                        *current = (Some(settled_key), Some(Rc::new(listed)));
                    }
                });
            });
            fetch(&vcs, &key_for_effect, resolver);
        },
    );

    (effective, matched_key)
}

fn use_vcs_commits<K: Clone + PartialEq + 'static>(
    scope: &mut Scope,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    read_cached: impl FnOnce(&VcsService, &K) -> Option<Vec<Commit>>,
    fetch: impl FnOnce(&VcsService, &K, Resolver<Result<Vec<Commit>, String>>) + 'static,
) -> (Rc<Vec<Commit>>, Option<K>) {
    let empty = use_memo(scope, (), Vec::<Commit>::new);
    let (loaded, matched_key) = use_vcs_query(scope, key, vcs, watcher, false, read_cached, fetch);
    (loaded.unwrap_or(empty), matched_key)
}
