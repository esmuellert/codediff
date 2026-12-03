//! Shared worker pool with normal and background queues.

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use ::vcs::Repository;
use anyhow::Context;

const WORKER_COUNT: usize = 4;

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queues {
    normal: VecDeque<Job>,
    background: VecDeque<Job>,
    closed: bool,
}

struct Pool {
    queues: Mutex<Queues>,
    wake: Condvar,
    notify: Box<dyn Fn() + Send + Sync>,
    active_jobs: AtomicUsize,
    repos: Mutex<VecDeque<(PathBuf, Repository)>>,
}

struct ActiveJob<'a>(&'a Pool);

impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        self.0.active_jobs.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) struct RepoCheckout {
    pool: Arc<Pool>,
    entry: Option<(PathBuf, Repository)>,
}

impl Deref for RepoCheckout {
    type Target = Repository;

    fn deref(&self) -> &Self::Target {
        &self.entry.as_ref().expect("checked out").1
    }
}

impl DerefMut for RepoCheckout {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.entry.as_mut().expect("checked out").1
    }
}

impl Drop for RepoCheckout {
    fn drop(&mut self) {
        let Some(entry) = self.entry.take() else {
            return;
        };
        if self.pool.queues.lock().unwrap().closed {
            return;
        }
        let evicted = {
            let mut repos = self.pool.repos.lock().unwrap();
            let evicted = (repos.len() >= WORKER_COUNT)
                .then(|| repos.pop_front())
                .flatten();
            repos.push_back(entry);
            evicted
        };
        drop(evicted);
    }
}

struct PoolOwner(Arc<Pool>);

impl Drop for PoolOwner {
    fn drop(&mut self) {
        self.0.queues.lock().unwrap().closed = true;
        self.0.wake.notify_all();
        let idle_repos = std::mem::take(&mut *self.0.repos.lock().unwrap());
        drop(idle_repos);
    }
}

/// Runs service jobs across four worker threads with normal and background queues.
#[derive(Clone)]
pub struct WorkPool(Arc<PoolOwner>);

impl WorkPool {
    /// Starts four worker threads that call `wake` whenever normal task state updates.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let pool = Arc::new(Pool {
            queues: Mutex::new(Queues::default()),
            wake: Condvar::new(),
            notify: Box::new(wake),
            active_jobs: AtomicUsize::new(0),
            repos: Mutex::new(VecDeque::with_capacity(WORKER_COUNT)),
        });
        for i in 0..WORKER_COUNT {
            let p = Arc::clone(&pool);
            thread::Builder::new()
                .name(format!("worker-{i}"))
                .spawn(move || worker_loop(&p))
                .expect("the worker thread starts");
        }
        Self(Arc::new(PoolOwner(pool)))
    }

    /// Whether any queued or executing jobs remain in this pool.
    pub fn is_busy(&self) -> bool {
        self.0.0.active_jobs.load(Ordering::SeqCst) > 0
    }

    /// Notifies the UI event loop that task or span state changed.
    pub(super) fn wake(&self) {
        (self.0.0.notify)();
    }

    /// Checks out a reusable [`Repository`] handle scoped to this pool.
    pub(super) fn checkout_repo(&self, path: &Path) -> anyhow::Result<RepoCheckout> {
        let pool = Arc::clone(&self.0.0);
        if let Some(found) = {
            let mut repos = pool.repos.lock().unwrap();
            repos
                .iter()
                .position(|(key, repo)| key == path || repo.repo_path().root == path)
                .and_then(|idx| repos.remove(idx))
        } {
            return Ok(RepoCheckout {
                pool,
                entry: Some(found),
            });
        }
        let opened = Repository::open(path).context("opening a repository")?;
        Ok(RepoCheckout {
            pool,
            entry: Some((path.to_path_buf(), opened)),
        })
    }

    /// Queues an interactive UI job onto the normal queue.
    pub(super) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.push(true, Box::new(job));
    }

    /// Queues a non-urgent prefetch or cache-warming job onto the background queue.
    pub(super) fn spawn_background(&self, job: impl FnOnce() + Send + 'static) {
        self.push(false, Box::new(job));
    }

    fn push(&self, normal: bool, job: Job) {
        let pool = &self.0.0;
        pool.active_jobs.fetch_add(1, Ordering::SeqCst);
        let mut queues = pool.queues.lock().unwrap();
        if queues.closed {
            pool.active_jobs.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        match normal {
            true => queues.normal.push_back(job),
            false => queues.background.push_back(job),
        }
        drop(queues);
        pool.wake.notify_one();
    }
}

fn worker_loop(pool: &Pool) {
    let mut queues = pool.queues.lock().unwrap();
    loop {
        match queues
            .normal
            .pop_front()
            .or_else(|| queues.background.pop_front())
        {
            Some(run) => {
                drop(queues);
                let _active = ActiveJob(pool);
                run();
                drop(_active);
                queues = pool.queues.lock().unwrap();
            }
            None if queues.closed => break,
            None => queues = pool.wake.wait(queues).unwrap(),
        }
    }
}
