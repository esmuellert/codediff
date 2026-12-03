//! Test services that return given file lists and diffs instead of calling Git.

// Each test binary uses part of this file.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use diff::DiffContent;
use file_types::File;
use loom::testing::Harness;
use loom::{Node, Scope, component, observable, rsx, use_effect};
use syntax::Span;
use ui::services::{DiffService, SyntaxService, VcsService, WorkPool};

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

/// Each listing yields the next list, then no files.
///
/// Each file loads as the first diff given for it. When several are given, each
/// load consumes one until the last, which keeps being returned.
pub fn fake_services(lists: Vec<Vec<File>>, diffs: Vec<DiffContent>) -> FakeServices {
    let pool = WorkPool::new();
    let mut lists = lists.into_iter();
    let diffs = Mutex::new(diffs);

    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(lists.next().unwrap_or_default()),
        |_, _| Ok(Vec::new()),
    ));

    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        let mut diffs = diffs.lock().unwrap();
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

    FakeServices {
        pool,
        vcs,
        diff,
        syntax,
    }
}

pub fn fake_vcs(lists: Vec<Vec<File>>) -> (Rc<VcsService>, WorkPool) {
    let pool = WorkPool::new();
    let mut lists = lists.into_iter();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(lists.next().unwrap_or_default()),
        |_, _| Ok(Vec::new()),
    ));
    (vcs, pool)
}

pub fn fake_diff(diffs: Vec<DiffContent>) -> (Rc<DiffService>, WorkPool) {
    let pool = WorkPool::new();
    let diffs = Mutex::new(diffs);
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        let mut diffs = diffs.lock().unwrap();
        let matching: Vec<usize> = (0..diffs.len())
            .filter(|&index| diffs[index].file() == file)
            .collect();
        match matching.as_slice() {
            [] => Err(format!("cannot read {}", file.path())),
            [only] => Ok(diffs[*only].clone()),
            [first, ..] => Ok(diffs.remove(*first)),
        }
    }));
    (diff, pool)
}

/// Draws until `is_busy()` is false and all queued cross-thread deliveries have settled.
pub fn wait_while(mut is_busy: impl FnMut() -> bool, harness: &mut Harness) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let idle = !is_busy();
        harness.force_draw();
        for _ in 0..4 {
            if !harness.needs_draw() {
                break;
            }
            harness.force_draw();
        }
        if idle && !is_busy() && !harness.needs_draw() {
            return;
        }
        assert!(Instant::now() < deadline, "services never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn wait(services: &FakeServices, harness: &mut Harness) {
    wait_pool(&services.pool, harness);
}

pub fn wait_pool(pool: &WorkPool, harness: &mut Harness) {
    wait_while(|| pool.is_busy(), harness);
}

/// Pre-computed diff results for `DiffCards` tests.
pub fn loaded(contents: Vec<DiffContent>) -> Vec<Result<Arc<DiffContent>, String>> {
    contents.into_iter().map(|c| Ok(Arc::new(c))).collect()
}

/// The spans `SyntaxService` produces for `content`.
pub fn highlighted(content: DiffContent) -> Rc<[Rc<Vec<Vec<Span>>>; 2]> {
    #[component]
    fn HighlightProbe(
        scope: &mut Scope,
        syntax: Rc<SyntaxService>,
        content: Arc<DiffContent>,
        out: Rc<RefCell<[Vec<Vec<Span>>; 2]>>,
    ) -> Node {
        let syntax = Rc::clone(syntax);
        let content = Arc::clone(content);
        let out = Rc::clone(out);
        use_effect(scope, (), move || {
            let (observer, chunks) = observable();
            chunks.subscribe(move |(side, lines)| {
                out.borrow_mut()[side as usize].extend(lines);
            });
            syntax.highlight(content, observer);
        });
        rsx! { loom::Column {} }
    }

    let pool = WorkPool::new();
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let out = Rc::new(RefCell::new([Vec::new(), Vec::new()]));
    let mut harness = Harness::new::<HighlightProbe>(
        HighlightProbeProps {
            syntax,
            content: Arc::new(content),
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    wait_pool(&pool, &mut harness);
    let [orig, modi] = out.take();
    Rc::new([Rc::new(orig), Rc::new(modi)])
}
