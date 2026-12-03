//! Shared worker pool with normal and background queues, plus [`Resource`] handles.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const WORKER_COUNT: usize = 4;

type Job = Box<dyn FnOnce() + Send>;

struct Slot<T> {
    value: Option<Result<T, String>>,
    latest_rev: u64,
    published_rev: u64,
}

/// An asynchronous result populated on a [`WorkPool`].
pub struct Resource<T>(Arc<Mutex<Slot<T>>>);

impl<T> Clone for Resource<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Resource<T> {
    pub(super) fn ready(value: Result<T, String>) -> Self {
        Self(Arc::new(Mutex::new(Slot {
            value: Some(value),
            latest_rev: 1,
            published_rev: 1,
        })))
    }

    fn pending() -> Self {
        Self(Arc::new(Mutex::new(Slot {
            value: None,
            latest_rev: 0,
            published_rev: 0,
        })))
    }

    pub fn is_ready(&self) -> bool {
        self.0.lock().unwrap().value.is_some()
    }

    pub fn take(&self) -> Option<Result<T, String>> {
        self.0.lock().unwrap().value.take()
    }

    pub fn get(&self) -> Option<Result<T, String>>
    where
        T: Clone,
    {
        self.0.lock().unwrap().value.clone()
    }
}

#[derive(Default)]
struct Queues {
    normal: VecDeque<Job>,
    background: VecDeque<Job>,
    closed: bool,
}

struct Pool {
    queues: Mutex<Queues>,
    work_available: Condvar,
    notify: Box<dyn Fn() + Send + Sync>,
    active_jobs: AtomicUsize,
}

struct ActiveJob<'a>(&'a Pool);

impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        self.0.active_jobs.fetch_sub(1, Ordering::SeqCst);
    }
}

struct PoolOwner(Arc<Pool>);

impl Drop for PoolOwner {
    fn drop(&mut self) {
        self.0.queues.lock().unwrap().closed = true;
        self.0.work_available.notify_all();
    }
}

/// Runs service jobs across four worker threads with normal and background queues.
#[derive(Clone)]
pub struct WorkPool(Arc<PoolOwner>);

impl WorkPool {
    /// Starts four worker threads that call `notify` whenever normal task state updates.
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        let pool = Arc::new(Pool {
            queues: Mutex::new(Queues::default()),
            work_available: Condvar::new(),
            notify: Box::new(notify),
            active_jobs: AtomicUsize::new(0),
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

    /// Notifies the listener that resource or span state changed.
    pub(super) fn notify(&self) {
        (self.0.0.notify)();
    }

    /// Queues an interactive UI job onto the normal queue.
    pub(super) fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.push(true, Box::new(job));
    }

    /// Queues a non-urgent prefetch job onto the background queue.
    pub(super) fn spawn_background(&self, job: impl FnOnce() + Send + 'static) {
        self.push(false, Box::new(job));
    }

    /// Computes a new [`Resource`] on the normal queue.
    pub(super) fn compute<T: Send + 'static>(
        &self,
        compute: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Resource<T> {
        let resource = Resource::pending();
        self.refresh(&resource, compute, |_, _| true);
        resource
    }

    /// Recomputes `resource` in place on the normal queue without overwriting newer revisions.
    ///
    /// When both the existing and computed values are `Ok`, `should_publish(old, new)`
    /// decides whether to replace the stored value and notify the UI.
    pub(super) fn refresh<T: Send + 'static>(
        &self,
        resource: &Resource<T>,
        compute: impl FnOnce() -> Result<T, String> + Send + 'static,
        should_publish: impl FnOnce(&T, &T) -> bool + Send + 'static,
    ) {
        let rev = {
            let mut guard = resource.0.lock().unwrap();
            guard.latest_rev += 1;
            guard.latest_rev
        };
        let weak = Arc::downgrade(&resource.0);
        let pool = self.clone();
        self.spawn(move || {
            let Some(slot) = weak.upgrade() else {
                return;
            };
            if slot.lock().unwrap().latest_rev > rev {
                return;
            }
            drop(slot);
            let value = compute();
            if let Some(slot) = weak.upgrade() {
                let mut guard = slot.lock().unwrap();
                if rev < guard.published_rev || rev < guard.latest_rev {
                    return;
                }
                guard.published_rev = rev;
                if let (Some(Ok(old)), Ok(new)) = (guard.value.as_ref(), &value)
                    && !should_publish(old, new)
                {
                    return;
                }
                guard.value = Some(value);
                drop(guard);
                pool.notify();
            }
        });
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
        pool.work_available.notify_one();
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
            None => queues = pool.work_available.wait(queues).unwrap(),
        }
    }
}
