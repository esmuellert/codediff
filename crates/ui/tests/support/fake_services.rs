//! Test services that return given file lists and diffs instead of calling Git.

// Each test binary uses part of this file.
#![allow(dead_code)]

use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use diff::DiffContent;
use file_types::File;
use loom::testing::Harness;
use syntax::Span;
use ui::services::{DiffService, Resource, SyntaxService, VcsService, WorkPool};

pub struct FakeServices {
    pub pool: WorkPool,
    pub vcs: Rc<VcsService>,
    pub diff: Rc<DiffService>,
    pub syntax: Rc<SyntaxService>,
}

impl FakeServices {
    pub fn is_busy(&self) -> bool {
        self.pool.is_busy()
    }
}

pub fn test_pool() -> (WorkPool, Receiver<()>) {
    let (redraw_tx, redraws) = mpsc::channel();
    let pool = WorkPool::new(move || {
        let _ = redraw_tx.send(());
    });
    (pool, redraws)
}

/// Each listing yields the next list, then no files.
///
/// Each file loads as the first diff given for it. When several are given, each
/// load consumes one until the last, which keeps being returned.
pub fn fake_services(
    lists: Vec<Vec<File>>,
    diffs: Vec<DiffContent>,
) -> (FakeServices, Receiver<()>) {
    let (pool, redraws) = test_pool();
    let mut lists = lists.into_iter();
    let mut diffs = diffs;

    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_, _| Ok(lists.next().unwrap_or_default()),
        |_, _, _| Ok(Vec::new()),
    ));

    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        let matching: Vec<usize> = (0..diffs.len())
            .filter(|&index| diffs[index].file() == file)
            .collect();
        match matching.as_slice() {
            [] => Err(format!("cannot read {}", file.path())),
            [only] => Ok(diffs[*only].clone()),
            [first, ..] => Ok(diffs.remove(*first)),
        }
    }));

    let syntax = Rc::new(SyntaxService::new(pool.clone()));

    (
        FakeServices {
            pool,
            vcs,
            diff,
            syntax,
        },
        redraws,
    )
}

pub fn fake_vcs(lists: Vec<Vec<File>>) -> (Rc<VcsService>, WorkPool, Receiver<()>) {
    let (pool, redraws) = test_pool();
    let mut lists = lists.into_iter();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_, _| Ok(lists.next().unwrap_or_default()),
        |_, _, _| Ok(Vec::new()),
    ));
    (vcs, pool, redraws)
}

pub fn fake_diff(diffs: Vec<DiffContent>) -> (Rc<DiffService>, WorkPool, Receiver<()>) {
    let (pool, redraws) = test_pool();
    let mut diffs = diffs;
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        let matching: Vec<usize> = (0..diffs.len())
            .filter(|&index| diffs[index].file() == file)
            .collect();
        match matching.as_slice() {
            [] => Err(format!("cannot read {}", file.path())),
            [only] => Ok(diffs[*only].clone()),
            [first, ..] => Ok(diffs.remove(*first)),
        }
    }));
    (diff, pool, redraws)
}

/// Draws until `is_busy()` is false and the last drawing saw every update.
pub fn wait_while(
    mut is_busy: impl FnMut() -> bool,
    redraws: &Receiver<()>,
    harness: &mut Harness,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let idle = !is_busy();
        while redraws.try_recv().is_ok() {}
        harness.redraw_all();
        // Effects may set state that needs further frames.
        for _ in 0..4 {
            harness.force_draw();
        }
        if idle && !is_busy() && redraws.try_recv().is_err() {
            return;
        }
        assert!(Instant::now() < deadline, "services never finished");
        let _ = redraws.recv_timeout(Duration::from_millis(20));
    }
}

pub fn wait(services: &FakeServices, redraws: &Receiver<()>, harness: &mut Harness) {
    wait_pool(&services.pool, redraws, harness);
}

pub fn wait_pool(pool: &WorkPool, redraws: &Receiver<()>, harness: &mut Harness) {
    wait_while(|| pool.is_busy(), redraws, harness);
}

/// Each content loaded and diffed into its own task.
pub fn loaded(contents: Vec<DiffContent>) -> Vec<Resource<Arc<DiffContent>>> {
    let files: Vec<File> = contents
        .iter()
        .map(|content| content.file().clone())
        .collect();
    let (diff, pool, redraws) = fake_diff(contents);
    let loaded = files.into_iter().map(|file| diff.compute(file)).collect();
    while pool.is_busy() {
        let _ = redraws.recv_timeout(Duration::from_millis(20));
    }
    loaded
}

/// The spans `SyntaxService` produces for `content`.
pub fn highlighted(content: DiffContent) -> Arc<Mutex<[Vec<Vec<Span>>; 2]>> {
    let (pool, redraws) = test_pool();
    let syntax = SyntaxService::new(pool.clone());
    let spans = syntax.highlight(Arc::new(content));
    while pool.is_busy() {
        let _ = redraws.recv_timeout(Duration::from_millis(20));
    }
    spans
}
