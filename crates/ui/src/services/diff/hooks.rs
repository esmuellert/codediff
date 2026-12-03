//! UI hook for loading and refreshing a selected file via [`DiffService`].

use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{DiffVersion, File, Rev};
use loom::{Scope, promise, use_effect, use_ref, use_state};

use super::DiffService;
use crate::services::WatcherService;

impl DiffService {
    /// Loads `file` and refreshes it in place when disk state changes.
    pub fn use_file_diff(
        scope: &mut Scope,
        diff: Option<&Rc<Self>>,
        watcher: Option<&Rc<WatcherService>>,
        file: Option<&Rc<File>>,
    ) -> Option<Result<Arc<DiffContent>, String>> {
        let selected = file.cloned();
        let selected_file = use_ref(scope, || None::<Rc<File>>);
        selected_file.current().clone_from(&selected);

        let path_and_revs: Option<(file_types::RepoPath, file_types::Revs)> =
            selected.as_deref().map(|f| (f.path().clone(), f.revs()));
        let (loaded, set_loaded) = use_state(scope, || {
            None::<(
                (file_types::RepoPath, file_types::Revs),
                Result<Arc<DiffContent>, String>,
            )>
        });
        let refreshes =
            WatcherService::use_refresh(scope, watcher, path_and_revs.clone(), move |refresh| {
                let Some(current_file) = selected_file.current().clone() else {
                    return false;
                };
                refresh_affects_file(refresh, &current_file)
            });

        let current_content = match (&loaded, &path_and_revs) {
            (Some((loaded_key, Ok(current))), Some(key)) if loaded_key == key => {
                Some(Arc::clone(current))
            }
            _ => None,
        };

        let diff = diff.map(Rc::clone);
        let key_for_effect = path_and_revs.clone();
        use_effect(scope, (key_for_effect.clone(), refreshes), move || {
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

        let key = path_and_revs?;
        match &loaded {
            Some((loaded_key, result)) if *loaded_key == key => Some(result.clone()),
            _ => None,
        }
    }
}

fn refresh_affects_file(refresh: watcher::Refresh, file: &File) -> bool {
    [DiffVersion::Original, DiffVersion::Modified]
        .into_iter()
        .any(|version| {
            file.path_of_version(version).is_some()
                && match file.rev(version) {
                    Rev::Worktree => refresh.worktree,
                    Rev::Index | Rev::Conflict(_) => refresh.index,
                    Rev::Commit(_) => false,
                }
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use file_types::{CommitHash, RepoPath, Revs};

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
