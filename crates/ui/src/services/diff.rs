//! Loads and diffs files on the shared [`WorkPool`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use diff::{DiffContent, Settings};
use file_types::{DiffVersion, File};
use vcs::Repository;

use super::{Resource, WorkPool};

const MAX_IDLE_REPOS: usize = 4;

type LoadFn = Arc<dyn Fn(&File) -> Result<DiffContent, String> + Send + Sync>;

/// Reads file contents and computes diffs on a [`WorkPool`].
pub struct DiffService {
    pool: WorkPool,
    load: LoadFn,
}

impl DiffService {
    /// Creates a [`DiffService`] sharing `pool` backed by Git repositories.
    pub fn new(pool: WorkPool, settings: Settings) -> Self {
        let repos: Mutex<Vec<(PathBuf, Repository)>> = Mutex::new(Vec::new());
        Self {
            pool,
            load: Arc::new(move |file| load_file(&repos, file, settings)),
        }
    }

    /// Creates a [`DiffService`] sharing `pool` with a custom file loader.
    pub fn fake(
        pool: WorkPool,
        load: impl FnMut(&File) -> Result<DiffContent, String> + Send + 'static,
    ) -> Self {
        let load = Mutex::new(load);
        Self {
            pool,
            load: Arc::new(move |file| (load.lock().unwrap())(file)),
        }
    }

    /// Starts loading and diffing `file`.
    pub fn load(&self, file: File) -> Resource<Arc<DiffContent>> {
        let load = Arc::clone(&self.load);
        Resource::spawn(&self.pool, move || load(&file).map(Arc::new))
    }

    /// Loads and diffs `file` again into an existing `resource`.
    ///
    /// Keeps the current `Arc<DiffContent>` untouched when the text on both
    /// sides is unchanged so downstream syntax spans stay valid.
    pub fn refresh(&self, file: File, resource: &Resource<Arc<DiffContent>>) {
        let (rev, weak) = resource.next_revision();
        let pool = self.pool.clone();
        let load = Arc::clone(&self.load);
        self.pool.spawn(move || {
            let Some(slot) = weak.upgrade() else {
                return;
            };
            if slot.lock().unwrap().latest_rev > rev {
                return;
            }
            drop(slot);
            let value = load(&file).map(Arc::new);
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

fn load_file(
    repos: &Mutex<Vec<(PathBuf, Repository)>>,
    file: &File,
    settings: Settings,
) -> Result<DiffContent, String> {
    let path = file.path().as_str().to_owned();
    let root = file.path().root();
    let cached = {
        let mut guard = repos.lock().unwrap();
        guard
            .iter()
            .position(|(k, r)| k == root || r.repo_path().root == root || root.starts_with(k))
            .map(|i| guard.swap_remove(i))
    };
    let (repo_root, mut repo) = match cached {
        Some(entry) => entry,
        None => {
            let opened = Repository::open(root)
                .context("opening a repository")
                .map_err(|why| format!("{path}: {why:#}"))?;
            (opened.repo_path().root.clone(), opened)
        }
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
    let evicted = {
        let mut guard = repos.lock().unwrap();
        let evicted = (guard.len() >= MAX_IDLE_REPOS).then(|| guard.remove(0));
        guard.push((repo_root, repo));
        evicted
    };
    drop(evicted);
    let (original, modified) = read_pair?;
    DiffContent::new(file.clone(), &original, &modified, settings).map_err(|why| format!("{why:#}"))
}
