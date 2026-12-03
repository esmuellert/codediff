//! Watches a repository and multicasts refresh events directly to [`loom::Observer`]s.

use std::path::Path;
use std::sync::{Arc, Mutex};

use loom::{Observer, observable};
use watcher::{Refresh, Subscription};

type RefreshHook = Box<dyn Fn(Refresh) + Send + Sync>;

/// Owns the filesystem watcher subscription and multicasts [`Refresh`] events.
pub struct WatcherService {
    _subscription: Option<Subscription>,
    on_refresh: Arc<Option<RefreshHook>>,
    observers: Arc<Mutex<Vec<Observer<Refresh>>>>,
}

impl WatcherService {
    /// Starts watching `repo`, running `on_refresh` before notifying subscribed [`Observer`]s.
    pub fn start(
        repo: &Path,
        on_refresh: impl Fn(Refresh) + Send + Sync + 'static,
    ) -> anyhow::Result<Self> {
        let on_refresh: Arc<Option<RefreshHook>> = Arc::new(Some(Box::new(on_refresh)));
        let observers: Arc<Mutex<Vec<Observer<Refresh>>>> = Arc::new(Mutex::new(Vec::new()));
        let hook_for_emit = Arc::clone(&on_refresh);
        let observers_for_emit = Arc::clone(&observers);
        let subscription = watcher::subscribe(
            repo,
            channel::Emitter::from_fn(move |refresh| {
                deliver(&hook_for_emit, &observers_for_emit, refresh);
                true
            }),
        )?;
        Ok(Self {
            _subscription: Some(subscription),
            on_refresh,
            observers,
        })
    }

    /// Creates an in-memory watcher service without a filesystem watcher for tests.
    pub fn fake() -> Self {
        Self {
            _subscription: None,
            on_refresh: Arc::new(None),
            observers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Subscribes `callback` to repository refresh notifications.
    pub fn subscribe(&self, callback: impl FnMut(Refresh) + 'static) {
        let (observer, changes) = observable();
        changes.subscribe(callback);
        let mut observers = self.observers.lock().expect("watcher observers");
        observers.retain(Observer::is_wanted);
        observers.push(observer);
    }

    /// Delivers `refresh` to every active subscriber.
    pub fn notify(&self, refresh: Refresh) {
        deliver(&self.on_refresh, &self.observers, refresh);
    }
}

fn deliver(
    on_refresh: &Option<RefreshHook>,
    observers: &Mutex<Vec<Observer<Refresh>>>,
    refresh: Refresh,
) {
    if let Some(hook) = on_refresh {
        hook(refresh);
    }
    let active: Vec<Observer<Refresh>> = {
        let mut guard = observers.lock().expect("watcher observers");
        guard.retain(Observer::is_wanted);
        guard.clone()
    };
    for observer in active {
        observer.next(refresh);
    }
}
