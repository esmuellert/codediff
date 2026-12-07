//! Preemptive, cancellable, streaming commit search on the shared [`WorkPool`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use file_types::CommitHash;
use loom::Observer;
use vcs::{Commit, CommitScope, Repository, SearchCancel, SearchCursor};

use super::WorkPool;

mod hooks;

pub use self::hooks::CommitSearch;

/// Number of matches fetched per search page.
pub const SEARCH_BATCH_SIZE: usize = 200;

/// Incremental delivery from [`CommitSearchService::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchUpdate {
    Batch(Vec<Commit>),
    Finished { next_cursor: Option<SearchCursor> },
    Failed(String),
}

type SearchFn = Arc<
    dyn Fn(
            &str,
            Option<&SearchCursor>,
            usize,
            &SearchCancel,
            &mut dyn FnMut(Vec<Commit>),
        ) -> Result<Option<SearchCursor>, String>
        + Send
        + Sync,
>;
type RefsFn = Arc<dyn Fn() -> Option<Vec<Commit>> + Send + Sync>;

struct PendingSearch {
    id: u64,
    query: String,
    cursor: Option<SearchCursor>,
    limit: usize,
    observer: Observer<SearchUpdate>,
    cancel: Arc<SearchCancel>,
}

#[derive(Default)]
struct SearchSlot {
    next_id: u64,
    latest_id: u64,
    pending: Option<PendingSearch>,
    active_cancel: Option<Arc<SearchCancel>>,
    running: bool,
}

/// Runs repository-wide commit searches using a single preemptive [`WorkPool`] slot.
///
/// Typing a new query cancels any in-flight `git log` child process and replaces any
/// queued search without spawning additional worker jobs, keeping the remaining
/// [`WorkPool`] threads free for file listings, diffs, and syntax highlighting.
#[derive(Clone)]
pub struct CommitSearchService {
    pool: WorkPool,
    run: SearchFn,
    refs: Option<RefsFn>,
    slot: Arc<Mutex<SearchSlot>>,
}

impl CommitSearchService {
    /// Creates a [`CommitSearchService`] sharing `pool` backed by `repo`.
    pub fn new(pool: WorkPool, repo: Repository) -> Self {
        Self::with_repo(pool, Arc::new(repo), None)
    }

    pub(crate) fn with_repo(pool: WorkPool, repo: Arc<Repository>, refs: Option<RefsFn>) -> Self {
        let run: SearchFn = Arc::new(move |query, cursor, limit, cancel, on_batch| {
            repo.search_commits_page(query, cursor, limit, cancel, on_batch)
                .map_err(|e| match e {
                    vcs::Error::Fake(msg) => msg,
                    other => format!("{other:#}"),
                })
        });
        Self {
            pool,
            run,
            refs,
            slot: Arc::new(Mutex::new(SearchSlot::default())),
        }
    }

    /// Creates a [`CommitSearchService`] sharing `pool` with an in-memory fake commit list.
    pub fn fake(
        pool: WorkPool,
        list_commits: impl FnMut(CommitScope, usize) -> Result<Vec<Commit>, String> + Send + 'static,
    ) -> Self {
        Self::new(pool, Repository::fake(|_| Ok(Vec::new()), list_commits))
    }

    /// Creates a [`CommitSearchService`] with a custom streaming callback for tests.
    pub fn fake_stream(
        pool: WorkPool,
        run: impl Fn(&str, usize, &SearchCancel, &mut dyn FnMut(Vec<Commit>)) -> Result<(), String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::fake_pages(pool, move |query, _cursor, limit, cancel, on_batch| {
            run(query, limit, cancel, on_batch)?;
            Ok(None)
        })
    }

