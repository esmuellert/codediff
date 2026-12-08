//! Unit and integration tests for `WorkPool`, `VcsService`, `DiffService`, and `SyntaxService`.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use diff::{Diff, DiffContent, Settings, SingleFile};
use file_types::{ChangeType, CommitHash, DiffVersion, File, RepoPath, Rev, Revs, Stats};
use loom::testing::Harness;
use loom::{Column, Node, Resolver, Scope, component, promise, rsx, use_effect};
use syntax::Span;
use ui::Theme;
use ui::components::diff_viewer::{DiffViewer, DiffViewerProps};
use ui::components::{Context, Ui, UiProps};
use ui::services::{
    CommitSearchService, DiffService, SearchUpdate, SyntaxService, VcsService, WatcherService,
    WorkPool,
};
use vcs::{Commit, RangeBase, RevisionRange};

fn file(path: &str) -> File {
    File::unchanged_path(
        RepoPath::new(path, Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("base")),
    )
}

fn content(path: &str, after: &str) -> DiffContent {
    let before = ["fn main() { let value = 1; }"];
    let after = [after];
    let changed = diff::compute(&before, &after, Settings::default()).unwrap();
    DiffContent::Diff(Diff {
        file: file(path),
        alignment: diff::align(changed, &before, &after).unwrap(),
    })
}

fn diff_and_syntax_services(
    contents: Vec<DiffContent>,
) -> (WorkPool, DiffService, Rc<SyntaxService>) {
    let pool = WorkPool::new();
    let diff = DiffService::fake(pool.clone(), move |file| {
        contents
            .iter()
            .find(|content| content.file() == file)
            .cloned()
            .ok_or_else(|| format!("cannot read {}", file.path()))
    });
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    (pool, diff, syntax)
}

fn wait_until_idle(pool: &WorkPool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while pool.is_busy() {
        assert!(Instant::now() < deadline, "service never finished");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_harness(pool: &WorkPool, harness: &mut Harness) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let idle = !pool.is_busy();
        harness.force_draw();
        for _ in 0..4 {
            if !harness.needs_draw() {
                break;
            }
            harness.force_draw();
        }
        if idle && !pool.is_busy() && !harness.needs_draw() {
            return;
        }
        assert!(Instant::now() < deadline, "service never finished");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[component]
fn Runner(scope: &mut Scope, setup: Rc<RefCell<Option<Box<dyn FnOnce()>>>>) -> Node {
    let setup = Rc::clone(setup);
    use_effect(scope, (), move || {
        if let Some(run) = setup.borrow_mut().take() {
            run();
        }
    });
    rsx! { Column {} }
}

fn mount_effect(setup: impl FnOnce() + 'static) -> Harness {
    let setup = Rc::new(RefCell::new(Some(Box::new(setup) as Box<dyn FnOnce()>)));
    let mut h = Harness::new::<Runner>(RunnerProps { setup }, 1, 1);
    h.force_draw();
    h
}

/// Runs a one-shot promise job inside a `Harness` and waits until `pool` settles.
fn eval_promise<T: Send + 'static>(
    pool: &WorkPool,
    start: impl FnOnce(Resolver<T>) + 'static,
) -> Option<T> {
    let out = Rc::new(RefCell::new(None));
    let out_for_effect = Rc::clone(&out);
    let mut h = mount_effect(move || {
        let (resolver, reply) = promise();
        reply.then(move |val| {
            *out_for_effect.borrow_mut() = Some(val);
        });
        start(resolver);
    });
    wait_harness(pool, &mut h);
    out.borrow_mut().take()
}

fn collect_highlight(
    pool: &WorkPool,
    syntax: &Rc<SyntaxService>,
    content: Arc<DiffContent>,
) -> [Vec<Vec<Span>>; 2] {
    #[component]
    fn HighlightHost(
        scope: &mut Scope,
        syntax: Rc<SyntaxService>,
        content: Arc<DiffContent>,
        out: Rc<RefCell<ui::services::SideSpans>>,
    ) -> Node {
        let spans = SyntaxService::use_spans(scope, Some(syntax), Some(content));
        *out.borrow_mut() = spans;
        rsx! { Column {} }
    }

    let out = Rc::new(RefCell::new(Rc::new([
        Rc::new(Vec::new()),
        Rc::new(Vec::new()),
    ])));
    let mut h = Harness::new::<HighlightHost>(
        HighlightHostProps {
            syntax: Rc::clone(syntax),
            content,
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    wait_harness(pool, &mut h);
    let spans = out.borrow();
    [(*spans[0]).clone(), (*spans[1]).clone()]
}

fn occupy_workers(blockers: Vec<Rc<VcsService>>) -> Harness {
    mount_effect(move || {
        for vcs in blockers {
            let (resolver, reply) = promise();
            reply.then(|_| {});
            vcs.list_files(RevisionRange::Worktree, resolver);
        }
    })
}

#[test]
fn every_open_file_gets_its_own_diff_and_colours() {
    let (pool, diff, syntax) = diff_and_syntax_services(vec![
        content("a.rs", "fn main() { let value = 2; }"),
        content("b.rs", "fn main() { let other = 3; }"),
    ]);
    let diff = Rc::new(diff);
    let d1 = Rc::clone(&diff);
    let d2 = Rc::clone(&diff);
    let a_content = eval_promise(&pool, move |r| d1.compute(file("a.rs"), r))
        .unwrap()
        .unwrap();
    let b_content = eval_promise(&pool, move |r| d2.compute(file("b.rs"), r))
        .unwrap()
        .unwrap();
    let a_spans = collect_highlight(&pool, &syntax, Arc::clone(&a_content));
    let b_spans = collect_highlight(&pool, &syntax, Arc::clone(&b_content));

    for ((content, spans), expected) in [(&a_content, &a_spans), (&b_content, &b_spans)]
        .into_iter()
        .zip(["let value = 2", "let other = 3"])
    {
        let line = content
            .alignment()
            .unwrap()
            .line(DiffVersion::Modified, 1)
            .unwrap();
        assert!(line.contains(expected), "{line}");
        assert!(!spans[DiffVersion::Original as usize][0].is_empty());
        assert!(!spans[DiffVersion::Modified as usize][0].is_empty());
    }
}

#[test]
fn a_file_that_cannot_be_read_reports_why_and_the_next_one_still_loads() {
    let (pool, diff, _syntax) = diff_and_syntax_services(vec![content("good.rs", "fn good() {}")]);
    let diff = Rc::new(diff);
    let d1 = Rc::clone(&diff);
    let d2 = Rc::clone(&diff);
    let bad = eval_promise(&pool, move |r| d1.compute(file("bad.rs"), r)).unwrap();
    let good = eval_promise(&pool, move |r| d2.compute(file("good.rs"), r)).unwrap();

    assert_eq!(bad.err().as_deref(), Some("cannot read bad.rs"));
    assert!(good.is_ok());
}

#[test]
fn a_file_nobody_holds_any_more_is_not_read() {
    let entered = Arc::new(Barrier::new(5));
    let released = Arc::new(Barrier::new(5));
    let reads = Arc::new(Mutex::new(Vec::new()));
    let read_paths = Arc::clone(&reads);
    let pool = WorkPool::new();

    let mut blockers = Vec::new();
    for _ in 0..4 {
        let e = Arc::clone(&entered);
        let r = Arc::clone(&released);
        blockers.push(Rc::new(VcsService::fake(
            pool.clone(),
            move |_| {
                e.wait();
                r.wait();
                Ok(Vec::new())
            },
            |_, _| Ok(Vec::new()),
        )));
    }
    let mut blocker_h = occupy_workers(blockers);
    entered.wait();

    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        read_paths
            .lock()
            .unwrap()
            .push(file.path().as_str().to_owned());
        Ok(DiffContent::SingleFile(SingleFile {
            file: file.clone(),
            lines: Arc::new(vec!["text".to_owned()]),
        }))
    }));

    #[component]
    fn SwitchHost(
        scope: &mut Scope,
        target: String,
        diff: Rc<DiffService>,
        out: Rc<RefCell<Option<Result<Arc<DiffContent>, String>>>>,
    ) -> Node {
        let target = target.clone();
        let diff = Rc::clone(diff);
        let out = Rc::clone(out);
        use_effect(scope, target.clone(), move || {
            let (resolver, reply) = promise();
            reply.then(move |res| {
                *out.borrow_mut() = Some(res);
            });
            diff.compute(file(&target), resolver);
        });
        rsx! { Column {} }
    }

    let out = Rc::new(RefCell::new(None));
    let mut switch_h = Harness::new::<SwitchHost>(
        SwitchHostProps {
            target: "b.txt".to_owned(),
            diff: Rc::clone(&diff),
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    switch_h.force_draw();
    switch_h.set_props::<SwitchHost>(SwitchHostProps {
        target: "a.txt".to_owned(),
        diff: Rc::clone(&diff),
        out: Rc::clone(&out),
    });
    switch_h.force_draw();

    released.wait();
    wait_harness(&pool, &mut switch_h);
    wait_harness(&pool, &mut blocker_h);

    assert_eq!(*reads.lock().unwrap(), ["a.txt"]);
    assert!(matches!(&*out.borrow(), Some(Ok(_))));
}

#[test]
fn a_listed_repository_reports_its_files_or_why_it_could_not() {
    let pool = WorkPool::new();
    let mut responses = vec![Err("not a repository".to_owned()), Ok(vec![file("a.rs")])];
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| responses.pop().unwrap(),
        |_, _| Ok(Vec::new()),
    ));

    let v1 = Rc::clone(&vcs);
    let listed = eval_promise(&pool, move |r| v1.list_files(RevisionRange::Worktree, r)).unwrap();
    assert_eq!(listed, Ok(vec![file("a.rs")]));

    let v2 = Rc::clone(&vcs);
    let failed = eval_promise(&pool, move |r| v2.list_files(RevisionRange::Worktree, r)).unwrap();
    assert_eq!(failed, Err("not a repository".to_owned()));
}

