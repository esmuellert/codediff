//! Shared hook for `VcsService` commit resources with Frame-0 cache reads and watcher refresh.

use std::path::Path;
use std::rc::Rc;

use loom::{Scope, use_effect, use_memo, use_state};

use crate::services::{Resource, VcsService, WatcherService};

/// Subscribes to `head`/`refs` watcher refreshes and resolves a `VcsService` commit resource,
/// reading prewarmed `Resource::ready` values synchronously on Frame 0.
pub(super) fn use_vcs_resource<T: Clone + PartialEq + 'static, K: Clone + PartialEq + 'static>(
    scope: &mut Scope,
    repo: &Rc<Path>,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    watch_worktree: bool,
    fetch: impl FnOnce(&VcsService, &Path, &K) -> Option<Resource<T>> + 'static,
) -> (Option<Rc<T>>, Option<K>) {
    let (loaded, set_loaded) = use_state(scope, || (None::<K>, None::<Rc<T>>));
    let (refreshes, set_refreshes) = use_state(scope, || 0u32);

    let watcher_for_effect = watcher.map(Rc::clone);
    use_effect(scope, Rc::clone(repo), move || {
        let Some(watcher) = watcher_for_effect else {
            return;
        };
        watcher.subscribe(move |refresh: watcher::Refresh| {
            if (watch_worktree && !refresh.is_empty()) || refresh.head || refresh.refs {
                set_refreshes.update(|n| *n += 1);
            }
        });
    });

    let repo_for_memo = Rc::clone(repo);
    let key_for_memo = key.clone();
    let vcs_for_memo = vcs.map(Rc::clone);
    let resource = use_memo(
        scope,
        (Rc::clone(repo), key.clone(), refreshes),
        move || fetch(vcs_for_memo.as_ref()?, &repo_for_memo, &key_for_memo),
    );

    let mut matched_key = loaded.0.clone();
    let mut effective = loaded.1.clone();
    if let Some(Ok(listed)) = resource
        .as_ref()
        .as_ref()
        .and_then(|res| res.is_ready().then(|| res.take()).flatten())
    {
        let next = Rc::new(listed);
        if matched_key.as_ref() != Some(&key) || effective.as_deref() != Some(next.as_ref()) {
            set_loaded.set((Some(key.clone()), Some(Rc::clone(&next))));
        }
        matched_key = Some(key.clone());
        effective = Some(next);
    }

    let ready = resource.as_ref().as_ref().is_some_and(Resource::is_ready);
    let resource_for_effect = Rc::clone(&resource);
    let key_for_effect = key;
    use_effect(
        scope,
        (Rc::clone(repo), key_for_effect.clone(), refreshes, ready),
        move || {
            let Some(Ok(listed)) = resource_for_effect
                .as_ref()
                .as_ref()
                .and_then(Resource::take)
            else {
                return;
            };
            let settled_key = key_for_effect.clone();
            set_loaded.update(|current| {
                if current.0.as_ref() != Some(&settled_key) || current.1.as_deref() != Some(&listed)
                {
                    *current = (Some(settled_key), Some(Rc::new(listed)));
                }
            });
        },
    );

    (effective, matched_key)
}

pub(super) fn use_vcs_commits<K: Clone + PartialEq + 'static>(
    scope: &mut Scope,
    repo: &Rc<Path>,
    key: K,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
    fetch: impl FnOnce(&VcsService, &Path, &K) -> Option<Resource<Vec<crate::Commit>>> + 'static,
) -> (Rc<Vec<crate::Commit>>, Option<K>) {
    let empty = use_memo(scope, (), Vec::<crate::Commit>::new);
    let (loaded, matched_key) = use_vcs_resource(scope, repo, key, vcs, watcher, false, fetch);
    (loaded.unwrap_or(empty), matched_key)
}
