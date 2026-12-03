//! Lazily loads commit history in 500-commit batches when `RevisionPicker` is mounted.

use std::rc::Rc;

use loom::{Scope, promise, use_effect, use_state};

use crate::services::{VcsService, WatcherService};
use crate::{Commit, CommitScope};

pub(super) const BATCH_SIZE: usize = 500;
pub(super) const PREFETCH_MARGIN: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
struct BatchKey {
    generation: u32,
    commit_scope: CommitScope,
    skip: usize,
}

#[allow(clippy::type_complexity)]
pub(super) fn use_commits(
    scope: &mut Scope,
    commit_scope: CommitScope,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
) -> (Rc<Vec<Commit>>, Option<Rc<dyn Fn()>>, bool) {
    let (commits, set_commits) = use_state(scope, || Rc::new(Vec::<Commit>::new()));
    let (has_more, set_has_more) = use_state(scope, || false);
    let (refreshes, set_refreshes) = use_state(scope, || 0u32);
    let (settled_first, set_settled_first) = use_state(scope, || None::<(CommitScope, u32)>);
    let (extra_batch, set_extra_batch) = use_state(scope, || None::<BatchKey>);

    let watcher_for_effect = watcher.map(Rc::clone);
    let vcs_for_watcher = vcs.map(Rc::clone);
    use_effect(scope, (), move || {
        let Some(watcher) = watcher_for_effect else {
            return;
        };
        watcher.subscribe(move |refresh: watcher::Refresh| {
            if refresh.head || refresh.refs {
                if let Some(vcs) = vcs_for_watcher.as_ref() {
                    vcs.invalidate_commits();
                }
                set_refreshes.update(|n| *n += 1);
            }
        });
    });

    // Synchronous Frame-0 read when `VcsService` already holds a prefetched first page.
    let mut effective_commits = Rc::clone(&commits);
    let mut effective_has_more = has_more;
    let mut first_settled = settled_first == Some((commit_scope, refreshes));
    if !first_settled
        && let Some(vcs) = vcs
        && let Some(mut listed) = vcs.cached_commits(commit_scope, 0, BATCH_SIZE + 1)
    {
        first_settled = true;
        set_settled_first.set(Some((commit_scope, refreshes)));
        let more = listed.len() > BATCH_SIZE;
        if more {
            listed.truncate(BATCH_SIZE);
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
            if pending
                .as_ref()
                .is_some_and(|req| req.generation != refreshes || req.commit_scope != commit_scope)
            {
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
            let more = listed.len() > BATCH_SIZE;
            if more {
                listed.truncate(BATCH_SIZE);
            }
            set_has_more.set(more);
            set_commits.update(|current| {
                if **current != listed {
                    *current = Rc::new(listed);
                }
            });
        });
        vcs.list_commits(commit_scope, 0, BATCH_SIZE + 1, resolver);
    });

    let active_extra =
        extra_batch.filter(|req| req.generation == refreshes && req.commit_scope == commit_scope);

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
            let more = listed.len() > BATCH_SIZE;
            if more {
                listed.truncate(BATCH_SIZE);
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
        vcs.list_commits(req.commit_scope, req.skip, BATCH_SIZE + 1, resolver);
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