#[component]
fn ViewerHarnessHost(
    scope: &mut Scope,
    file: Rc<File>,
    diff: Rc<DiffService>,
    syntax: Rc<SyntaxService>,
    watcher: Rc<WatcherService>,
) -> Node {
    let (viewer_mode, set_viewer_mode) =
        loom::use_state(scope, || file_types::ViewerMode::SideBySide);
    let (wrap, set_wrap) = loom::use_state(scope, || true);
    rsx! {
        Ui {
            value: Context {
                theme: Rc::new(Theme::DARK),
                file: Some(Rc::clone(file)),
                diff: Some(Rc::clone(diff)),
                syntax: Some(Rc::clone(syntax)),
                watcher: Some(Rc::clone(watcher)),
                ..Context::default()
            },
            DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
        }
    }
}

#[test]
fn refreshing_a_file_whose_text_is_the_same_keeps_its_arc_identity_and_syntax() {
    let text = content("a.rs", "fn main() { let value = 2; }");
    let reads = Arc::new(AtomicUsize::new(0));
    let reads_for_diff = Arc::clone(&reads);
    let pool = WorkPool::new();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |_| {
        reads_for_diff.fetch_add(1, Ordering::SeqCst);
        Ok(text.clone())
    }));

    #[component]
    fn FileDiffHost(
        scope: &mut Scope,
        file: Rc<File>,
        diff: Rc<DiffService>,
        watcher: Rc<WatcherService>,
        out: Rc<RefCell<Option<Arc<DiffContent>>>>,
    ) -> Node {
        if let Some(Ok(content)) =
            DiffService::use_file_diff(scope, Some(diff), Some(watcher), Some(file))
        {
            *out.borrow_mut() = Some(content);
        }
        rsx! { Column {} }
    }

    let watcher = Rc::new(WatcherService::fake());
    let out = Rc::new(RefCell::new(None));
    let mut h = Harness::new::<FileDiffHost>(
        FileDiffHostProps {
            file: Rc::new(file("a.rs")),
            diff,
            watcher: Rc::clone(&watcher),
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    wait_harness(&pool, &mut h);
    let diff_before = out.borrow().clone().expect("initial diff loaded");

    watcher.notify(watcher::Refresh {
        worktree: true,
        ..watcher::Refresh::default()
    });
    wait_harness(&pool, &mut h);
    let diff_after = out.borrow().clone().expect("refreshed diff loaded");

    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert!(
        Arc::ptr_eq(&diff_before, &diff_after),
        "unchanged diff text on refresh must preserve Arc<DiffContent> pointer identity"
    );
}

#[test]
fn refreshing_a_file_whose_text_changed_replaces_its_diff_and_stops_dropped_syntax_job() {
    let lines: Vec<String> = (0..3000)
        .map(|line| format!("let old{line} = 1;"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let unchanged = diff::compute(&lines, &lines, Settings::default()).unwrap();
    let long_text = DiffContent::Diff(Diff {
        file: file("a.rs"),
        alignment: diff::align(unchanged, &lines, &lines).unwrap(),
    });
    let short_text = content("a.rs", "fn main() { let value = 3; }");
    let reads = Mutex::new(vec![short_text, long_text]);
    let pool = WorkPool::new();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |_| {
        Ok(reads.lock().unwrap().pop().unwrap())
    }));
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let watcher = Rc::new(WatcherService::fake());

    let mut h = Harness::new::<ViewerHarnessHost>(
        ViewerHarnessHostProps {
            file: Rc::new(file("a.rs")),
            diff: Rc::clone(&diff),
            syntax: Rc::clone(&syntax),
            watcher: Rc::clone(&watcher),
        },
        80,
        6,
    );
    wait_harness(&pool, &mut h);
    assert!(h.screen().join("\n").contains("let old0 = 1;"));

    watcher.notify(watcher::Refresh {
        worktree: true,
        ..Default::default()
    });
    wait_harness(&pool, &mut h);

    assert!(h.screen().join("\n").contains("let value = 3;"));
}

struct FixtureRepo {
    dir: PathBuf,
}

impl FixtureRepo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("codediff-services-{name}-{}", std::process::id()));
        fixtures::repo(&dir).expect("building the fixture repository");
        Self { dir }
    }
}

