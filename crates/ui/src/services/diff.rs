//! Loads and diffs files on the shared [`WorkPool`].

use std::sync::{Arc, Mutex};

use anyhow::Context;
use diff::{DiffContent, Settings};
use file_types::{DiffVersion, File};

use super::{Resource, WorkPool};

type LoadFn = Arc<dyn Fn(&WorkPool, &File) -> Result<DiffContent, String> + Send + Sync>;

/// Reads file contents and computes diffs on a [`WorkPool`].
pub struct DiffService {
    pool: WorkPool,
    load: LoadFn,
}

impl DiffService {
    /// Creates a [`DiffService`] sharing `pool` backed by Git repositories.
    pub fn new(pool: WorkPool, settings: Settings) -> Self {
        Self {
            pool,
            load: Arc::new(move |pool, file| load_file(pool, file, settings)),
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
            load: Arc::new(move |_, file| (load.lock().unwrap())(file)),
        }
    }

    /// Starts loading and diffing `file`.
    pub fn load(&self, file: File) -> Resource<Arc<DiffContent>> {
        let pool = self.pool.clone();
        let load = Arc::clone(&self.load);
        Resource::spawn(&self.pool, move || load(&pool, &file).map(Arc::new))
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
            let value = load(&pool, &file).map(Arc::new);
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
                pool.wake();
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

fn load_file(pool: &WorkPool, file: &File, settings: Settings) -> Result<DiffContent, String> {
    let path = file.path().as_str().to_owned();
    let mut repo = pool
        .checkout_repo(file.path().root())
        .map_err(|why| format!("{path}: {why:#}"))?;
    let original = repo
        .get_file_content(file, DiffVersion::Original)
        .context("reading the before side")
        .map_err(|why| format!("{path}: {why:#}"))?;
    let modified = repo
        .get_file_content(file, DiffVersion::Modified)
        .context("reading the after side")
        .map_err(|why| format!("{path}: {why:#}"))?;
    drop(repo);
    DiffContent::new(file.clone(), &original, &modified, settings).map_err(|why| format!("{why:#}"))
}
