//! Preloads full-repository refs and runs live `git log` commit searches for `/` mode.

use std::rc::Rc;

use loom::{Scope, use_memo};

use crate::Commit;
use crate::components::vcs_resource::use_vcs_commits;
use crate::services::{VcsService, WatcherService};

const SEARCH_COMMIT_LIMIT: usize = 200;

pub(super) fn use_refs(
    scope: &mut Scope,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
) -> Rc<Vec<Commit>> {
    use_vcs_commits(scope, (), vcs, watcher, |vcs, ()| Some(vcs.list_refs())).0
}

pub(super) fn use_search_commits(
    scope: &mut Scope,
    query: &str,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
) -> (Rc<Vec<Commit>>, bool) {
    let empty = use_memo(scope, (), Vec::<Commit>::new);
    let trimmed = query.trim().to_owned();
    let (results, matched_query) =
        use_vcs_commits(scope, trimmed.clone(), vcs, watcher, |vcs, q| {
            if q.is_empty() {
                let _ = vcs.search_commits(String::new(), 0);
                None
            } else {
                Some(vcs.search_commits(q.clone(), SEARCH_COMMIT_LIMIT))
            }
        });
    if trimmed.is_empty() {
        (empty, false)
    } else {
        let exact = matched_query.as_deref() == Some(trimmed.as_str());
        (results, exact)
    }
}
