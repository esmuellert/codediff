//! Shared hook for `VcsService` queries with synchronous Frame-0 cache reads and watcher refresh.

use std::rc::Rc;

use loom::{Resolver, Scope, promise, use_effect, use_memo, use_state};

use crate::services::{VcsService, WatcherService};

/// Subscribes to watcher refreshes, reads synchronous `VcsService` caches on Frame 0,
/// and dispatches cache misses through `loom::promise`.
pub(super) fn use_vcs_resource<
    T: Clone + PartialEq + Send + 'static,
    K: Clone + PartialEq + 'static,
>(
    scope: &mut Scope,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    watch_worktree: bool,
    read_cached: impl FnOnce(&VcsService, &K) -> Option<T>,
    fetch: impl FnOnce(&VcsService, &K, Resolver<Result<T, String>>) + 'static,
) -> (Option<Rc<T>>, Option<K>) {
    let (loaded, set_loaded) = use_state(scope, || (None::<K>, None::<Rc<T>>));
    let (refreshes, set_refreshes) = use_state(scope, || 0u32);

    let watcher_for_effect = watcher.map(Rc::clone);
    use_effect(scope, (), move || {
        let Some(watcher) = watcher_for_effect else {
            return;
        };
        watcher.subscribe(move |refresh: watcher::Refresh| {
            if (watch_worktree && !refresh.is_empty()) || refresh.head || refresh.refs {
                set_refreshes.update(|n| *n += 1);
            }
        });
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

pub(super) fn use_vcs_commits<K: Clone + PartialEq + 'static>(
    scope: &mut Scope,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    read_cached: impl FnOnce(&VcsService, &K) -> Option<Vec<crate::Commit>>,
    fetch: impl FnOnce(&VcsService, &K, Resolver<Result<Vec<crate::Commit>, String>>) + 'static,
) -> (Rc<Vec<crate::Commit>>, Option<K>) {
    let empty = use_memo(scope, (), Vec::<crate::Commit>::new);
    let (loaded, matched_key) =
        use_vcs_resource(scope, key, vcs, watcher, false, read_cached, fetch);
    (loaded.unwrap_or(empty), matched_key)
}
