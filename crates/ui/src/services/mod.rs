//! Bridges between components and worker threads.

pub mod diff;
pub mod pool;
pub mod syntax;
pub mod vcs;
pub mod watcher;

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

pub use self::diff::DiffService;
pub use self::pool::WorkPool;
pub use self::syntax::SyntaxService;
pub use self::vcs::VcsService;
pub use self::watcher::WatcherService;

pub(super) struct Slot<T> {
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

    pub(super) fn spawn(
        pool: &WorkPool,
        compute: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self
    where
        T: Send + 'static,
    {
        Self::spawn_after(pool, Duration::ZERO, || false, compute)
    }

    pub(super) fn spawn_after(
        pool: &WorkPool,
        delay: Duration,
        is_cancelled: impl Fn() -> bool + Send + 'static,
        compute: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self
    where
        T: Send + 'static,
    {
        let inner = Arc::new(Mutex::new(Slot {
            value: None,
            latest_rev: 1,
            published_rev: 0,
        }));
        let weak = Arc::downgrade(&inner);
        let notify_pool = pool.clone();
        pool.spawn(move || {
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            if is_cancelled() {
                return;
            }
            let Some(slot) = weak.upgrade() else {
                return;
            };
            if slot.lock().unwrap().latest_rev > 1 {
                return;
            }
            drop(slot);
            let value = compute();
            if is_cancelled() {
                return;
            }
            if let Some(slot) = weak.upgrade() {
                let mut guard = slot.lock().unwrap();
                if guard.latest_rev == 1 {
                    guard.published_rev = 1;
                    guard.value = Some(value);
                    drop(guard);
                    notify_pool.notify();
                }
            }
        });
        Self(inner)
    }

    pub(super) fn next_revision(&self) -> (u64, Weak<Mutex<Slot<T>>>) {
        let mut guard = self.0.lock().unwrap();
        guard.latest_rev += 1;
        let rev = guard.latest_rev;
        drop(guard);
        (rev, Arc::downgrade(&self.0))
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