impl Drop for FixtureRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn untracked_and_deleted_files_carry_one_sided_counts() {
    let fixture = FixtureRepo::new("one-sided-counts");
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(&fixture.dir).unwrap(),
    ));
    let v1 = Rc::clone(&vcs);
    let files = eval_promise(&pool, move |r| v1.list_files(RevisionRange::Worktree, r))
        .unwrap()
        .unwrap();

    let untracked = files
        .iter()
        .find(|file| file.path().as_str() == "untracked.txt")
        .expect("untracked file is listed");
    assert_eq!(untracked.get_stats(), Some(Stats::new(1, 0)));

    let deleted = files
        .iter()
        .find(|file| file.path().as_str() == "deleted.txt")
        .expect("deleted file is listed");
    assert_eq!(deleted.get_stats(), Some(Stats::new(0, 1)));

    let binary = files
        .into_iter()
        .find(|file| file.path().as_str() == "picture.png")
        .expect("binary file is listed");
    let diff = Rc::new(DiffService::new(
        pool.clone(),
        fixture.dir.clone(),
        Settings::default(),
    ));
    let binary_res = eval_promise(&pool, move |r| diff.compute(binary, r)).unwrap();
    assert_eq!(
        binary_res.err().as_deref(),
        Some("picture.png is binary — there are no lines to review")
    );
}

#[test]
fn a_file_staged_and_edited_again_carries_a_count_per_revision_pair() {
    let fixture = FixtureRepo::new("counts");
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(&fixture.dir).unwrap(),
    ));
    let files = eval_promise(&pool, move |r| vcs.list_files(RevisionRange::Worktree, r))
        .unwrap()
        .unwrap();

    let found: Vec<(&'static str, Option<Stats>)> = files
        .iter()
        .filter(|file| file.path().as_str() == "staged-then-edited.txt")
        .map(|file| (file.revs().heading(), file.get_stats()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("Changes", Some(Stats::new(1, 0))),
            ("Staged Changes", Some(Stats::new(1, 1))),
        ],
        "{found:?}"
    );
}

#[test]
fn commit_to_commit_listing_open_and_colour_produce_aligned_diffs_and_spans() {
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "codediff-services-between-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("creating fixture dir");

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());

    let git = |args: &[&str], date: &str| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_AUTHOR_NAME", "codediff fixtures")
            .env("GIT_AUTHOR_EMAIL", "fixture@codediff.test")
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_NAME", "codediff fixtures")
            .env("GIT_COMMITTER_EMAIL", "fixture@codediff.test")
            .env("GIT_COMMITTER_DATE", date)
            .output()
            .expect("running git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };

    git(&["init", "-q", "-b", "main"], "2026-01-01T00:00:00Z");
    git(
        &["config", "core.autocrlf", "false"],
        "2026-01-01T00:00:00Z",
    );
    git(&["config", "diff.renames", "true"], "2026-01-01T00:00:00Z");

    fs::write(
        dir.join("src/engine.rs"),
        "pub fn compute(limit: usize) -> usize {\n    let base = 1;\n    limit + base\n}\n",
    )
    .unwrap();
    fs::write(dir.join("src/obsolete.rs"), "pub fn old() {}\n").unwrap();
    git(&["add", "-A"], "2026-01-01T00:00:00Z");
    git(&["commit", "-qm", "first"], "2026-01-01T00:00:00Z");
    let first = git(&["rev-parse", "HEAD"], "2026-01-01T00:00:00Z");

    fs::write(
        dir.join("src/engine.rs"),
        "pub fn compute(limit: usize) -> usize {\n    let step = 2;\n    limit.saturating_add(step)\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/added.rs"),
        "pub fn added() -> bool {\n    true\n}\n",
    )
    .unwrap();
    git(&["rm", "-q", "src/obsolete.rs"], "2026-01-02T00:00:00Z");
    git(&["add", "-A"], "2026-01-02T00:00:00Z");
    git(&["commit", "-qm", "second"], "2026-01-02T00:00:00Z");
    let second = git(&["rev-parse", "HEAD"], "2026-01-02T00:00:00Z");

    fs::write(dir.join("dirty.rs"), "pub fn dirty() {}\n").unwrap();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(&dir).unwrap(),
    ));
    let diff = Rc::new(DiffService::new(
        pool.clone(),
        dir.clone(),
        Settings::default(),
    ));
    let syntax = SyntaxService::new(pool.clone());

    let files = eval_promise(&pool, move |r| {
        vcs.list_files(
            RevisionRange::Range {
                from: first,
                to: second,
                base: RangeBase::Direct,
            },
            r,
        )
    })
    .expect("files loaded")
    .expect("listing succeeded");

    let summary: Vec<(&str, ChangeType, Option<Stats>)> = files
        .iter()
        .map(|file| {
            (
                file.path().as_str(),
                file.get_change_type(),
                file.get_stats(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("src/added.rs", ChangeType::Added, Some(Stats::new(3, 0))),
            (
                "src/engine.rs",
                ChangeType::Modified,
                Some(Stats::new(2, 2))
            ),
            (
                "src/obsolete.rs",
                ChangeType::Deleted,
                Some(Stats::new(0, 1))
            ),
        ]
    );

    let engine = files
        .into_iter()
        .find(|file| file.path().as_str() == "src/engine.rs")
        .expect("engine.rs listed");
    let content = eval_promise(&pool, move |r| diff.compute(engine, r))
        .expect("diff loaded")
        .expect("diff computed");
    let alignment = content.alignment().expect("two-sided alignment");
    assert_eq!(
        alignment.line(DiffVersion::Original, 2),
        Some("    let base = 1;")
    );
    assert_eq!(
        alignment.line(DiffVersion::Modified, 2),
        Some("    let step = 2;")
    );

    let spans = collect_highlight(&pool, &Rc::new(syntax), content);
    assert!(!spans[DiffVersion::Original as usize].is_empty());
    assert!(!spans[DiffVersion::Modified as usize].is_empty());
    assert!(
        spans[DiffVersion::Original as usize]
            .iter()
            .any(|line_spans| !line_spans.is_empty()),
        "original commit lines received syntax spans"
    );
    assert!(
        spans[DiffVersion::Modified as usize]
            .iter()
            .any(|line_spans| !line_spans.is_empty()),
        "modified commit lines received syntax spans"
    );
}

#[test]
fn list_commits_and_toggle_stage_serialize_cleanly_on_vcs_service() {
    let dir = std::env::temp_dir().join(format!(
        "codediff-vcs-service-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create tempdir");
    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let repo = TempRepo(dir);
    let root = repo.0.as_path();

    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .status()
            .expect("running git");
        assert!(status.success(), "git {args:?} failed");
    };

    git(&["init", "-b", "main", "--quiet"]);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "first commit", "--quiet"]);
    fs::write(root.join("a.txt"), "two\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "second commit", "--quiet"]);
    fs::write(root.join("a.txt"), "three\n").unwrap();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(root).unwrap(),
    ));
    let v1 = Rc::clone(&vcs);
    let commits = eval_promise(&pool, move |r| {
        v1.list_commits(vcs::CommitScope::Smart, 0, 10, r)
    })
    .expect("commits populated")
    .expect("commits ok");
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "second commit");
    assert_eq!(commits[1].subject, "first commit");

    let repo_path = RepoPath::new("a.txt", root);
    let worktree_revs = Revs::worktree_against(commits[0].hash.clone());
    vcs.toggle_stage(&repo_path, &worktree_revs);
    wait_until_idle(&pool);
    let v2 = Rc::clone(&vcs);
    let staged_files = eval_promise(&pool, move |r| v2.list_files(RevisionRange::Worktree, r))
        .unwrap()
        .unwrap();
    assert_eq!(staged_files.len(), 1);
    assert_eq!(staged_files[0].revs().after, Rev::Index);

    let index_revs = Revs::new(Rev::Commit(commits[0].hash.clone()), Rev::Index);
    vcs.toggle_stage(&repo_path, &index_revs);
    wait_until_idle(&pool);
    let unstaged_files = eval_promise(&pool, move |r| vcs.list_files(RevisionRange::Worktree, r))
        .unwrap()
        .unwrap();
    assert_eq!(unstaged_files.len(), 1);
    assert_eq!(unstaged_files[0].revs().after, Rev::Worktree);
}

