//! UI hook for loading and refreshing a selected file via [`DiffService`].

use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{DiffVersion, File};
use loom::{Scope, promise, use_effect, use_ref, use_state};

use super::{DiffKey, DiffService, refresh_affects_sides};
use crate::services::WatcherService;

impl DiffService {
    /// Loads `file` synchronously from cache on Frame 0 when available, or
    /// asynchronously on the [`WorkPool`], and refreshes in place on disk changes.
    pub fn use_file_diff(
        scope: &mut Scope,
        diff: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        file: Option<&Rc<File>>,
    ) -> Option<Result<Arc<DiffContent>, String>> {
        let selected = file.cloned();
        let selected_file = use_ref(scope, || None::<Rc<File>>);
        selected_file.current().clone_from(&selected);

        let key = selected.as_deref().map(DiffKey::of);
        let (loaded, set_loaded) =
            use_state(
                scope,
                || None::<(DiffKey, Result<Arc<DiffContent>, String>)>,
            );

        let diff_for_watcher = diff.map(Rc::clone);
        let refreshes = WatcherService::use_refresh(scope, watcher, key.clone(), move |refresh| {
            if let Some(diff) = diff_for_watcher.as_ref() {
                diff.invalidate(refresh);
            }
            let Some(current_file) = selected_file.current().clone() else {
                return false;
            };
            refresh_affects_file(refresh, &current_file)
        });

        let mut effective = match (&loaded, &key) {
            (Some((loaded_key, result)), Some(k)) if loaded_key == k => Some(result.clone()),
            _ => None,
        };
        let mut cache_hit = false;
        if effective.is_none()
            && let (Some(k), Some(f), Some(d)) = (&key, &selected, diff)
            && let Some(cached) = d.get_cached(f)
        {
            let result = Ok(cached);
            set_loaded.set(Some((k.clone(), result.clone())));
            effective = Some(result);
            cache_hit = true;
        }

        let current_content = match &effective {
            Some(Ok(current)) => Some(Arc::clone(current)),
            _ => None,
        };

        let diff = diff.map(Rc::clone);
        let key_for_effect = key;
        use_effect(scope, (key_for_effect.clone(), refreshes), move || {
            if cache_hit {
                return;
            }
            let (Some(key), Some(file), Some(diff)) = (key_for_effect, selected, diff) else {
                set_loaded.set(None);
                return;
            };
            let (resolver, reply) = promise();
            let prev_arc = current_content.clone();
            reply.then(move |result| {
                if let (Some(prev), Ok(next)) = (&prev_arc, &result)
                    && Arc::ptr_eq(prev, next)
                {
                    return;
                }
                set_loaded.set(Some((key, result)));
            });
            match current_content {
                Some(current) => diff.refresh((*file).clone(), current, resolver),
                None => diff.compute((*file).clone(), resolver),
            }
        });

        effective
    }
}

fn refresh_affects_file(refresh: watcher::Refresh, file: &File) -> bool {
    refresh_affects_sides(
        file.path_of_version(DiffVersion::Original).is_some(),
        file.path_of_version(DiffVersion::Modified).is_some(),
        &file.revs(),
        refresh,
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use file_types::{CommitHash, RepoPath, Rev, Revs};

    use super::*;

    fn file(revs: Revs) -> File {
        File::unchanged_path(RepoPath::new("selected.rs", Path::new("/repo")), revs)
    }

    #[test]
    fn only_changes_to_a_present_mutable_side_refresh() {
        let worktree = file(Revs::worktree_against(CommitHash::new("abc")));
        let staged = file(Revs::new(Rev::Commit(CommitHash::new("abc")), Rev::Index));
        let deleted = File::deleted(
            RepoPath::new("selected.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("abc")),
        );

        assert!(refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &worktree
        ));
        assert!(refresh_affects_file(
            watcher::Refresh {
                index: true,
                ..watcher::Refresh::default()
            },
            &staged
        ));
        assert!(!refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &staged
        ));
        assert!(!refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &deleted
        ));
    }
}
