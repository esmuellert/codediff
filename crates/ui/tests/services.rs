//! Unit and integration tests for `WorkPool`, `VcsService`, `DiffService`, and `SyntaxService`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use diff::{Diff, DiffContent, Settings, SingleFile};
use file_types::{ChangeType, CommitHash, DiffVersion, File, RepoPath, Rev, Revs, Stats};
use ui::services::{DiffService, SyntaxService, VcsService, WorkPool};
use vcs::RevisionRange;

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

fn test_pool() -> (WorkPool, Receiver<()>) {
    let (redraw_tx, redraws) = mpsc::channel();
    let pool = WorkPool::new(move || {
        let _ = redraw_tx.send(());
    });
    (pool, redraws)
}

fn diff_and_syntax_services(
    contents: Vec<DiffContent>,
) -> (WorkPool, DiffService, SyntaxService, Receiver<()>) {
    let (pool, redraws) = test_pool();
    let diff = DiffService::fake(pool.clone(), move |file| {
        contents
            .iter()
            .find(|content| content.file() == file)
            .cloned()
            .ok_or_else(|| format!("cannot read {}", file.path()))
    });
    let syntax = SyntaxService::new(pool.clone());
    (pool, diff, syntax, redraws)
}

fn wait_until_idle(pool: &WorkPool, redraws: &Receiver<()>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while pool.is_busy() {
        assert!(Instant::now() < deadline, "service never finished");
        let _ = redraws.recv_timeout(Duration::from_millis(20));
    }
}

#[test]
fn every_open_file_gets_its_own_diff_and_colours() {
    let (pool, diff, syntax, redraws) = diff_and_syntax_services(vec![
        content("a.rs", "fn main() { let value = 2; }"),
        content("b.rs", "fn main() { let other = 3; }"),
    ]);
    let a = diff.compute(file("a.rs"));
    let b = diff.compute(file("b.rs"));
    wait_until_idle(&pool, &redraws);

    let a_content = a.get().unwrap().unwrap();
    let b_content = b.get().unwrap().unwrap();
    let a_spans = syntax.highlight(Arc::clone(&a_content));
    let b_spans = syntax.highlight(Arc::clone(&b_content));
    wait_until_idle(&pool, &redraws);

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
        let spans = spans.lock().unwrap();
        assert!(!spans[DiffVersion::Original as usize][0].is_empty());
        assert!(!spans[DiffVersion::Modified as usize][0].is_empty());
    }
}

#[test]
fn a_file_that_cannot_be_read_reports_why_and_the_next_one_still_loads() {
    let (pool, diff, _syntax, redraws) =
        diff_and_syntax_services(vec![content("good.rs", "fn good() {}")]);
    let bad = diff.compute(file("bad.rs"));
    let good = diff.compute(file("good.rs"));
    wait_until_idle(&pool, &redraws);

    assert_eq!(
        bad.get().unwrap().err().as_deref(),
        Some("cannot read bad.rs")
    );
    assert!(matches!(good.get(), Some(Ok(_))));
}

#[test]
fn a_file_nobody_holds_any_more_is_not_read() {
    let entered = Arc::new(Barrier::new(5));
    let released = Arc::new(Barrier::new(5));
    let reads = Arc::new(Mutex::new(Vec::new()));
    let read_paths = Arc::clone(&reads);
    let (pool, redraws) = test_pool();

    let mut blockers = Vec::new();
    for _ in 0..4 {
        let e = Arc::clone(&entered);
        let r = Arc::clone(&released);
        let vcs = VcsService::fake(
            pool.clone(),
            move |_| {
                e.wait();
                r.wait();
                Ok(Vec::new())
            },
            |_, _| Ok(Vec::new()),
        );
        blockers.push(vcs.list_files(RevisionRange::Worktree));
    }
    entered.wait();

    let diff = DiffService::fake(pool.clone(), move |file| {
        read_paths
            .lock()
            .unwrap()
            .push(file.path().as_str().to_owned());
        Ok(DiffContent::SingleFile(SingleFile {
            file: file.clone(),
            lines: Arc::new(vec!["text".to_owned()]),
        }))
    });

    // All 4 workers are occupied; `b.txt` is queued and dropped before any worker pops it.
    let b = diff.compute(file("b.txt"));
    drop(b);
    let a = diff.compute(file("a.txt"));
    released.wait();
    wait_until_idle(&pool, &redraws);
    drop(blockers);

    assert_eq!(*reads.lock().unwrap(), ["a.txt"]);
    assert!(matches!(a.get(), Some(Ok(_))));
}