#[test]
fn real_vcs_service_preloads_refs_and_coalesces_debounced_search_queries() {
    let dir = std::env::temp_dir().join(format!(
        "codediff-vcs-search-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("create tempdir");
    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let repo = TempRepo(dir);
    let root = repo.0.as_path();

    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Search Author")
            .env("GIT_AUTHOR_EMAIL", "search@example.com")
            .env("GIT_COMMITTER_NAME", "Search Author")
            .env("GIT_COMMITTER_EMAIL", "search@example.com")
            .status()
            .expect("running git");
        assert!(status.success(), "git {args:?} failed");
    };

    git(&["init", "-b", "main", "--quiet"]);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial tagged commit", "--quiet"]);
    git(&["tag", "v0.1.0"]);

    git(&["checkout", "-qb", "side/branch"]);
    fs::write(root.join("b.txt"), "side\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "unique-side-needle", "--quiet"]);

    git(&["checkout", "-q", "main"]);
    fs::write(root.join("a.txt"), "two\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "main head commit", "--quiet"]);

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(root).unwrap(),
    ));
    vcs.prefetch_commits();
    wait_until_idle(&pool);

    #[component]
    fn RefsHost(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        out: Rc<RefCell<Rc<Vec<vcs::Commit>>>>,
    ) -> Node {
        *out.borrow_mut() = VcsService::use_refs(scope, Some(vcs), None);
        rsx! { Column {} }
    }
    let refs_out = Rc::new(RefCell::new(Rc::new(Vec::new())));
    let mut refs_h = Harness::new::<RefsHost>(
        RefsHostProps {
            vcs: Rc::clone(&vcs),
            out: Rc::clone(&refs_out),
        },
        1,
        1,
    );
    refs_h.force_draw();
    assert_eq!(
        refs_out.borrow().len(),
        3,
        "expected prefetched refs cache hit on Frame 0"
    );

    #[component]
    fn SearchHost(
        scope: &mut Scope,
        query: String,
        search: Rc<CommitSearchService>,
        out: Rc<RefCell<Vec<vcs::Commit>>>,
    ) -> Node {
        let state = CommitSearchService::use_search(scope, Some(search), None, None, query);
        if !state.searching {
            *out.borrow_mut() = (*state.commits).clone();
        }
        rsx! { Column {} }
    }

    let search = Rc::new(vcs.commit_search());
    let t0 = Instant::now();
    let out = Rc::new(RefCell::new(Vec::new()));
    let mut search_h = Harness::new::<SearchHost>(
        SearchHostProps {
            query: "u".to_owned(),
            search: Rc::clone(&search),
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    search_h.force_draw();
    search_h.set_props::<SearchHost>(SearchHostProps {
        query: "un".to_owned(),
        search: Rc::clone(&search),
        out: Rc::clone(&out),
    });
    search_h.force_draw();
    search_h.set_props::<SearchHost>(SearchHostProps {
        query: "unique-side".to_owned(),
        search: Rc::clone(&search),
        out: Rc::clone(&out),
    });
    wait_harness(&pool, &mut search_h);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "superseded search tasks skipped cleanly without leaking workers"
    );

    let matched = out.borrow().clone();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].subject, "unique-side-needle");
    assert_eq!(matched[0].branches, vec!["side/branch"]);
}

