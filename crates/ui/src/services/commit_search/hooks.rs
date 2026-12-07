//! UI hook for streaming [`CommitSearchService`] results into a component.

use std::rc::Rc;

use loom::{Scope, observable, use_effect, use_memo, use_state};
use vcs::{Commit, SearchCursor};

use super::{CommitSearchService, SEARCH_BATCH_SIZE, SearchUpdate};
use crate::services::WatcherService;

/// Current search results, pagination trigger, and liveness state returned by [`CommitSearchService::use_search`].
#[derive(Clone)]
pub struct CommitSearch {
    pub commits: Rc<Vec<Commit>>,
    pub matched_query: Option<String>,
    pub load_more: Option<Rc<dyn Fn()>>,
    pub searching: bool,
    pub loading_more: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct SearchState {
    query: Option<String>,
    generation: u32,
    commits: Rc<Vec<Commit>>,
    settled: bool,
    next_cursor: Option<SearchCursor>,
}

#[derive(Clone, PartialEq, Eq)]
struct ExtraSearch {
    query: String,
    generation: u32,
    loaded_len: usize,
    cursor: SearchCursor,
}

impl CommitSearchService {
    /// Streams repository search matches for `query` page by page, cancelling superseded queries immediately.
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
        let (extra_search, set_extra_search) = use_state(scope, || None::<ExtraSearch>);

        let service_key = service.map(|s| Rc::as_ptr(s) as usize);
        let service_for_effect = service.map(Rc::clone);
        let query_for_effect = trimmed.clone();
        use_effect(
            scope,
            (query_for_effect.clone(), refreshes, service_key),
            move || {
                set_extra_search.set(None);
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
                                cur.next_cursor = None;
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
                    SearchUpdate::Finished { next_cursor } => {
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
                            cur.next_cursor = next_cursor;
                        });
                    }
                    SearchUpdate::Failed(_) => {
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
                            cur.next_cursor = None;
                        });
                    }
                });

                let cancel = service.search(query_for_effect, None, SEARCH_BATCH_SIZE, observer);
                Box::new(move || {
                    cancel.cancel();
                })
            },
        );

        let active_extra = extra_search.clone().filter(|req| {
            !trimmed.is_empty() && req.generation == refreshes && req.query == trimmed
        });
        let service_for_extra = service.map(Rc::clone);
        use_effect(scope, (active_extra.clone(), service_key), move || {
            let (Some(req), Some(service)) = (active_extra, service_for_extra) else {
                return Box::new(|| {}) as Box<dyn FnOnce()>;
            };
            let (observer, updates) = observable();
            let q_for_cb = req.query.clone();
            let gen_for_cb = req.generation;
            updates.subscribe(move |update| match update {
                SearchUpdate::Batch(batch) => {
                    set_state.update(|cur| {
                        if cur.query.as_deref() != Some(q_for_cb.as_str())
                            || cur.generation != gen_for_cb
                        {
                            return;
                        }
                        let mut next = (*cur.commits).clone();
                        for commit in batch {
                            if !next.iter().any(|seen| seen.hash == commit.hash) {
                                next.push(commit);
                            }
                        }
                        cur.commits = Rc::new(next);
                    });
                }
                SearchUpdate::Finished { next_cursor } => {
                    set_extra_search.set(None);
                    set_state.update(|cur| {
                        if cur.query.as_deref() == Some(q_for_cb.as_str())
                            && cur.generation == gen_for_cb
                        {
                            cur.next_cursor = next_cursor;
                        }
                    });
                }
                SearchUpdate::Failed(_) => {
                    set_extra_search.set(None);
                    set_state.update(|cur| {
                        if cur.query.as_deref() == Some(q_for_cb.as_str())
                            && cur.generation == gen_for_cb
                        {
                            cur.next_cursor = None;
                        }
                    });
                }
            });

            let cancel = service.search(req.query, Some(req.cursor), SEARCH_BATCH_SIZE, observer);
            Box::new(move || {
                cancel.cancel();
            })
        });

        if trimmed.is_empty() {
            return CommitSearch {
                commits: empty,
                matched_query: None,
                load_more: None,
                searching: false,
                loading_more: false,
            };
        }

        let current_gen = state.generation == refreshes;
        let same_query = current_gen && state.query.as_deref() == Some(trimmed.as_str());
        let loading_more = extra_search
            .as_ref()
            .is_some_and(|req| req.generation == refreshes && req.query == trimmed);
        let searching = service.is_some() && (!same_query || !state.settled || loading_more);
        let matched_query = current_gen.then(|| state.query.clone()).flatten();
        let commits = if current_gen {
            Rc::clone(&state.commits)
        } else {
            empty
        };

        let load_more = if same_query
            && state.settled
            && !loading_more
            && service.is_some()
            && let Some(cursor) = state.next_cursor.clone()
        {
            let query_for_more = trimmed;
            let loaded_len = commits.len();
            Some(Rc::new(move || {
                set_extra_search.update(|pending| {
                    if pending.as_ref().is_some_and(|req| {
                        req.generation == refreshes && req.query == query_for_more
                    }) {
                        return;
                    }
                    *pending = Some(ExtraSearch {
                        query: query_for_more.clone(),
                        generation: refreshes,
                        loaded_len,
                        cursor: cursor.clone(),
                    });
                });
            }) as Rc<dyn Fn()>)
        } else {
            None
        };

        CommitSearch {
            commits,
            matched_query,
            load_more,
            searching,
            loading_more,
        }
    }
}