#[test]
fn a_listed_repository_reports_its_files_or_why_it_could_not() {
    let (pool, redraws) = test_pool();
    let mut responses = vec![Err("not a repository".to_owned()), Ok(vec![file("a.rs")])];
    let vcs = VcsService::fake(
        pool.clone(),
        move |_| responses.pop().unwrap(),
        |_, _| Ok(Vec::new()),
    );

    let listed = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &redraws);
    assert_eq!(listed.get(), Some(Ok(vec![file("a.rs")])));

    let failed = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &redraws);
    assert_eq!(failed.get(), Some(Err("not a repository".to_owned())));
}

#[test]
fn refreshing_a_file_whose_text_is_the_same_keeps_its_arc_identity() {
    let text = content("a.rs", "fn main() { let value = 2; }");
    let (pool, redraws) = test_pool();
    let diff = DiffService::fake(pool.clone(), move |_| Ok(text.clone()));
    let resource = diff.compute(file("a.rs"));
    wait_until_idle(&pool, &redraws);
    let diff_before = resource.get().unwrap().unwrap();

    diff.refresh(file("a.rs"), &resource);
    wait_until_idle(&pool, &redraws);

    let diff_after = resource.get().unwrap().unwrap();
    assert!(
        Arc::ptr_eq(&diff_before, &diff_after),
        "unchanged text must preserve Arc<DiffContent> pointer identity"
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
    let mut reads = vec![short_text, long_text];
    let (pool, redraws) = test_pool();
    let diff = DiffService::fake(pool.clone(), move |_| Ok(reads.pop().unwrap()));
    let syntax = SyntaxService::new(pool.clone());

    let resource = diff.compute(file("a.rs"));
    wait_until_idle(&pool, &redraws);
    let old_content = resource.get().unwrap().unwrap();
    let old_spans = syntax.highlight(old_content);

    diff.refresh(file("a.rs"), &resource);
    drop(old_spans);
    wait_until_idle(&pool, &redraws);

    let new_content = resource.get().unwrap().unwrap();
    let new_spans = syntax.highlight(Arc::clone(&new_content));
    wait_until_idle(&pool, &redraws);

    assert_eq!(
        new_content
            .alignment()
            .unwrap()
            .line(DiffVersion::Modified, 1),
        Some("fn main() { let value = 3; }")
    );
    let spans = new_spans.lock().unwrap();
    assert_eq!(spans[DiffVersion::Original as usize].len(), 1);
    assert_eq!(spans[DiffVersion::Modified as usize].len(), 1);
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
    let (pool, redraws) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(&fixture.dir).unwrap());
    let files_task = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &redraws);
    let files = files_task.get().unwrap().unwrap();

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
    let diff = DiffService::new(pool.clone(), fixture.dir.clone(), Settings::default());
    let binary_task = diff.compute(binary);
    wait_until_idle(&pool, &redraws);
    assert_eq!(
        binary_task.get().unwrap().err().as_deref(),
        Some("picture.png is binary — there are no lines to review")
    );
}

