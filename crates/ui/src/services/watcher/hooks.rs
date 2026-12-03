//! UI hook for subscribing a component to [`WatcherService`] refreshes.

use std::rc::Rc;

use loom::{Scope, use_effect, use_state};
use watcher::Refresh;

use super::WatcherService;

impl WatcherService {
    /// Subscribes to repository refresh notifications matching `matches` and
    /// returns a monotonic counter that increments on each match.
    pub fn use_refresh<D: Clone + PartialEq + 'static>(
        scope: &mut Scope,
        watcher: Option<&Rc<Self>>,
        deps: D,
        matches: impl Fn(Refresh) -> bool + 'static,
    ) -> u32 {
        let (refreshes, set_refreshes) = use_state(scope, || 0u32);
        let watcher = watcher.map(Rc::clone);
        use_effect(scope, deps, move || {
            let Some(watcher) = watcher else {
                return;
            };
            watcher.subscribe(move |refresh| {
                if matches(refresh) {
                    set_refreshes.update(|n| *n += 1);
                }
            });
        });
        refreshes
    }
}
