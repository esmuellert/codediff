//! UI hooks for reading [`VcsService`] state on a `loom::Scope`.

use std::rc::Rc;

use file_types::File;
use loom::{Resolver, Scope, promise, use_effect, use_memo, use_state};
use vcs::{Commit, CommitScope, RevisionRange};

use super::VcsService;
use crate::services::WatcherService;

const COMMIT_BATCH_SIZE: usize = 500;
const SEARCH_COMMIT_LIMIT: usize = 200;

impl VcsService {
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

    /// Lists changed files for `range`, reading synchronously from cache on
    /// Frame 0 when available and refreshing in place on disk changes.
    pub fn use_files(
        scope: &mut Scope,
        vcs: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        range: RevisionRange,
    ) -> (Rc<Vec<File>>, Option<String>) {
        let empty = use_memo(scope, (), Vec::<File>::new);
        let (files, set_files) = use_state(scope, || Rc::clone(&empty));
        let (settled, set_settled) = use_state(scope, || None::<(RevisionRange, u32)>);
        let (error, set_error) = use_state(scope, || None::<String>);

        let vcs_for_watcher = vcs.map(Rc::clone);
        let range_for_watcher = range.clone();
        let refreshes =
            WatcherService::use_refresh(scope, watcher, range.clone(), move |refresh| {
                if let Some(vcs) = vcs_for_watcher.as_ref() {
                    vcs.invalidate(refresh);
                }
                refresh_affects_listing(refresh, &range_for_watcher)
            });

        let mut effective_files = Rc::clone(&files);
        let mut cache_hit = false;
        if settled.as_ref() != Some(&(range.clone(), refreshes))
            && let Some(vcs) = vcs
            && let Some(listed) = vcs.cached_files(&range)
        {
            cache_hit = true;
            set_error.set(None);
            set_settled.set(Some((range.clone(), refreshes)));
            let next = Rc::new(listed);
            effective_files = Rc::clone(&next);
            set_files.set(next);
        }

        let vcs_for_list = vcs.map(Rc::clone);
        let range_for_list = range.clone();
        use_effect(scope, (range, refreshes), move || {
            if cache_hit {
                return;
            }
            let Some(vcs) = vcs_for_list else {
                return;
            };
            let range_for_settle = range_for_list.clone();
            let (resolver, reply) = promise::<Result<Vec<File>, String>>();
            reply.then(move |result| match result {
                Ok(listed) => {
                    set_error.set(None);
                    set_settled.set(Some((range_for_settle, refreshes)));
                    set_files.set(Rc::new(listed));
                }
                Err(err) => {
                    set_error.set(Some(err));
                }
            });
            vcs.list_files(range_for_list, resolver);
        });

        (effective_files, error)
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
            |vcs, &on| {
                on.then(|| vcs.cached_files(&RevisionRange::Worktree))
                    .flatten()
            },
            |vcs, &on, resolver| {
                if on {
                    vcs.list_files(RevisionRange::Worktree, resolver);
                }
            },
        )
        .0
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

fn refresh_affects_listing(refresh: watcher::Refresh, revision_range: &RevisionRange) -> bool {
    match revision_range {
        RevisionRange::Worktree => !refresh.is_empty(),
        RevisionRange::Against(_) => refresh.worktree || refresh.head || refresh.refs,
        RevisionRange::Staged(_) => refresh.index || refresh.head || refresh.refs,
        RevisionRange::Between(_, _) | RevisionRange::MergeBase(_, _) => {
            refresh.head || refresh.refs
        }
    }
}