#[test]
fn a_file_staged_and_edited_again_carries_a_count_per_revision_pair() {
    let fixture = FixtureRepo::new("counts");
    let (pool, redraws) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(&fixture.dir).unwrap());
    let files_task = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &redraws);
    let files = files_task.get().unwrap().unwrap();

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

    let (pool, redraw_rx) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(&dir).unwrap());
    let diff = DiffService::new(pool.clone(), dir.clone(), Settings::default());
    let syntax = SyntaxService::new(pool.clone());

    let files_task = vcs.list_files(RevisionRange::Between(first, second));
    wait_until_idle(&pool, &redraw_rx);
    let files = files_task
        .get()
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
    let diff_task = diff.compute(engine);
    wait_until_idle(&pool, &redraw_rx);

    let content = diff_task
        .get()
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

    let spans_handle = syntax.highlight(content);
    wait_until_idle(&pool, &redraw_rx);
    let spans = spans_handle.lock().unwrap();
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

    let (pool, rx) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(root).unwrap());
    let commits_task = vcs.list_commits(vcs::CommitScope::Smart, 0, 10);
    rx.recv_timeout(Duration::from_secs(5))
        .expect("redraw notification after list_commits");
    wait_until_idle(&pool, &rx);

    let commits = commits_task
        .get()
        .expect("commits populated")
        .expect("commits ok");
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "second commit");
    assert_eq!(commits[1].subject, "first commit");

    let repo_path = RepoPath::new("a.txt", root);
    let worktree_revs = Revs::worktree_against(commits[0].hash.clone());
    vcs.toggle_stage(&repo_path, &worktree_revs);
    wait_until_idle(&pool, &rx);
    let staged_task = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &rx);

    let staged_files = staged_task.get().unwrap().unwrap();
    assert_eq!(staged_files.len(), 1);
    assert_eq!(staged_files[0].revs().after, Rev::Index);

    let index_revs = Revs::new(Rev::Commit(commits[0].hash.clone()), Rev::Index);
    vcs.toggle_stage(&repo_path, &index_revs);
    wait_until_idle(&pool, &rx);
    let unstaged_task = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &rx);

    let unstaged_files = unstaged_task.get().unwrap().unwrap();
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

    let (pool, rx) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(root).unwrap());
    vcs.prefetch_commits();
    wait_until_idle(&pool, &rx);

    let refs_task = vcs.list_refs();
    assert!(refs_task.is_ready(), "expected prefetched refs cache hit");
    let refs = refs_task.get().unwrap().unwrap();
    assert_eq!(refs.len(), 3);

    // Dropping superseded search `Resource` handles skips their `git log` work once the 80ms debounce elapses.
    let t0 = Instant::now();
    let q1 = vcs.search_commits("u".to_owned(), 200);
    drop(q1);
    let q2 = vcs.search_commits("un".to_owned(), 200);
    drop(q2);
    let q3 = vcs.search_commits("unique-side".to_owned(), 200);
    wait_until_idle(&pool, &rx);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "dropped search tasks woke immediately without leaking workers"
    );

    let matched = q3.get().expect("final query completed").unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].subject, "unique-side-needle");
    assert_eq!(matched[0].branches, vec!["side/branch"]);
}