    /// Creates a [`CommitSearchService`] with a custom paginated callback for tests.
    pub fn fake_pages(
        pool: WorkPool,
        run: impl Fn(
            &str,
            Option<&SearchCursor>,
            usize,
            &SearchCancel,
            &mut dyn FnMut(Vec<Commit>),
        ) -> Result<Option<SearchCursor>, String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            pool,
            run: Arc::new(run),
            refs: None,
            slot: Arc::new(Mutex::new(SearchSlot::default())),
        }
    }

    /// Cancels any active or queued search immediately.
    pub fn cancel_active(&self) {
        let (prev_cancel, active_cancel) = {
            let mut slot = self.slot.lock().unwrap();
            let prev_cancel = slot.pending.take().map(|p| p.cancel);
            let active_cancel = slot.active_cancel.take();
            (prev_cancel, active_cancel)
        };
        if let Some(prev) = prev_cancel {
            prev.cancel();
        }
        if let Some(active) = active_cancel {
            active.cancel();
        }
    }

    /// Starts a preemptive streaming search page for `query` from `cursor` into `observer`.
    pub fn search(
        &self,
        query: String,
        cursor: Option<SearchCursor>,
        limit: usize,
        observer: Observer<SearchUpdate>,
    ) -> Arc<SearchCancel> {
        let trimmed = query.trim();
        if limit == 0 || trimmed.is_empty() {
            self.cancel_active();
            let _ = observer.next(SearchUpdate::Finished { next_cursor: None });
            observer.complete();
            return Arc::new(SearchCancel::new());
        }

        let cancel = Arc::new(SearchCancel::new());
        let (should_spawn, prev_cancel, active_cancel) = {
            let mut slot = self.slot.lock().unwrap();
            slot.next_id += 1;
            let id = slot.next_id;
            slot.latest_id = id;
            let prev_cancel = slot.pending.take().map(|p| p.cancel);
            let active_cancel = slot.active_cancel.clone();
            slot.pending = Some(PendingSearch {
                id,
                query: trimmed.to_owned(),
                cursor,
                limit,
                observer,
                cancel: Arc::clone(&cancel),
            });
            let should_spawn = !slot.running;
            if should_spawn {
                slot.running = true;
            }
            (should_spawn, prev_cancel, active_cancel)
        };

        // Cancel outside the slot mutex so `SearchCancel::cancel()` reaping a child
        // process never blocks newer keystrokes from replacing `slot.pending`.
        if let Some(prev) = prev_cancel {
            prev.cancel();
        }
        if let Some(active) = active_cancel {
            active.cancel();
        }

        if should_spawn {
            let run = Arc::clone(&self.run);
            let refs = self.refs.clone();
            let slot = Arc::clone(&self.slot);
            self.pool.spawn(move || {
                worker_loop(&run, refs.as_ref(), &slot);
            });
        }

        cancel
    }
}

fn worker_loop(run: &SearchFn, refs: Option<&RefsFn>, slot: &Mutex<SearchSlot>) {
    loop {
        let job = {
            let mut guard = slot.lock().unwrap();
            let Some(job) = guard.pending.take() else {
                guard.running = false;
                guard.active_cancel = None;
                return;
            };
            if !job.observer.is_wanted() || job.id != guard.latest_id || job.cancel.is_cancelled() {
                guard.active_cancel = None;
                continue;
            }
            guard.active_cancel = Some(Arc::clone(&job.cancel));
            job
        };

        let mut aborted = false;
        let result = run(
            &job.query,
            job.cursor.as_ref(),
            job.limit,
            &job.cancel,
            &mut |mut batch| {
                if !job.observer.is_wanted() || job.cancel.is_cancelled() {
                    job.cancel.cancel();
                    aborted = true;
                    return;
                }
                if batch.is_empty() {
                    return;
                }
                if let Some(cached_refs) = refs.and_then(|read| read()) {
                    hydrate_refs(&mut batch, &cached_refs);
                }
                if !job.observer.next(SearchUpdate::Batch(batch)) {
                    job.cancel.cancel();
                    aborted = true;
                }
            },
        );

        {
            let mut guard = slot.lock().unwrap();
            if guard
                .active_cancel
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &job.cancel))
            {
                guard.active_cancel = None;
            }
        }

        if !aborted && !job.cancel.is_cancelled() && job.observer.is_wanted() {
            match result {
                Ok(next_cursor) => {
                    let _ = job.observer.next(SearchUpdate::Finished { next_cursor });
                    job.observer.complete();
                }
                Err(err) => {
                    let _ = job.observer.next(SearchUpdate::Failed(err));
                    job.observer.complete();
                }
            }
        }
    }
}

fn hydrate_refs(commits: &mut [Commit], refs: &[Commit]) {
    if refs.is_empty() {
        return;
    }
    let mut by_hash: HashMap<&CommitHash, &Commit> = HashMap::with_capacity(refs.len());
    for entry in refs {
        by_hash.insert(&entry.hash, entry);
    }
    for commit in commits {
        if let Some(tip) = by_hash.get(&commit.hash) {
            if !commit.current && tip.current {
                commit.current = true;
            }
            if !commit.origin_head && tip.origin_head {
                commit.origin_head = true;
            }
            if commit.branches.is_empty() && !tip.branches.is_empty() {
                commit.branches = tip.branches.clone();
            }
            if commit.remotes.is_empty() && !tip.remotes.is_empty() {
                commit.remotes = tip.remotes.clone();
            }
            if commit.tags.is_empty() && !tip.tags.is_empty() {
                commit.tags = tip.tags.clone();
            }
        }
    }
}
