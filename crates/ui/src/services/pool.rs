//! Shared worker pool with normal and background queues.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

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
