//! Computes and caches file diffs with initial syntax spans on the shared [`WorkPool`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use diff::{DiffContent, Settings};
use file_types::{DiffVersion, File, RepoPath, Rev, Revs};
use loom::Resolver;
use vcs::Repository;

use super::lru::Lru;
use super::{SyntaxService, WorkPool};

mod hooks;

const DIFF_CACHE_CAPACITY: usize = 64;

type ComputeFn = Arc<dyn Fn(&File) -> Result<DiffContent, String> + Send + Sync>;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct DiffKey {
    original: Option<RepoPath>,
    modified: Option<RepoPath>,
    revs: Revs,
}

impl DiffKey {
    pub(super) fn of(file: &File) -> Self {
        Self {
            original: file.path_of_version(DiffVersion::Original).cloned(),
            modified: file.path_of_version(DiffVersion::Modified).cloned(),
            revs: file.revs(),
        }
    }

    fn matches_refresh(&self, refresh: watcher::Refresh) -> bool {
        refresh_affects_sides(
            self.original.is_some(),
            self.modified.is_some(),
            &self.revs,
            refresh,
        )
    }
}

pub(super) fn refresh_affects_sides(
    has_original: bool,
    has_modified: bool,
    revs: &Revs,
    refresh: watcher::Refresh,
) -> bool {
    [(has_original, &revs.before), (has_modified, &revs.after)]
        .into_iter()
        .any(|(present, rev)| {
            present
                && match rev {
                    Rev::Worktree => refresh.worktree,
                    Rev::Index | Rev::Conflict(_) => refresh.index,
                    Rev::Commit(_) => false,
                }
        })
}

/// Reads file contents, computes diffs, and caches diffs on a [`WorkPool`].
#[derive(Clone)]
pub struct DiffService {
    pool: WorkPool,
    compute: ComputeFn,
    syntax: SyntaxService,
    cache: Arc<Mutex<Lru<DiffKey, Arc<DiffContent>>>>,
}

impl DiffService {
    /// Creates a [`DiffService`] sharing `pool` and `syntax` for the repository at `repo_root`.
    pub fn new(
        pool: WorkPool,
        repo_root: PathBuf,
        settings: Settings,
        syntax: SyntaxService,
    ) -> Self {
        let repos: Mutex<Vec<Repository>> = Mutex::new(Vec::new());
        Self {
            pool,
            compute: Arc::new(move |file| compute_file_diff(&repos, &repo_root, file, settings)),
            syntax,
            cache: Arc::new(Mutex::new(Lru::new(DIFF_CACHE_CAPACITY))),
        }
    }

    /// Creates a [`DiffService`] sharing `pool` with a custom diff computation.
    pub fn fake(
        pool: WorkPool,
        compute: impl Fn(&File) -> Result<DiffContent, String> + Send + Sync + 'static,
    ) -> Self {
        let syntax = SyntaxService::new(pool.clone());
        Self::fake_with_syntax(pool, syntax, compute)
    }

    /// Creates a [`DiffService`] sharing `pool` and `syntax` with a custom diff computation.
    pub fn fake_with_syntax(
        pool: WorkPool,
        syntax: SyntaxService,
        compute: impl Fn(&File) -> Result<DiffContent, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pool,
            compute: Arc::new(compute),
            syntax,
            cache: Arc::new(Mutex::new(Lru::new(DIFF_CACHE_CAPACITY))),
        }
    }

    /// Returns a cached diff synchronously on Frame 0 if present.
    pub(crate) fn get_cached(&self, file: &File) -> Option<Arc<DiffContent>> {
        let key = DiffKey::of(file);
        self.cache.lock().unwrap().get(&key).cloned()
    }

    /// Reads and diffs `file` on the normal queue, delivering into `resolver`.
    pub fn compute(&self, file: File, resolver: Resolver<Result<Arc<DiffContent>, String>>) {
        let key = DiffKey::of(&file);
        if let Some(hit) = self.cache.lock().unwrap().get(&key).cloned() {
            let _ = resolver.resolve(Ok(hit));
            return;
        }
        let compute = Arc::clone(&self.compute);
        let syntax = self.syntax.clone();
        let cache = Arc::clone(&self.cache);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            if let Some(hit) = cache.lock().unwrap().get(&key).cloned() {
                let _ = resolver.resolve(Ok(hit));
                return;
            }
            let result =
                compute(&file).map(|diff_content| store_diff(&cache, &syntax, key, diff_content));
            let _ = resolver.resolve(result);
        });
    }

    /// Warms `file` into the cache on the background queue if not already cached.
    pub fn prefetch(&self, file: File) {
        let key = DiffKey::of(&file);
        if self.cache.lock().unwrap().contains(&key) {
            return;
        }
        let compute = Arc::clone(&self.compute);
        let syntax = self.syntax.clone();
        let cache = Arc::clone(&self.cache);
        self.pool.spawn_background(move || {
            if cache.lock().unwrap().contains(&key) {
                return;
            }
            if let Ok(diff_content) = compute(&file) {
                store_diff(&cache, &syntax, key, diff_content);
            }
        });
    }

    /// Evicts cached entries whose mutable side matches `refresh`.
    pub fn invalidate(&self, refresh: watcher::Refresh) {
        if refresh.worktree || refresh.index {
            self.cache
                .lock()
                .unwrap()
                .retain(|key, _| !key.matches_refresh(refresh));
        }
    }

    /// Evicts cached worktree and staged entries (e.g. when staging toggles).
    pub fn invalidate_mutable(&self) {
        self.invalidate(watcher::Refresh {
            worktree: true,
            index: true,
            ..watcher::Refresh::default()
        });
    }

    fn refresh(
        &self,
        file: File,
        current: Arc<DiffContent>,
        resolver: Resolver<Result<Arc<DiffContent>, String>>,
    ) {
        let key = DiffKey::of(&file);
        let compute = Arc::clone(&self.compute);
        let syntax = self.syntax.clone();
        let cache = Arc::clone(&self.cache);
        self.pool.spawn(move || {
            if !resolver.is_wanted() {
                return;
            }
            let result = match compute(&file) {
                Ok(new) if same_text(&current, &new) => Ok(current),
                Ok(new) => Ok(store_diff(&cache, &syntax, key, new)),
                Err(err) => Err(err),
            };
            let _ = resolver.resolve(result);
        });
    }
}

fn store_diff(
    cache: &Mutex<Lru<DiffKey, Arc<DiffContent>>>,
    syntax: &SyntaxService,
    key: DiffKey,
    diff_content: DiffContent,
) -> Arc<DiffContent> {
    let content = Arc::new(diff_content);
    syntax.warm_prefix(&content);
    cache.lock().unwrap().insert(key, Arc::clone(&content));
    content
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