#[test]
fn commit_search_service_uses_a_single_preemptive_worker_slot_without_starving_work_pool() {
    let pool = WorkPool::new();
    let active_workers = Arc::new(AtomicUsize::new(0));
    let max_active_workers = Arc::new(AtomicUsize::new(0));
    let executed_queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let cancelled_queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let (first_started_tx, first_started_rx) = mpsc::channel::<()>();
    let (release_first_tx, release_first_rx) = mpsc::channel::<()>();
    let first_started_tx = Mutex::new(Some(first_started_tx));
    let release_first_rx = Mutex::new(Some(release_first_rx));

    let active_for_run = Arc::clone(&active_workers);
    let max_for_run = Arc::clone(&max_active_workers);
    let executed_for_run = Arc::clone(&executed_queries);
    let cancelled_for_run = Arc::clone(&cancelled_queries);

    let search = Rc::new(CommitSearchService::fake_stream(
        pool.clone(),
        move |query, _limit, cancel, on_batch| {
            let active = active_for_run.fetch_add(1, Ordering::SeqCst) + 1;
            max_for_run.fetch_max(active, Ordering::SeqCst);
            executed_for_run.lock().unwrap().push(query.to_owned());

            if let Some(rx) = release_first_rx.lock().unwrap().take() {
                if let Some(tx) = first_started_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = rx.recv();
            }

            if cancel.is_cancelled() {
                cancelled_for_run.lock().unwrap().push(query.to_owned());
            } else {
                on_batch(vec![test_vcs_commit("feed123", None, query)]);
            }

            active_for_run.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        },
    ));

    #[component]
    fn PreemptHost(
        scope: &mut Scope,
        query: String,
        search: Rc<CommitSearchService>,
        seen: Rc<RefCell<(Vec<String>, bool)>>,
    ) -> Node {
        let state = CommitSearchService::use_search(scope, Some(search), None, None, query);
        *seen.borrow_mut() = (
            state.commits.iter().map(|c| c.subject.clone()).collect(),
            state.searching,
        );
        rsx! { Column {} }
    }

    let seen = Rc::new(RefCell::new((Vec::new(), false)));
    let mut h = Harness::new::<PreemptHost>(
        PreemptHostProps {
            query: "q01".to_owned(),
            search: Rc::clone(&search),
            seen: Rc::clone(&seen),
        },
        1,
        1,
    );
    h.force_draw();
    first_started_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    // Queue q02..q10 rapidly while q01 is still blocked inside the single search slot.
    for idx in 2..=10 {
        h.set_props::<PreemptHost>(PreemptHostProps {
            query: format!("q{idx:02}"),
            search: Rc::clone(&search),
            seen: Rc::clone(&seen),
        });
        h.force_draw();
    }

    // While search slot is blocked on q01, the remaining 3 WorkPool threads must still run VcsService immediately!
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(vec![file("src/unblocked.rs")]),
        |_, _| Ok(Vec::new()),
    ));
    let (done_tx, done_rx) = mpsc::channel();
    let vcs_for_effect = Rc::clone(&vcs);
    let mut probe_h = mount_effect(move || {
        let (resolver, reply) = promise();
        reply.then(move |res: Result<Vec<File>, String>| {
            let _ = done_tx.send(res);
        });
        vcs_for_effect.list_files(RevisionRange::Worktree, resolver);
    });
    // Wait on the pool delivery via normal harness pumping without releasing q01!
    let deadline = Instant::now() + Duration::from_secs(5);
    let listed = loop {
        probe_h.force_draw();
        if let Ok(res) = done_rx.try_recv() {
            break res;
        }
        assert!(
            Instant::now() < deadline,
            "VcsService starved while CommitSearchService was blocked"
        );
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(listed, Ok(vec![file("src/unblocked.rs")]));

    // Unblock q01 and wait for the single search slot to finish q10.
    release_first_tx.send(()).unwrap();
    wait_harness(&pool, &mut h);

    assert_eq!(max_active_workers.load(Ordering::SeqCst), 1);
    assert_eq!(*executed_queries.lock().unwrap(), vec!["q01", "q10"]);
    assert_eq!(*cancelled_queries.lock().unwrap(), vec!["q01"]);
    assert_eq!(*seen.borrow(), (vec!["q10".to_owned()], false));
    let _ = SearchUpdate::Finished { next_cursor: None };
}

#[test]
fn shared_work_pool_runs_four_workers_in_parallel_and_drains_normal_queue_before_background() {
    let pool = WorkPool::new();
    let entered = Arc::new(Barrier::new(5));
    let (release_one_tx, release_one_rx) = mpsc::channel::<()>();
    let mut release_one_rx = Some(release_one_rx);
    let (release_rest_tx, release_rest_rx) = mpsc::channel::<()>();
    let release_rest_rx = Arc::new(Mutex::new(release_rest_rx));

    let mut blockers = Vec::new();
    for _ in 0..4 {
        let e = Arc::clone(&entered);
        let one = release_one_rx.take();
        let rest = Arc::clone(&release_rest_rx);
        blockers.push(Rc::new(VcsService::fake(
            pool.clone(),
            move |_| {
                e.wait();
                if let Some(rx) = &one {
                    rx.recv().unwrap();
                } else {
                    let _ = rest.lock().unwrap().recv();
                }
                Ok(Vec::new())
            },
            |_, _| Ok(Vec::new()),
        )));
    }

    let mut occupy_h = occupy_workers(blockers);
    entered.wait();

    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let order_for_files = Arc::clone(&order);
    let order_for_commits = Arc::clone(&order);
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |range| {
            let label = match range {
                RevisionRange::WorkingTree { from: rev, .. } => rev.clone(),
                _ => "worktree".to_owned(),
            };
            order_for_files.lock().unwrap().push(label);
            Ok(Vec::new())
        },
        move |_, _| {
            order_for_commits
                .lock()
                .unwrap()
                .push("bg:prefetch".to_owned());
            Ok(Vec::new())
        },
    ));

    vcs.prefetch_commits();

    let mut normal_h = mount_effect(move || {
        for name in ["normal-1", "normal-2"] {
            let (resolver, reply) = promise();
            reply.then(|_| {});
            vcs.list_files(
                RevisionRange::WorkingTree {
                    from: name.to_owned(),
                    base: RangeBase::Direct,
                },
                resolver,
            );
        }
    });

    release_one_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while order.lock().unwrap().len() < 4 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(release_rest_tx);
    wait_harness(&pool, &mut normal_h);
    wait_harness(&pool, &mut occupy_h);

    let recorded = order.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["normal-1", "normal-2", "bg:prefetch", "bg:prefetch"]
    );
}

