//! Computes file diffs on the shared [`WorkPool`].

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use diff::{DiffContent, Settings};
use file_types::{DiffVersion, File, Rev};
use loom::{Resolver, Scope, promise, use_effect, use_ref, use_state};
use vcs::Repository;

use super::{WatcherService, WorkPool};

type ComputeFn = Arc<dyn Fn(&File) -> Result<DiffContent, String> + Send + Sync>;

/// Reads file contents and computes diffs on a [`WorkPool`].
pub struct DiffService {
    pool: WorkPool,
    compute: ComputeFn,
}

impl DiffService {
    /// Creates a [`DiffService`] sharing `pool` for the repository at `repo_root`.
    pub fn new(pool: WorkPool, repo_root: PathBuf, settings: Settings) -> Self {
        let repos: Mutex<Vec<Repository>> = Mutex::new(Vec::new());
        Self {
            pool,
            compute: Arc::new(move |file| compute_file_diff(&repos, &repo_root, file, settings)),
        }
    }

    /// Creates a [`DiffService`] sharing `pool` with a custom diff computation.
    pub fn fake(
        pool: WorkPool,
        compute: impl Fn(&File) -> Result<DiffContent, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pool,
            compute: Arc::new(compute),
        }
    }

    /// Reads and diffs `file` on the normal queue, delivering into `resolver`.
    pub fn compute(&self, file: File, resolver: Resolver<Result<Arc<DiffContent>, String>>) {
        let compute = Arc::clone(&self.compute);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let _ = resolver.resolve(compute(&file).map(Arc::new));
        });
    }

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

    fn refresh(
        &self,
        file: File,
        current: Arc<DiffContent>,
        resolver: Resolver<Result<Arc<DiffContent>, String>>,
    ) {
        let compute = Arc::clone(&self.compute);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let result = match compute(&file) {
                Ok(new) if same_text(&current, &new) => Ok(current),
                other => other.map(Arc::new),
            };
            let _ = resolver.resolve(result);
        });
    }
}

/// Whether two diffs are of the same file with the same text on each side.
fn same_text(old: &DiffContent, new: &DiffContent) -> bool {
    old.file() == new.file()
        && match (old, new) {
            (DiffContent::Diff(old), DiffContent::Diff(new)) => {
                [DiffVersion::Original, DiffVersion::Modified]
                    .into_iter()
                    .all(|side| old.alignment.lines(side) == new.alignment.lines(side))
            }
            (DiffContent::SingleFile(old), DiffContent::SingleFile(new)) => old.lines == new.lines,
            _ => false,
        }
}

fn compute_file_diff(
    repos: &Mutex<Vec<Repository>>,
    repo_root: &Path,
    file: &File,
    settings: Settings,
) -> Result<DiffContent, String> {
    let path = file.path().as_str().to_owned();
    let mut repo = match repos.lock().unwrap().pop() {
        Some(cached) => cached,
        None => Repository::open(repo_root)
            .context("opening a repository")
            .map_err(|why| format!("{path}: {why:#}"))?,
    };
    let read_pair = (|| {
        let original = repo
            .get_file_content(file, DiffVersion::Original)
            .context("reading the before side")?;
        let modified = repo
            .get_file_content(file, DiffVersion::Modified)
            .context("reading the after side")?;
        Ok((original, modified))
    })()
    .map_err(|why: anyhow::Error| format!("{path}: {why:#}"));
    repos.lock().unwrap().push(repo);
    let (original, modified) = read_pair?;
    DiffContent::new(file.clone(), &original, &modified, settings).map_err(|why| format!("{why:#}"))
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