#[test]
fn shared_work_pool_runs_four_workers_in_parallel_and_drains_normal_queue_before_background() {
    let (pool, redraws) = test_pool();
    let entered = Arc::new(Barrier::new(5));
    let (release_one_tx, release_one_rx) = mpsc::channel::<()>();
    let mut release_one_rx = Some(release_one_rx);
    let (release_rest_tx, release_rest_rx) = mpsc::channel::<()>();
    let release_rest_rx = Arc::new(Mutex::new(release_rest_rx));

    let mut held = Vec::new();
    for _ in 0..4 {
        let e = Arc::clone(&entered);
        let one = release_one_rx.take();
        let rest = Arc::clone(&release_rest_rx);
        let blocker = VcsService::fake(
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
        );
        held.push(blocker.list_files(RevisionRange::Worktree));
    }
    entered.wait();

    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let order_for_files = Arc::clone(&order);
    let order_for_commits = Arc::clone(&order);
    let vcs = VcsService::fake(
        pool.clone(),
        move |range| {
            let label = match range {
                RevisionRange::Against(rev) => rev.clone(),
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
    );

    // Queue background prefetch_commits first and normal list_files after while all 4 workers are occupied.
    vcs.prefetch_commits();
    let n1 = vcs.list_files(RevisionRange::Against("normal-1".to_owned()));
    let n2 = vcs.list_files(RevisionRange::Against("normal-2".to_owned()));

    // Free exactly 1 worker so it drains normal tasks strictly ahead of background prefetch tasks.
    release_one_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while order.lock().unwrap().len() < 4 {
        assert!(Instant::now() < deadline);
        let _ = redraws.recv_timeout(Duration::from_millis(10));
    }
    drop(release_rest_tx);
    wait_until_idle(&pool, &redraws);
    drop((n1, n2, held));

    let recorded = order.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec!["normal-1", "normal-2", "bg:prefetch", "bg:prefetch"]
    );
}

#[test]
fn invalidate_commits_discards_stale_in_flight_prefetch_commits() {
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_prefetch_tx, release_prefetch_rx) = mpsc::channel::<()>();
    let (release_fresh_tx, release_fresh_rx) = mpsc::channel::<()>();
    let release_prefetch_rx = Mutex::new(Some(release_prefetch_rx));
    let release_fresh_rx = Mutex::new(Some(release_fresh_rx));
    let version = Arc::new(AtomicUsize::new(1));
    let version_for_vcs = Arc::clone(&version);
    let (pool, redraws) = test_pool();
    let vcs = VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, _| {
            let v = version_for_vcs.load(Ordering::SeqCst);
            if v == 1 {
                if let Some(rx) = release_prefetch_rx.lock().unwrap().take() {
                    let _ = started_tx.send(());
                    let _ = rx.recv();
                }
            } else if let Some(rx) = release_fresh_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
            Ok(vec![vcs::Commit {
                hash: CommitHash::new(format!("{v:07x}")),
                parents: Vec::new(),
                current: true,
                branches: vec!["main".to_owned()],
                remotes: Vec::new(),
                tags: Vec::new(),
                subject: format!("v{v}"),
                author: "Tester".to_owned(),
                date: "2026-12-02".to_owned(),
            }])
        },
    );

    vcs.prefetch_commits();
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    vcs.invalidate_commits();
    let _ = release_prefetch_tx.send(());
    wait_until_idle(&pool, &redraws);

    version.store(2, Ordering::SeqCst);
    let fresh = vcs.list_commits(vcs::CommitScope::Smart, 0, 10);
    assert!(
        !fresh.is_ready(),
        "stale prefetch_commits from an older epoch must not populate cache"
    );
    let _ = release_fresh_tx.send(());
    wait_until_idle(&pool, &redraws);
    let listed = fresh.get().unwrap().unwrap();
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

    let (pool, rx) = test_pool();
    let vcs = VcsService::new(pool.clone(), vcs::Repository::open(root).unwrap());
    let base = CommitHash::new("HEAD");
    let worktree_revs = Revs::worktree_against(base.clone());
    let index_revs = Revs::new(Rev::Commit(base), Rev::Index);

    // Enqueue a rapid 4-step sequence on overlapping paths without waiting in between:
    // 1. stage whole `src` directory -> both a.txt and b.txt staged
    // 2. unstage `src/a.txt` -> only b.txt staged
    // 3. stage `src/a.txt` -> both a.txt and b.txt staged
    // 4. unstage `src/b.txt` -> only a.txt staged!
    // Out-of-order worker execution would leave the wrong final index state.
    vcs.toggle_stage(&RepoPath::new("src", root), &worktree_revs);
    vcs.toggle_stage(&RepoPath::new("src/a.txt", root), &index_revs);
    vcs.toggle_stage(&RepoPath::new("src/a.txt", root), &worktree_revs);
    vcs.toggle_stage(&RepoPath::new("src/b.txt", root), &index_revs);
    wait_until_idle(&pool, &rx);

    let listed = vcs.list_files(RevisionRange::Worktree);
    wait_until_idle(&pool, &rx);
    let files = listed.get().unwrap().unwrap();
    let mut pairs: Vec<(&str, Rev)> = files
        .iter()
        .map(|f| (f.path().as_str(), f.revs().after.clone()))
        .collect();
    pairs.sort_by_key(|(p, _)| *p);
    assert_eq!(
        pairs,
        vec![("src/a.txt", Rev::Index), ("src/b.txt", Rev::Worktree),]
    );
}

#[test]
fn stale_in_flight_load_finishing_after_newer_refresh_never_overwrites_newer_diff() {
    let (load_started_tx, load_started_rx) = mpsc::channel::<()>();
    let (release_load_tx, release_load_rx) = mpsc::channel::<()>();
    let (pool, redraws) = test_pool();

    let slow_initial = DiffService::fake(pool.clone(), move |_| {
        load_started_tx.send(()).unwrap();
        release_load_rx.recv().unwrap();
        Ok(content("a.rs", "fn main() { let stale = 1; }"))
    });
    let fast_refresh = DiffService::fake(pool.clone(), move |_| {
        Ok(content("a.rs", "fn main() { let fresh = 2; }"))
    });

    let resource = slow_initial.compute(file("a.rs"));
    load_started_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    fast_refresh.refresh(file("a.rs"), &resource);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !resource.is_ready() {
        assert!(Instant::now() < deadline, "refresh did not complete");
        let _ = redraws.recv_timeout(Duration::from_millis(10));
    }
    assert_eq!(
        resource
            .get()
            .unwrap()
            .unwrap()
            .alignment()
            .unwrap()
            .line(DiffVersion::Modified, 1),
        Some("fn main() { let fresh = 2; }")
    );

    release_load_tx.send(()).unwrap();
    wait_until_idle(&pool, &redraws);
    assert_eq!(
        resource
            .get()
            .unwrap()
            .unwrap()
            .alignment()
            .unwrap()
            .line(DiffVersion::Modified, 1),
        Some("fn main() { let fresh = 2; }")
    );
}