#[test]
fn invalidate_commits_discards_stale_in_flight_prefetch_commits() {
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(Some(release_rx));
    let version = Arc::new(AtomicUsize::new(1));
    let version_for_vcs = Arc::clone(&version);
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, _| {
            let v = version_for_vcs.load(Ordering::SeqCst);
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = started_tx.send(());
                let _ = rx.recv();
            }
            Ok(vec![vcs::Commit {
                hash: CommitHash::new(format!("{v:07x}")),
                parents: Vec::new(),
                current: true,
                origin_head: false,
                branches: vec!["main".to_owned()],
                remotes: Vec::new(),
                tags: Vec::new(),
                subject: format!("v{v}"),
                author: "Tester".to_owned(),
                date: "2026-12-02".to_owned(),
                timestamp: 0,
            }])
        },
    ));

    vcs.prefetch_commits();
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    vcs.invalidate_commits();
    let _ = release_tx.send(());
    wait_until_idle(&pool);

    version.store(2, Ordering::SeqCst);
    #[component]
    fn CommitsFrame0Host(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        out: Rc<RefCell<Rc<Vec<vcs::Commit>>>>,
    ) -> Node {
        let (commits, _, _) =
            VcsService::use_commits(scope, Some(vcs), None, vcs::CommitScope::Smart);
        *out.borrow_mut() = commits;
        rsx! { Column {} }
    }
    let commits_out = Rc::new(RefCell::new(Rc::new(Vec::new())));
    let mut commits_h = Harness::new::<CommitsFrame0Host>(
        CommitsFrame0HostProps {
            vcs: Rc::clone(&vcs),
            out: Rc::clone(&commits_out),
        },
        1,
        1,
    );
    commits_h.force_draw();
    assert!(
        commits_out.borrow().is_empty(),
        "stale prefetch_commits from an older epoch must not populate cache"
    );
    let listed = eval_promise(&pool, move |r| {
        vcs.list_commits(vcs::CommitScope::Smart, 0, 10, r)
    })
    .unwrap()
    .unwrap();
    assert_eq!(listed[0].subject, "v2");
}

#[test]
fn rapid_consecutive_toggle_stage_calls_execute_in_strict_submission_order() {
    let dir = std::env::temp_dir().join(format!(
        "codediff-stage-fifo-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(dir.join("src")).expect("create tempdir");
    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let repo = TempRepo(dir);
    let root = repo.0.as_path();

    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .status()
            .expect("running git");
        assert!(status.success(), "git {args:?} failed");
    };

    git(&["init", "-b", "main", "--quiet"]);
    fs::write(root.join("src/a.txt"), "base-a\n").unwrap();
    fs::write(root.join("src/b.txt"), "base-b\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "initial", "--quiet"]);

    fs::write(root.join("src/a.txt"), "dirty-a\n").unwrap();
    fs::write(root.join("src/b.txt"), "dirty-b\n").unwrap();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(
        pool.clone(),
        vcs::Repository::open(root).unwrap(),
    ));
    let base = CommitHash::new("HEAD");
    let worktree_revs = Revs::worktree_against(base.clone());
    let index_revs = Revs::new(Rev::Commit(base), Rev::Index);

    vcs.toggle_stage(&RepoPath::new("src", root), &worktree_revs);
    vcs.toggle_stage(&RepoPath::new("src/a.txt", root), &index_revs);
    vcs.toggle_stage(&RepoPath::new("src/a.txt", root), &worktree_revs);
    vcs.toggle_stage(&RepoPath::new("src/b.txt", root), &index_revs);
    wait_until_idle(&pool);

    let files = eval_promise(&pool, move |r| vcs.list_files(RevisionRange::Worktree, r))
        .unwrap()
        .unwrap();
    let mut pairs: Vec<(&str, Rev)> = files
        .iter()
        .map(|f| (f.path().as_str(), f.revs().after.clone()))
        .collect();
    pairs.sort_by_key(|(p, _)| *p);
    assert_eq!(
        pairs,
        vec![("src/a.txt", Rev::Index), ("src/b.txt", Rev::Worktree)]
    );
}

#[test]
fn stale_in_flight_load_finishing_after_newer_refresh_never_overwrites_newer_diff() {
    let (load_started_tx, load_started_rx) = mpsc::channel::<()>();
    let (release_load_tx, release_load_rx) = mpsc::channel::<()>();
    let release_load_rx = Mutex::new(Some(release_load_rx));
    let pool = WorkPool::new();

    let diff = Rc::new(DiffService::fake(pool.clone(), move |_| {
        let maybe_rx = release_load_rx.lock().unwrap().take();
        if let Some(rx) = maybe_rx {
            load_started_tx.send(()).unwrap();
            rx.recv().unwrap();
            Ok(content("a.rs", "fn main() { let stale = 1; }"))
        } else {
            Ok(content("a.rs", "fn main() { let fresh = 2; }"))
        }
    }));
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let watcher = Rc::new(WatcherService::fake());

    let mut h = Harness::new::<ViewerHarnessHost>(
        ViewerHarnessHostProps {
            file: Rc::new(file("a.rs")),
            diff: Rc::clone(&diff),
            syntax: Rc::clone(&syntax),
            watcher: Rc::clone(&watcher),
        },
        80,
        6,
    );
    h.force_draw();
    load_started_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    watcher.notify(watcher::Refresh {
        worktree: true,
        ..Default::default()
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !h.screen().join("\n").contains("let fresh = 2;") {
        assert!(Instant::now() < deadline, "refresh did not complete");
        h.draw();
        std::thread::sleep(Duration::from_millis(5));
    }

    release_load_tx.send(()).unwrap();
    wait_harness(&pool, &mut h);
    assert!(h.screen().join("\n").contains("let fresh = 2;"));
    assert!(!h.screen().join("\n").contains("let stale = 1;"));
}

#[test]
fn diff_service_caches_diffs_with_syntax_prefix_and_invalidates_only_mutable_revs() {
    let pool = WorkPool::new();
    let reads = Arc::new(AtomicUsize::new(0));
    let reads_in_worker = Arc::clone(&reads);

    let worktree_file = file("src/worktree.rs");
    let staged_file = File::unchanged_path(
        RepoPath::new("src/staged.rs", Path::new("/repo")),
        Revs::new(Rev::Commit(CommitHash::new("base")), Rev::Index),
    );
    let immutable_file = File::unchanged_path(
        RepoPath::new("src/committed.rs", Path::new("/repo")),
        Revs::new(
            Rev::Commit(CommitHash::new("c1")),
            Rev::Commit(CommitHash::new("c2")),
        ),
    );

    let make = |f: &File, rhs: &str| {
        let before = ["fn run() -> usize { 1 }"];
        let after = [rhs];
        let changed = diff::compute(&before, &after, Settings::default()).unwrap();
        DiffContent::Diff(Diff {
            file: f.clone(),
            alignment: diff::align(changed, &before, &after).unwrap(),
        })
    };
    let w_diff = make(&worktree_file, "fn run() -> usize { 2 }");
    let s_diff = make(&staged_file, "fn run() -> usize { 3 }");
    let c_diff = make(&immutable_file, "fn run() -> usize { 4 }");

    let diff = Rc::new(DiffService::fake(pool.clone(), move |requested| {
        reads_in_worker.fetch_add(1, Ordering::SeqCst);
        match requested.path().as_str() {
            "src/worktree.rs" => Ok(w_diff.clone()),
            "src/staged.rs" => Ok(s_diff.clone()),
            "src/committed.rs" => Ok(c_diff.clone()),
            other => Err(format!("unexpected {other}")),
        }
    }));

    let w1 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = worktree_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    let s1 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = staged_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    let c1 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = immutable_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 3);

    // Repeat loads hit cache with identical Arc and zero extra worker reads.
    let w2 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = worktree_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&w1, &w2));
    assert_eq!(reads.load(Ordering::SeqCst), 3);

    // Worktree-only invalidation evicts `worktree.rs`, preserving `staged.rs` and `committed.rs`.
    diff.invalidate(watcher::Refresh {
        worktree: true,
        ..watcher::Refresh::default()
    });
    let _w3 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = worktree_file.clone();
        move |r| d.compute(f, r)
    });
    let s3 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = staged_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    let c3 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        let f = immutable_file.clone();
        move |r| d.compute(f, r)
    })
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&s1, &s3));
    assert!(Arc::ptr_eq(&c1, &c3));
    assert_eq!(reads.load(Ordering::SeqCst), 4);

    // Staging invalidation (`invalidate_mutable`) evicts worktree + index while keeping Commit..Commit.
    diff.invalidate_mutable();
    let _w4 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        move |r| d.compute(worktree_file, r)
    });
    let _s4 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        move |r| d.compute(staged_file, r)
    });
    let c4 = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        move |r| d.compute(immutable_file, r)
    })
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&c1, &c4));
    assert_eq!(reads.load(Ordering::SeqCst), 6);
}

