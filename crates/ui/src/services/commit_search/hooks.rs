//! UI hook for streaming [`CommitSearchService`] results into a component.

use std::rc::Rc;

use loom::{Scope, observable, use_effect, use_memo, use_state};
use vcs::Commit;

use super::{CommitSearchService, SEARCH_COMMIT_LIMIT, SearchUpdate};
use crate::services::WatcherService;

/// Current search results and liveness state returned by [`CommitSearchService::use_search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSearch {
    pub commits: Rc<Vec<Commit>>,
    pub matched_query: Option<String>,
    pub searching: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct SearchState {
    query: Option<String>,
    generation: u32,
    commits: Rc<Vec<Commit>>,
    settled: bool,
}

impl CommitSearchService {
    /// Streams repository search matches for `query`, cancelling superseded queries immediately.
    pub fn use_search(
        scope: &mut Scope,
        service: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        query: &str,
    ) -> CommitSearch {
        let empty = use_memo(scope, (), Vec::<Commit>::new);
        let trimmed = query.trim().to_owned();
        let refreshes =
            WatcherService::use_refresh(scope, watcher, (), |refresh| refresh.head || refresh.refs);
        let (state, set_state) = use_state(scope, SearchState::default);

        let service_key = service.map(|s| Rc::as_ptr(s) as usize);
        let service_for_effect = service.map(Rc::clone);
        let query_for_effect = trimmed.clone();
        use_effect(
            scope,
            (query_for_effect.clone(), refreshes, service_key),
            move || {
                if query_for_effect.is_empty() {
                    if let Some(service) = service_for_effect {
                        service.cancel_active();
                    }
                    set_state.set(SearchState::default());
                    return Box::new(|| {}) as Box<dyn FnOnce()>;
                }
                let Some(service) = service_for_effect else {
                    return Box::new(|| {});
                };
                let (observer, updates) = observable();
                let q_for_cb = query_for_effect.clone();
                let mut first_batch = true;
                updates.subscribe(move |update| match update {
                    SearchUpdate::Batch(batch) => {
                        let replace = first_batch;
                        first_batch = false;
                        set_state.update(|cur| {
                            if replace
                                || cur.query.as_deref() != Some(q_for_cb.as_str())
                                || cur.generation != refreshes
                            {
                                cur.query = Some(q_for_cb.clone());
                                cur.generation = refreshes;
                                cur.commits = Rc::new(batch);
                                cur.settled = false;
                            } else {
                                let mut next = (*cur.commits).clone();
                                for commit in batch {
                                    if !next.iter().any(|seen| seen.hash == commit.hash) {
                                        next.push(commit);
                                    }
                                }
                                cur.commits = Rc::new(next);
                            }
                        });
                    }
                    SearchUpdate::Finished | SearchUpdate::Failed(_) => {
                        let clear_prior = first_batch;
                        first_batch = false;
                        set_state.update(|cur| {
                            if clear_prior
                                || cur.query.as_deref() != Some(q_for_cb.as_str())
                                || cur.generation != refreshes
                            {
                                cur.commits = Rc::new(Vec::new());
                            }
                            cur.query = Some(q_for_cb.clone());
                            cur.generation = refreshes;
                            cur.settled = true;
                        });
                    }
                });

                let cancel = service.search(query_for_effect, SEARCH_COMMIT_LIMIT, observer);
                Box::new(move || {
                    cancel.cancel();
                })
            },
        );

        if trimmed.is_empty() {
            return CommitSearch {
                commits: empty,
                matched_query: None,
                searching: false,
            };
        }

        let current_gen = state.generation == refreshes;
        let same_query = current_gen && state.query.as_deref() == Some(trimmed.as_str());
        let searching = service.is_some() && (!same_query || !state.settled);
        let matched_query = current_gen.then(|| state.query.clone()).flatten();
        let commits = if current_gen {
            Rc::clone(&state.commits)
        } else {
            empty
        };

        CommitSearch {
            commits,
            matched_query,
            searching,
        }
    }
}
