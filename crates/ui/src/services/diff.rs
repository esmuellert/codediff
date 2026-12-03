//! Computes file diffs on the shared [`WorkPool`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use diff::{DiffContent, Settings};
use file_types::{DiffVersion, File};
use vcs::Repository;

use super::{Resource, WorkPool};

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
        compute: impl FnMut(&File) -> Result<DiffContent, String> + Send + 'static,
    ) -> Self {
        let compute = Mutex::new(compute);
        Self {
            pool,
            compute: Arc::new(move |file| (compute.lock().unwrap())(file)),
        }
    }

    /// Starts reading and diffing `file`.
    pub fn compute(&self, file: File) -> Resource<Arc<DiffContent>> {
        let compute = Arc::clone(&self.compute);
        Resource::spawn(&self.pool, move || compute(&file).map(Arc::new))
    }

    /// Computes `file`'s diff again into an existing `resource`.
    ///
    /// Keeps the current `Arc<DiffContent>` untouched when the text on both
    /// sides is unchanged so downstream syntax spans stay valid.
    pub fn refresh(&self, file: File, resource: &Resource<Arc<DiffContent>>) {
        let (rev, weak) = resource.next_revision();
        let pool = self.pool.clone();
        let compute = Arc::clone(&self.compute);
        self.pool.spawn(move || {
            let Some(slot) = weak.upgrade() else {
                return;
            };
            if slot.lock().unwrap().latest_rev > rev {
                return;
            }
            drop(slot);
            let value = compute(&file).map(Arc::new);
            if let Some(slot) = weak.upgrade() {
                let mut guard = slot.lock().unwrap();
                if rev < guard.published_rev || rev < guard.latest_rev {
                    return;
                }
                guard.published_rev = rev;
                if let (Some(Ok(old)), Ok(new)) = (guard.value.as_ref(), &value)
                    && same_text(old, new)
                {
                    return;
                }
                guard.value = Some(value);
                drop(guard);
                pool.notify();
            }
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