#[test]
fn large_file_populates_viewport_syntax_prefix_synchronously_on_frame_zero() {
    let lines: Vec<String> = (0..1_500)
        .map(|index| format!("pub fn item_{index}(value: usize) -> usize {{ value + {index} }}"))
        .collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let changed = diff::compute(&refs, &refs, Settings::default()).unwrap();
    let big_diff = DiffContent::Diff(Diff {
        file: file("src/large.rs"),
        alignment: diff::align(changed, &refs, &refs).unwrap(),
    });

    let pool = WorkPool::new();
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let diff = Rc::new(DiffService::fake(pool.clone(), move |_| {
        Ok(big_diff.clone())
    }));

    let loaded = eval_promise(&pool, {
        let d = Rc::clone(&diff);
        move |r| d.compute(file("src/large.rs"), r)
    })
    .unwrap()
    .unwrap();

    #[component]
    fn CachedSpansHost(
        scope: &mut Scope,
        syntax: Rc<SyntaxService>,
        content: Arc<DiffContent>,
        out: Rc<RefCell<ui::services::SideSpans>>,
    ) -> Node {
        let spans = SyntaxService::use_spans(scope, Some(syntax), Some(content));
        *out.borrow_mut() = spans;
        rsx! { Column {} }
    }

    let out = Rc::new(RefCell::new(Rc::new([
        Rc::new(Vec::new()),
        Rc::new(Vec::new()),
    ])));
    let mut h = Harness::new::<CachedSpansHost>(
        CachedSpansHostProps {
            syntax: Rc::clone(&syntax),
            content: Arc::clone(&loaded),
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    // Frame 0 (before waiting for background SyntaxService chunks) already has 250 lines!
    h.force_draw();
    {
        let immediate = out.borrow();
        assert_eq!(immediate[0].len(), 250);
        assert_eq!(immediate[1].len(), 250);
        assert!(!immediate[0][0].is_empty());
        assert!(!immediate[1][249].is_empty());
    }

    // After background chunking finishes, all 1,500 lines are highlighted.
    wait_harness(&pool, &mut h);
    let full = out.borrow();
    assert_eq!(full[0].len(), 1_500);
    assert_eq!(full[1].len(), 1_500);
    assert!(!full[1][1_499].is_empty());
}
#[test]
fn vcs_service_caches_file_listings_and_invalidates_mutable_ranges_selectively() {
    let pool = WorkPool::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_in_worker = Arc::clone(&calls);
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |range| {
            calls_in_worker.fetch_add(1, Ordering::SeqCst);
            Ok(match range {
                RevisionRange::Worktree => vec![file("worktree.rs")],
                RevisionRange::Range { .. } => vec![file("between.rs")],
                _ => Vec::new(),
            })
        },
        |_, _| Ok(Vec::new()),
    ));

    #[component]
    fn FilesProbe(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        range: RevisionRange,
        out: Rc<RefCell<Vec<String>>>,
    ) -> Node {
        let (files, _) = VcsService::use_files(scope, Some(vcs), None, range.clone());
        *out.borrow_mut() = files.iter().map(|f| f.path().as_str().to_owned()).collect();
        rsx! { Column {} }
    }

    let between = RevisionRange::Range {
        from: "c1".to_owned(),
        to: "c2".to_owned(),
        base: RangeBase::Direct,
    };
    let out = Rc::new(RefCell::new(Vec::new()));
    let mut h = Harness::new::<FilesProbe>(
        FilesProbeProps {
            vcs: Rc::clone(&vcs),
            range: RevisionRange::Worktree,
            out: Rc::clone(&out),
        },
        1,
        1,
    );
    wait_harness(&pool, &mut h);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(*out.borrow(), vec!["worktree.rs"]);

    h.set_props::<FilesProbe>(FilesProbeProps {
        vcs: Rc::clone(&vcs),
        range: between.clone(),
        out: Rc::clone(&out),
    });
    wait_harness(&pool, &mut h);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(*out.borrow(), vec!["between.rs"]);

    // Revisiting Worktree populates Frame 0 synchronously from cache.
    let out_cached = Rc::new(RefCell::new(Vec::new()));
    let mut h_cached = Harness::new::<FilesProbe>(
        FilesProbeProps {
            vcs: Rc::clone(&vcs),
            range: RevisionRange::Worktree,
            out: Rc::clone(&out_cached),
        },
        1,
        1,
    );
    h_cached.force_draw();
    assert_eq!(*out_cached.borrow(), vec!["worktree.rs"]);
    wait_harness(&pool, &mut h_cached);

    // Worktree refresh invalidates Worktree only, leaving Between cached on Frame 0.
    vcs.invalidate(watcher::Refresh {
        worktree: true,
        ..watcher::Refresh::default()
    });
    let out_between = Rc::new(RefCell::new(Vec::new()));
    let mut h_between = Harness::new::<FilesProbe>(
        FilesProbeProps {
            vcs: Rc::clone(&vcs),
            range: between,
            out: Rc::clone(&out_between),
        },
        1,
        1,
    );
    h_between.force_draw();
    assert_eq!(*out_between.borrow(), vec!["between.rs"]);
    wait_harness(&pool, &mut h_between);

    let calls_before_reload = calls.load(Ordering::SeqCst);
    let out_reloaded = Rc::new(RefCell::new(Vec::new()));
    let mut h_reloaded = Harness::new::<FilesProbe>(
        FilesProbeProps {
            vcs: Rc::clone(&vcs),
            range: RevisionRange::Worktree,
            out: Rc::clone(&out_reloaded),
        },
        1,
        1,
    );
    h_reloaded.force_draw();
    assert!(out_reloaded.borrow().is_empty());
    wait_harness(&pool, &mut h_reloaded);
    assert_eq!(calls.load(Ordering::SeqCst), calls_before_reload + 1);
    assert_eq!(*out_reloaded.borrow(), vec!["worktree.rs"]);
}

fn test_vcs_commit(hash: &str, parent: Option<&str>, subject: &str) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parent.into_iter().map(CommitHash::new).collect(),
        current: false,
        origin_head: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: subject.to_owned(),
        author: "Alice Chen".to_owned(),
        date: "2026-12-03".to_owned(),
        timestamp: 100,
    }
}

#[test]
fn use_commit_detail_caches_in_32_entry_lru_and_preserves_across_worktree_refresh() {
    let pool = WorkPool::new();
    let file_calls = Arc::new(AtomicUsize::new(0));
    let file_calls_worker = Arc::clone(&file_calls);
    let history = vec![
        test_vcs_commit("aaaa1111", None, "root"),
        test_vcs_commit("bbbb2222", Some("aaaa1111"), "second"),
    ];
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |range| {
            file_calls_worker.fetch_add(1, Ordering::SeqCst);
            let path = match range {
                RevisionRange::Range { to, .. } => format!("{to}.rs"),
                _ => "other.rs".to_owned(),
            };
            Ok(vec![file(&path)])
        },
        move |_, _| Ok(history.clone()),
    ));

    type SeenDetail = Arc<Mutex<Option<(Option<String>, Option<String>)>>>;
    let last_seen: SeenDetail = Arc::new(Mutex::new(None));

    #[component]
    fn InspectorProbe(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        hash: Option<CommitHash>,
        out: SeenDetail,
    ) -> Node {
        let (detail, err) = VcsService::use_commit_detail(scope, Some(vcs), None, hash.clone());
        *out.lock().unwrap() = Some((detail.map(|d| d.commit.hash.as_str().to_owned()), err));
        rsx! { Column {} }
    }

    let mut h = Harness::new::<InspectorProbe>(
        InspectorProbeProps {
            vcs: Rc::clone(&vcs),
            hash: Some(CommitHash::new("aaaa1111")),
            out: Arc::clone(&last_seen),
        },
        1,
        1,
    );
    wait_harness(&pool, &mut h);
    assert_eq!(
        *last_seen.lock().unwrap(),
        Some((Some("aaaa1111".to_owned()), None))
    );
    assert_eq!(file_calls.load(Ordering::SeqCst), 1);

    // Worktree-only refresh keeps the cached detail intact.
    vcs.invalidate(watcher::Refresh {
        worktree: true,
        ..watcher::Refresh::default()
    });

    // Switching to bbbb2222 clears stale aaaa1111 immediately on Frame 0 while loading.
    h.set_props::<InspectorProbe>(InspectorProbeProps {
        vcs: Rc::clone(&vcs),
        hash: Some(CommitHash::new("bbbb2222")),
        out: Arc::clone(&last_seen),
    });
    h.force_draw();
    assert_eq!(*last_seen.lock().unwrap(), Some((None, None)));
    wait_harness(&pool, &mut h);
    assert_eq!(
        *last_seen.lock().unwrap(),
        Some((Some("bbbb2222".to_owned()), None))
    );
    assert_eq!(file_calls.load(Ordering::SeqCst), 2);

    // Revisiting aaaa1111 hits the Frame-0 synchronous cache without querying backend.
    h.set_props::<InspectorProbe>(InspectorProbeProps {
        vcs: Rc::clone(&vcs),
        hash: Some(CommitHash::new("aaaa1111")),
        out: Arc::clone(&last_seen),
    });
    h.force_draw();
    assert_eq!(
        *last_seen.lock().unwrap(),
        Some((Some("aaaa1111".to_owned()), None))
    );
    wait_harness(&pool, &mut h);
    assert_eq!(file_calls.load(Ordering::SeqCst), 2);

    // Switching to None returns (None, None) without spawning.
    h.set_props::<InspectorProbe>(InspectorProbeProps {
        vcs: Rc::clone(&vcs),
        hash: None,
        out: Arc::clone(&last_seen),
    });
    h.force_draw();
    assert_eq!(*last_seen.lock().unwrap(), Some((None, None)));
    assert_eq!(file_calls.load(Ordering::SeqCst), 2);

    // Refs refresh invalidates the detail cache and forces a backend reload on revisit.
    vcs.invalidate(watcher::Refresh {
        refs: true,
        ..watcher::Refresh::default()
    });
    let mut h_after_refs = Harness::new::<InspectorProbe>(
        InspectorProbeProps {
            vcs: Rc::clone(&vcs),
            hash: Some(CommitHash::new("aaaa1111")),
            out: Arc::clone(&last_seen),
        },
        1,
        1,
    );
    h_after_refs.force_draw();
    assert_eq!(*last_seen.lock().unwrap(), Some((None, None)));
    wait_harness(&pool, &mut h_after_refs);
    assert_eq!(
        *last_seen.lock().unwrap(),
        Some((Some("aaaa1111".to_owned()), None))
    );
    assert_eq!(file_calls.load(Ordering::SeqCst), 3);
}
