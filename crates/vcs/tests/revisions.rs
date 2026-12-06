//! Integration tests for commit history and commit walk orders.

use std::path::PathBuf;
use std::process::Command;

use file_types::CommitHash;
use vcs::{CommitOrder, CommitScope, RangeBase, Repository, RevisionRange};

/// A temporary git repository removed on drop.
struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("codediff-revs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("creating temp repo dir");
        let repo = Self { dir };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        repo.git(&["config", "user.name", "Alice, Author"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_dated(args, "2026-11-20T12:00:00Z", "2026-11-20T12:00:00Z")
    }

    fn git_dated(&self, args: &[&str], author_date: &str, committer_date: &str) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_AUTHOR_DATE", author_date)
            .env("GIT_COMMITTER_DATE", committer_date)
            .output()
            .expect("running git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.dir.join(path), text).expect("writing file");
    }

    fn open(&self) -> Repository {
        Repository::open(&self.dir).expect("opening repository")
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn unborn_repository_returns_empty_commit_history() {
    let repo = Repo::new("unborn");
    let git = repo.open();
    assert!(
        git.list_commits(CommitOrder::default(), CommitScope::default(), 0, 50)
            .expect("list_commits succeeds on unborn repo")
            .is_empty()
    );

    repo.write("draft.txt", "pending\n");
    assert!(
        git.list_commits(CommitOrder::CommitDate, CommitScope::All, 0, 50)
            .expect("list_commits succeeds with untracked file")
            .is_empty()
    );
}

#[test]
fn list_commits_returns_topological_merge_graph_and_stripped_labels() {
    let repo = Repo::new("merge-graph");
    repo.write("base.txt", "base\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "root commit"]);
    let root_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["tag", "v1.0.0"]);

    repo.git(&["checkout", "-qb", "feat/topic"]);
    repo.write("topic.txt", "topic\n");
    repo.git(&["add", "-A"]);
    repo.git(&[
        "commit",
        "-qm",
        "feat: handle | pipes, commas, and \"quotes\"",
    ]);
    let topic_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["update-ref", "refs/remotes/origin/feat/topic", "HEAD"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/feat/topic",
    ]);

    repo.git(&["checkout", "-q", "main"]);
    repo.write("main.txt", "main\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "main line work"]);
    let main_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    repo.git(&[
        "merge",
        "--no-ff",
        "-qm",
        "merge topic into main",
        "feat/topic",
    ]);
    let merge_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    // Stash helper commits must not pollute commit history.
    repo.write("main.txt", "stash me\n");
    repo.git(&["stash", "push", "-q", "-m", "temp"]);

    let git = repo.open();
    let commits = git
        .list_commits(CommitOrder::Topological, CommitScope::All, 0, 20)
        .expect("listing commits");
    assert_eq!(commits.len(), 4, "stash commits excluded: {commits:?}");

    assert_eq!(commits[0].hash, merge_hash);
    assert_eq!(
        commits[0].parents,
        vec![main_hash.clone(), topic_hash.clone()]
    );
    assert!(commits[0].current);
    assert_eq!(commits[0].branches, vec!["main"]);
    assert!(commits[0].remotes.is_empty());
    assert!(commits[0].tags.is_empty());
    assert_eq!(commits[0].subject, "merge topic into main");
    assert_eq!(commits[0].author, "Alice, Author");
    assert_eq!(commits[0].date, "2026-11-20");

    let topic = commits
        .iter()
        .find(|commit| commit.hash == topic_hash)
        .expect("topic commit present");
    assert!(!topic.current);
    assert_eq!(topic.parents, vec![root_hash.clone()]);
    assert_eq!(
        topic.subject,
        "feat: handle | pipes, commas, and \"quotes\""
    );
    assert_eq!(topic.branches, vec!["feat/topic"]);
    assert_eq!(
        topic.remotes,
        vec!["origin/feat/topic"],
        "origin/HEAD symref is omitted"
    );

    let root_commit = commits.last().expect("root is last in topo order");
    assert_eq!(root_commit.hash, root_hash);
    assert!(root_commit.parents.is_empty());
    assert_eq!(root_commit.tags, vec!["v1.0.0"]);

    // Skip + limit slice history into contiguous pages without overlap.
    let limited = git
        .list_commits(CommitOrder::Topological, CommitScope::All, 0, 2)
        .expect("limited commits");
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[0].hash, merge_hash);
    let second_page = git
        .list_commits(CommitOrder::Topological, CommitScope::All, 2, 2)
        .expect("second page");
    assert_eq!(second_page, commits[2..]);
    assert!(
        git.list_commits(CommitOrder::Topological, CommitScope::All, 0, 0)
            .expect("zero limit")
            .is_empty()
    );
}

#[test]
fn detached_checkout_marks_current_commit_without_inventing_branch() {
    let repo = Repo::new("detached");
    repo.write("a.txt", "one\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "first"]);
    let first_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    repo.git(&["checkout", "-q", "--detach"]);
    repo.write("a.txt", "two\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "detached commit"]);
    let detached_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    let commits = repo
        .open()
        .list_commits(CommitOrder::Topological, CommitScope::Smart, 0, 10)
        .expect("listing commits");
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].hash, detached_hash);
    assert!(commits[0].current);
    assert!(commits[0].branches.is_empty());

    assert_eq!(commits[1].hash, first_hash);
    assert!(!commits[1].current);
    assert_eq!(commits[1].branches, vec!["main"]);
}

#[test]
fn commit_orders_distinguish_topological_commit_date_and_author_date() {
    let repo = Repo::new("orders");

    repo.write("root.txt", "root\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "root"],
        "2026-01-01T00:00:00Z",
        "2026-01-01T00:00:00Z",
    );

    repo.git(&["checkout", "-qb", "side"]);
    repo.write("side1.txt", "1\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "side-1"],
        "2026-01-02T00:00:00Z",
        "2026-01-02T00:00:00Z",
    );
    repo.write("side2.txt", "2\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "side-2"],
        "2026-01-04T00:00:00Z",
        "2026-01-04T00:00:00Z",
    );

    repo.git(&["checkout", "-q", "main"]);
    repo.write("main1.txt", "1\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "main-1"],
        "2026-01-05T00:00:00Z",
        "2026-01-03T00:00:00Z",
    );
    repo.write("main2.txt", "2\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "main-2"],
        "2026-01-06T00:00:00Z",
        "2026-01-03T00:01:00Z",
    );

    repo.git_dated(
        &["merge", "--no-ff", "-qm", "merge", "side"],
        "2026-01-07T00:00:00Z",
        "2026-01-07T00:00:00Z",
    );

    let git = repo.open();
    let subjects = |order: CommitOrder| -> Vec<String> {
        git.list_commits(order, CommitScope::All, 0, 20)
            .expect("list_commits succeeds")
            .into_iter()
            .map(|c| c.subject)
            .collect()
    };

    let topo = subjects(CommitOrder::Topological);
    let by_commit = subjects(CommitOrder::CommitDate);
    let by_author = subjects(CommitOrder::AuthorDate);

    // CommitDate interleaves side-2 -> main-2 -> main-1 -> side-1 by committer time.
    assert_eq!(
        by_commit,
        vec!["merge", "side-2", "main-2", "main-1", "side-1", "root"]
    );
    // AuthorDate orders main-2 -> main-1 (Jan 6, Jan 5) ahead of side-2 -> side-1 (Jan 4, Jan 2),
    // whereas Topological walks the second parent (side-2 -> side-1) first before main-2 -> main-1!
    assert_eq!(
        topo,
        vec!["merge", "side-2", "side-1", "main-2", "main-1", "root"]
    );
    assert_eq!(
        by_author,
        vec!["merge", "main-2", "main-1", "side-2", "side-1", "root"]
    );
    assert_ne!(topo, by_commit);
    assert_ne!(topo, by_author);
    assert_ne!(by_commit, by_author);
}

#[test]
fn resolve_commits_fetches_named_and_old_revisions_beyond_log_top_with_decorations() {
    let repo = Repo::new("resolve-commits");
    assert!(
        repo.open()
            .resolve_commits(&["HEAD".to_owned(), "missing".to_owned()])
            .expect("unborn repo resolves to empty")
            .is_empty()
    );

    repo.write("file.txt", "0\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "root commit"]);
    let root_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["tag", "-a", "v0.1.0", "-m", "initial release"]);

    for step in 1..=6 {
        repo.write("file.txt", &format!("{step}\n"));
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", &format!("step {step}")]);
        if step == 2 {
            repo.git(&["branch", "release/old"]);
            repo.git(&["update-ref", "refs/remotes/origin/release/old", "HEAD"]);
        }
    }
    let old_branch_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "release/old"]));
    let head_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    let git = repo.open();
    let top_two = git
        .list_commits(CommitOrder::Topological, CommitScope::All, 0, 2)
        .expect("top two");
    assert_eq!(top_two.len(), 2);
    assert!(!top_two.iter().any(|c| c.hash == root_hash));

    let resolved = git
        .resolve_commits(&[
            "v0.1.0".to_owned(),
            "no-such-ref".to_owned(),
            "release/old".to_owned(),
            "HEAD".to_owned(),
            head_hash.as_str().to_owned(),
        ])
        .expect("resolve_commits succeeds");

    assert_eq!(resolved.len(), 3, "deduplicates HEAD and skips unknown ref");
    assert_eq!(resolved[0].hash, root_hash);
    assert!(!resolved[0].current);
    assert_eq!(resolved[0].tags, vec!["v0.1.0"]);
    assert_eq!(resolved[0].subject, "root commit");

    assert_eq!(resolved[1].hash, old_branch_hash);
    assert!(!resolved[1].current);
    assert_eq!(resolved[1].branches, vec!["release/old"]);
    assert_eq!(resolved[1].remotes, vec!["origin/release/old"]);

    assert_eq!(resolved[2].hash, head_hash);
    assert!(resolved[2].current);
    assert_eq!(resolved[2].branches, vec!["main"]);
}

#[test]
fn smart_scope_walks_head_upstream_and_trunks_while_all_scope_includes_other_branches_and_tags() {
    let repo = Repo::new("smart-vs-all");

    repo.write("base.txt", "base\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "root"],
        "2026-02-01T00:00:00Z",
        "2026-02-01T00:00:00Z",
    );
    repo.git(&["tag", "v0.1.0"]);

    // Unmerged stale remote/local branch and unmerged tag commit outside Smart scope.
    repo.git(&["checkout", "-qb", "stale/experiment"]);
    repo.write("stale.txt", "stale\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "stale experiment"],
        "2026-02-05T00:00:00Z",
        "2026-02-05T00:00:00Z",
    );
    repo.git(&["update-ref", "refs/remotes/origin/stale/experiment", "HEAD"]);
    repo.git(&["tag", "-a", "archive-tag", "-m", "archived"]);

    // Advance origin/main ahead of local main.
    repo.git(&["checkout", "-q", "main"]);
    repo.write("trunk.txt", "trunk\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "origin main ahead"],
        "2026-02-03T00:00:00Z",
        "2026-02-03T00:00:00Z",
    );
    let origin_main_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);

    // Current feature branch with an upstream tracking ref ahead of HEAD.
    repo.git(&["checkout", "-qb", "feat/current"]);
    repo.write("feat.txt", "v1\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "feature local head"],
        "2026-02-02T00:00:00Z",
        "2026-02-02T00:00:00Z",
    );
    let head_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    repo.write("feat.txt", "v2\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "feature upstream ahead"],
        "2026-02-04T00:00:00Z",
        "2026-02-04T00:00:00Z",
    );
    let upstream_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["update-ref", "refs/remotes/origin/feat/current", "HEAD"]);
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repo.git(&["config", "branch.feat/current.remote", "."]);
    repo.git(&[
        "config",
        "branch.feat/current.merge",
        "refs/remotes/origin/feat/current",
    ]);

    let git = repo.open();
    let smart = git
        .list_commits(CommitOrder::Topological, CommitScope::Smart, 0, 20)
        .expect("smart commits");
    let all = git
        .list_commits(CommitOrder::Topological, CommitScope::All, 0, 20)
        .expect("all commits");

    let smart_subjects: Vec<&str> = smart.iter().map(|c| c.subject.as_str()).collect();
    assert!(
        smart_subjects.contains(&"feature local head"),
        "{smart_subjects:?}"
    );
    assert!(
        smart_subjects.contains(&"feature upstream ahead"),
        "{smart_subjects:?}"
    );
    assert!(
        smart_subjects.contains(&"origin main ahead"),
        "{smart_subjects:?}"
    );
    assert!(smart_subjects.contains(&"root"), "{smart_subjects:?}");
    assert!(
        !smart_subjects.contains(&"stale experiment"),
        "Smart scope must exclude unrelated stale branches: {smart_subjects:?}"
    );

    // Decorations stay intact on reachable commits in Smart scope.
    let smart_head = smart.iter().find(|c| c.hash == head_hash).unwrap();
    assert!(smart_head.current);
    assert_eq!(smart_head.branches, vec!["feat/current"]);
    let smart_upstream = smart.iter().find(|c| c.hash == upstream_hash).unwrap();
    assert_eq!(smart_upstream.remotes, vec!["origin/feat/current"]);
    let smart_origin_main = smart.iter().find(|c| c.hash == origin_main_hash).unwrap();
    assert_eq!(smart_origin_main.remotes, vec!["origin/main"]);
    let smart_root = smart.iter().find(|c| c.subject == "root").unwrap();
    assert_eq!(smart_root.tags, vec!["v0.1.0"]);
    assert_eq!(smart_root.branches, vec!["main"]);

    let all_subjects: Vec<&str> = all.iter().map(|c| c.subject.as_str()).collect();
    assert!(
        all_subjects.contains(&"stale experiment"),
        "All scope must include every branch/tag: {all_subjects:?}"
    );
}

#[test]
fn smart_scope_falls_back_to_all_refs_when_head_is_unborn_and_no_default_trunk_exists() {
    let repo = Repo::new("smart-fallback");
    repo.write("topic.txt", "topic\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "topic commit"]);
    repo.git(&["branch", "-m", "main", "topic-only"]);
    // Point HEAD to an unborn orphan branch while `topic-only` holds the sole commit.
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/unborn-work"]);

    let git = repo.open();
    let smart = git
        .list_commits(CommitOrder::Topological, CommitScope::Smart, 0, 20)
        .expect("smart fallback succeeds");
    assert_eq!(smart.len(), 1);
    assert_eq!(smart[0].subject, "topic commit");
    assert_eq!(smart[0].branches, vec!["topic-only"]);
}

#[test]
fn list_refs_sorts_by_peeled_committer_date_skips_origin_head_and_coalesces_same_commit_decorations()
 {
    let repo = Repo::new("list-refs");
    assert!(repo.open().list_refs().expect("unborn refs").is_empty());

    repo.write("a.txt", "root\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "ancient release"],
        "2020-05-01T00:00:00Z",
        "2020-05-01T00:00:00Z",
    );
    let ancient_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    // Annotated tag created in 2027 pointing at a 2020 commit must sort after 2026 commits!
    repo.git_dated(
        &["tag", "-a", "v0.1.0", "-m", "annotated release"],
        "2027-01-01T00:00:00Z",
        "2027-01-01T00:00:00Z",
    );

    repo.git(&["checkout", "-qb", "archive/side"]);
    repo.write("side.txt", "side\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "archived side work"],
        "2024-06-01T00:00:00Z",
        "2024-06-01T00:00:00Z",
    );
    let side_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["update-ref", "refs/remotes/origin/archive/side", "HEAD"]);

    repo.git(&["checkout", "-q", "main"]);
    repo.write("a.txt", "latest\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "latest main commit"],
        "2026-09-10T00:00:00Z",
        "2026-09-10T00:00:00Z",
    );
    let head_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    repo.git(&["tag", "v2.0.0"]);

    let refs = repo.open().list_refs().expect("list_refs succeeds");
    assert_eq!(
        refs.len(),
        3,
        "coalesced into 3 ref-bearing commits: {refs:?}"
    );

    assert_eq!(refs[0].hash, head_hash);
    assert!(refs[0].current);
    assert_eq!(refs[0].branches, vec!["main"]);
    assert_eq!(refs[0].remotes, vec!["origin/main"]);
    assert_eq!(refs[0].tags, vec!["v2.0.0"]);
    assert_eq!(refs[0].subject, "latest main commit");

    assert_eq!(refs[1].hash, side_hash);
    assert!(!refs[1].current);
    assert_eq!(refs[1].branches, vec!["archive/side"]);
    assert_eq!(refs[1].remotes, vec!["origin/archive/side"]);

    assert_eq!(refs[2].hash, ancient_hash);
    assert_eq!(refs[2].tags, vec!["v0.1.0"]);
    assert_eq!(refs[2].subject, "ancient release");
    assert_eq!(refs[2].date, "2020-05-01");
}

#[test]
fn search_commits_matches_subject_author_and_hash_prefix_across_all_branches_and_tags() {
    let repo = Repo::new("search-commits");
    assert!(
        repo.open()
            .search_commits("anything", 50)
            .expect("unborn search")
            .is_empty()
    );

    repo.write("file.txt", "0\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "bootstrap needle-subject foundation"],
        "2023-01-01T00:00:00Z",
        "2023-01-01T00:00:00Z",
    );
    let root_full = repo.git(&["rev-parse", "HEAD"]);
    let root_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["tag", "v0.0.1"]);

    // Commit on an unmerged side branch authored by a distinct contributor (outside Smart scope).
    repo.git(&["checkout", "-qb", "side/experiment"]);
    repo.write("exp.txt", "exp\n");
    let out = Command::new("git")
        .args(["add", "-A"])
        .current_dir(&repo.dir)
        .status()
        .unwrap();
    assert!(out.success());
    let out = Command::new("git")
        .args(["commit", "-qm", "experimental cache allocator"])
        .current_dir(&repo.dir)
        .env("GIT_AUTHOR_NAME", "Grace Hopper")
        .env("GIT_AUTHOR_EMAIL", "grace@example.com")
        .env("GIT_AUTHOR_DATE", "2025-04-01T00:00:00Z")
        .env("GIT_COMMITTER_NAME", "Grace Hopper")
        .env("GIT_COMMITTER_EMAIL", "grace@example.com")
        .env("GIT_COMMITTER_DATE", "2025-04-01T00:00:00Z")
        .status()
        .unwrap();
    assert!(out.success());
    let grace_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    repo.git(&["checkout", "-q", "main"]);
    repo.write("file.txt", "1\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "latest main work"],
        "2026-10-01T00:00:00Z",
        "2026-10-01T00:00:00Z",
    );

    let git = repo.open();
    assert!(git.search_commits("   ", 200).unwrap().is_empty());
    assert!(git.search_commits("needle", 0).unwrap().is_empty());

    // 1. Subject substring match (case-insensitive, fixed-string).
    let by_subject = git.search_commits("NEEDLE-SUBJECT", 200).unwrap();
    assert_eq!(by_subject.len(), 1);
    assert_eq!(by_subject[0].hash, root_short);
    assert_eq!(by_subject[0].tags, vec!["v0.0.1"]);

    // 2. Author substring match on an unmerged side branch outside Smart scope!
    let by_author = git.search_commits("hopper", 200).unwrap();
    assert_eq!(by_author.len(), 1);
    assert_eq!(by_author[0].hash, grace_short);
    assert_eq!(by_author[0].branches, vec!["side/experiment"]);
    assert_eq!(by_author[0].author, "Grace Hopper");

    // 3. Short & longer hex hash prefix lookup prepends exact commit cleanly without duplicates.
    let prefix_6 = &root_full[..6];
    let by_short_prefix = git.search_commits(prefix_6, 200).unwrap();
    assert_eq!(by_short_prefix[0].hash, root_short);
    assert_eq!(
        by_short_prefix
            .iter()
            .filter(|c| c.hash == root_short)
            .count(),
        1
    );

    let prefix_16 = &root_full[..16];
    let by_long_prefix = git.search_commits(prefix_16, 200).unwrap();
    assert_eq!(by_long_prefix[0].hash, root_short);
}

#[test]
fn resolve_single_head_fast_path_handles_branch_detached_tag_and_linked_worktree() {
    let repo = Repo::new("resolve-single-head");
    assert!(
        repo.open()
            .resolve_commits(&["HEAD".to_owned()])
            .expect("unborn single HEAD resolves empty")
            .is_empty()
    );

    repo.write(
        "a.txt", "1
",
    );
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "initial tagged"]);
    let first_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["tag", "v1.2.3"]);

    // Checked-out branch fast path resolves current branch without full ref walk.
    let on_main = repo
        .open()
        .resolve_commits(&["HEAD".to_owned()])
        .expect("resolve HEAD on branch");
    assert_eq!(on_main.len(), 1);
    assert_eq!(on_main[0].hash, first_hash);
    assert!(on_main[0].current);
    assert_eq!(on_main[0].branches, vec!["main"]);

    // Detached HEAD on a distinct tagged commit falls back to full decoration so tag label survives.
    repo.git(&["checkout", "-q", "--detach"]);
    repo.write(
        "a.txt", "2
",
    );
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "detached tagged commit"]);
    let detached_hash = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    repo.git(&["tag", "v2.0.0-detached"]);
    let detached = repo
        .open()
        .resolve_commits(&["HEAD".to_owned()])
        .expect("resolve detached HEAD");
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].hash, detached_hash);
    assert!(detached[0].current);
    assert!(detached[0].branches.is_empty());
    assert_eq!(detached[0].tags, vec!["v2.0.0-detached"]);

    // Linked git worktree has its own `control_dir/HEAD` on a distinct branch.
    let wt_dir =
        std::env::temp_dir().join(format!("codediff-revs-linked-wt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&wt_dir);
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "feat/worktree-branch",
        wt_dir.to_str().unwrap(),
        "HEAD",
    ]);
    let wt_resolved = Repository::open(&wt_dir)
        .expect("open linked worktree")
        .resolve_commits(&["HEAD".to_owned()])
        .expect("resolve HEAD in linked worktree");
    let _ = std::fs::remove_dir_all(&wt_dir);
    assert_eq!(wt_resolved.len(), 1);
    assert!(wt_resolved[0].current);
    assert_eq!(wt_resolved[0].branches, vec!["feat/worktree-branch"]);
}

#[test]
fn smart_scope_includes_non_main_default_branch_via_origin_head() {
    let repo = Repo::new("smart-origin-head-dev");
    repo.write("base.txt", "base\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "dev base"],
        "2026-02-01T00:00:00Z",
        "2026-02-01T00:00:00Z",
    );
    repo.git(&["branch", "-M", "dev"]);

    // Unmerged unrelated sibling branch must be excluded by Smart scope, while a parallel
    // promotion branch (`main`/`origin/main`) is still included alongside `origin/HEAD` (`dev`).
    repo.git(&["checkout", "-qb", "other/unrelated"]);
    repo.write("other.txt", "other\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "unrelated sibling"],
        "2026-02-02T00:00:00Z",
        "2026-02-02T00:00:00Z",
    );

    repo.git(&["checkout", "-qb", "main", "dev"]);
    repo.write("main.txt", "diverged\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "diverged legacy main"],
        "2026-02-02T12:00:00Z",
        "2026-02-02T12:00:00Z",
    );
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);

    // Side topic branch checked out from `dev`.
    repo.git(&["checkout", "-qb", "feat/topic", "dev"]);
    repo.write("topic.txt", "topic\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "feat topic work"],
        "2026-02-03T00:00:00Z",
        "2026-02-03T00:00:00Z",
    );

    // Advance `origin/dev` (and `dev`) ahead of the topic branch base, and set `origin/HEAD -> origin/dev`.
    repo.git(&["checkout", "-q", "dev"]);
    repo.write("dev.txt", "dev ahead\n");
    repo.git(&["add", "-A"]);
    repo.git_dated(
        &["commit", "-qm", "origin dev ahead"],
        "2026-02-04T00:00:00Z",
        "2026-02-04T00:00:00Z",
    );
    repo.git(&["update-ref", "refs/remotes/origin/dev", "HEAD"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/dev",
    ]);

    // Check out the topic branch so HEAD is NOT on `dev`.
    repo.git(&["checkout", "-q", "feat/topic"]);

    let git = repo.open();
    let smart = git
        .list_commits(CommitOrder::Topological, CommitScope::Smart, 0, 20)
        .expect("smart commits");

    let subjects: Vec<&str> = smart.iter().map(|c| c.subject.as_str()).collect();
    assert!(subjects.contains(&"feat topic work"), "{subjects:?}");
    assert!(subjects.contains(&"origin dev ahead"), "{subjects:?}");
    assert!(subjects.contains(&"dev base"), "{subjects:?}");
    assert!(
        !subjects.contains(&"unrelated sibling"),
        "Smart scope must exclude unrelated sibling branches: {subjects:?}"
    );
    assert!(
        subjects.contains(&"diverged legacy main"),
        "Smart scope must keep main/origin/main alongside origin/HEAD: {subjects:?}"
    );

    let dev_commit = smart
        .iter()
        .find(|c| c.subject == "origin dev ahead")
        .unwrap();
    assert!(dev_commit.origin_head);
    assert_eq!(dev_commit.remotes, vec!["origin/dev"]);
    assert_eq!(dev_commit.branches, vec!["dev"]);

    let topic_commit = smart
        .iter()
        .find(|c| c.subject == "feat topic work")
        .unwrap();
    assert!(!topic_commit.origin_head);
    assert!(topic_commit.current);
}

#[test]
fn commit_detail_returns_root_ordinary_merge_and_unknown_revision_errors() {
    use file_types::{ChangeType, Stats};
    use vcs::Error;

    let repo = Repo::new("commit-detail");
    repo.git(&["config", "user.name", "Alice Chen"]);
    repo.git(&["config", "user.email", "alice@acme.dev"]);

    // 1. Root commit (0 parents) with multiline body.
    repo.write("alpha.txt", "line 1\nline 2\n");
    repo.write("remove_me.txt", "gone soon\n");
    repo.git(&["add", "-A"]);
    repo.git(&[
        "commit",
        "-qm",
        "feat: initial import",
        "-m",
        "First paragraph.\n\nSecond paragraph.",
    ]);
    let root_full = repo.git(&["rev-parse", "HEAD"]);
    let root_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    // 2. Branch off root for merge commit later.
    repo.git(&["checkout", "-qb", "feat/topic-branch"]);
    repo.write("topic.txt", "topic line\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "feat: topic work"]);
    let topic_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    // 3. Back on main: ordinary 1-parent commit with modify, rename, delete, and tag.
    repo.git(&["checkout", "-q", "main"]);
    repo.write("alpha.txt", "line 1\nline 2\nline 3\n");
    repo.git(&["mv", "alpha.txt", "beta.txt"]);
    repo.git(&["rm", "-q", "remove_me.txt"]);
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "refactor: rename and trim"]);
    repo.git(&["tag", "v0.1.0"]);
    let main_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));

    let git = repo.open();

    // Verify root commit detail.
    let root_detail = git.commit_detail(&root_short).expect("root commit detail");
    assert_eq!(root_detail.full_hash.as_str(), root_full);
    assert_eq!(root_detail.full_hash.as_str().len(), 40);
    assert!(root_detail.commit.parents.is_empty());
    assert_eq!(root_detail.commit.author, "Alice Chen");
    assert_eq!(root_detail.author_email, "alice@acme.dev");
    assert_eq!(root_detail.commit.subject, "feat: initial import");
    assert_eq!(root_detail.body, "First paragraph.\n\nSecond paragraph.");
    assert_eq!(root_detail.files.len(), 2);
    let alpha = root_detail
        .files
        .iter()
        .find(|f| f.path().as_str() == "alpha.txt")
        .expect("alpha.txt in root commit");
    assert_eq!(alpha.get_change_type(), ChangeType::Added);
    assert_eq!(alpha.get_stats(), Some(Stats::new(2, 0)));

    // Verify ordinary 1-parent commit detail (with rename, delete, HEAD -> main, tag).
    let ordinary = git
        .commit_detail(&main_short)
        .expect("ordinary commit detail");
    assert_eq!(ordinary.commit.parents, vec![root_short.clone()]);
    assert!(ordinary.commit.current);
    assert_eq!(ordinary.commit.branches, vec!["main"]);
    assert_eq!(ordinary.commit.tags, vec!["v0.1.0"]);
    assert!(ordinary.body.is_empty());
    let renamed = ordinary
        .files
        .iter()
        .find(|f| f.path().as_str() == "beta.txt")
        .expect("beta.txt renamed");
    assert_eq!(renamed.get_change_type(), ChangeType::Moved);
    assert_eq!(renamed.get_stats(), Some(Stats::new(1, 0)));
    let deleted = ordinary
        .files
        .iter()
        .find(|f| f.path().as_str() == "remove_me.txt")
        .expect("remove_me.txt deleted");
    assert_eq!(deleted.get_change_type(), ChangeType::Deleted);
    assert_eq!(deleted.get_stats(), Some(Stats::new(0, 1)));

    // 4. Merge commit (2 parents): first-parent diff includes topic.txt.
    repo.git(&[
        "merge",
        "--no-ff",
        "-qm",
        "merge feat/topic-branch",
        "feat/topic-branch",
    ]);
    let merge_short = CommitHash::new(repo.git(&["rev-parse", "--short", "HEAD"]));
    let merge_detail = git
        .commit_detail(&merge_short)
        .expect("merge commit detail");
    assert_eq!(
        merge_detail.commit.parents,
        vec![main_short.clone(), topic_short]
    );
    assert_eq!(merge_detail.files.len(), 1);
    assert_eq!(merge_detail.files[0].path().as_str(), "topic.txt");
    assert_eq!(merge_detail.files[0].get_change_type(), ChangeType::Added);
    assert_eq!(merge_detail.files[0].get_stats(), Some(Stats::new(1, 0)));

    // 5. Unknown commit hash returns Error::UnknownRevision.
    let err = git
        .commit_detail(&CommitHash::new("deadbeefdeadbeef"))
        .unwrap_err();
    assert!(
        matches!(err, Error::UnknownRevision { .. }),
        "expected UnknownRevision, got {err:?}"
    );
}

#[test]
fn revision_range_commit_handles_normal_and_root_commits() {
    use file_types::ChangeType;

    let repo = Repo::new("commit-range");
    repo.write("root.txt", "root\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "root commit"]);
    let root_hash = repo.git(&["rev-parse", "--short", "HEAD"]);

    repo.write("second.txt", "second\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "second commit"]);
    let second_hash = repo.git(&["rev-parse", "--short", "HEAD"]);

    let git = repo.open();

    let root_files = git
        .get_changed_files(&RevisionRange::Commit(root_hash), &[])
        .expect("root commit diff");
    assert_eq!(root_files.len(), 1);
    assert_eq!(root_files[0].path().as_str(), "root.txt");
    assert_eq!(root_files[0].get_change_type(), ChangeType::Added);

    let second_files = git
        .get_changed_files(&RevisionRange::Commit(second_hash), &[])
        .expect("second commit diff");
    assert_eq!(second_files.len(), 1);
    assert_eq!(second_files[0].path().as_str(), "second.txt");
    assert_eq!(second_files[0].get_change_type(), ChangeType::Added);
}

#[test]
fn revision_range_working_tree_merge_base_excludes_trunk_commits() {
    let repo = Repo::new("working-tree-merge-base");
    repo.write("base.txt", "base\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "base"]);

    repo.git(&["checkout", "-qb", "feat/topic"]);
    repo.write("feat_committed.txt", "committed\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "feat work"]);

    repo.git(&["checkout", "-q", "main"]);
    repo.write("main_only.txt", "main\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "main advanced"]);

    repo.git(&["checkout", "-q", "feat/topic"]);
    repo.write("feat_uncommitted.txt", "dirty\n");
    repo.git(&["add", "feat_uncommitted.txt"]);

    let git = repo.open();
    let files = git
        .get_changed_files(
            &RevisionRange::WorkingTree {
                from: "main".to_owned(),
                base: RangeBase::MergeBase,
            },
            &[],
        )
        .expect("merge-base working tree diff");
    let paths: Vec<&str> = files.iter().map(|f| f.path().as_str()).collect();
    assert_eq!(paths, vec!["feat_committed.txt", "feat_uncommitted.txt"]);
}

#[test]
fn revision_range_merge_base_on_orphan_branch_returns_clear_error() {
    use vcs::Error;

    let repo = Repo::new("orphan-merge-base");
    repo.write("main.txt", "main\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "main commit"]);

    repo.git(&["checkout", "--orphan", "orphan"]);
    repo.git(&["rm", "-rf", "--quiet", "."]);
    repo.write("orphan.txt", "orphan\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "orphan commit"]);

    let git = repo.open();
    let err = git
        .check_revision_range(&RevisionRange::Range {
            from: "main".to_owned(),
            to: "orphan".to_owned(),
            base: RangeBase::MergeBase,
        })
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        matches!(err, Error::Git { .. }) && msg.contains("no merge base"),
        "expected clear merge-base error, got: {msg}"
    );
}

#[test]
fn revision_range_transitions_cover_revs_swap_toggle_base_to_commit_and_expand_commit() {
    use vcs::Commit;

    let make_commit = |hash: &str, parents: &[&str], current: bool, branches: &[&str]| Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().map(|p| CommitHash::new(*p)).collect(),
        current,
        origin_head: false,
        branches: branches.iter().map(|b| (*b).to_owned()).collect(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: format!("commit {hash}"),
        author: "Alice".to_owned(),
        date: "2026-11-20".to_owned(),
        timestamp: 0,
    };

    let commits = vec![
        make_commit("cccc333", &["bbbb222"], true, &["feat/topic"]),
        make_commit("bbbb222", &["aaaa111"], false, &["main"]),
        make_commit("aaaa111", &[], false, &[]),
    ];

    // revs(): always includes HEAD first and deduplicates identical endpoints.
    assert_eq!(RevisionRange::Worktree.revs(), vec!["HEAD"]);
    assert_eq!(
        RevisionRange::Commit("HEAD".to_owned()).revs(),
        vec!["HEAD"]
    );
    assert_eq!(
        RevisionRange::Staged("main".to_owned()).revs(),
        vec!["HEAD", "main"]
    );
    assert_eq!(
        RevisionRange::Range {
            from: "main".to_owned(),
            to: "main".to_owned(),
            base: RangeBase::Direct,
        }
        .revs(),
        vec!["HEAD", "main"]
    );
    assert_eq!(
        RevisionRange::Range {
            from: "main".to_owned(),
            to: "HEAD".to_owned(),
            base: RangeBase::MergeBase,
        }
        .revs(),
        vec!["HEAD", "main"]
    );

    // swap(): only Range swaps endpoints, preserving RangeBase.
    assert_eq!(RevisionRange::Worktree.swap(), None);
    assert_eq!(RevisionRange::Commit("cccc333".to_owned()).swap(), None);
    assert_eq!(RevisionRange::Staged("main".to_owned()).swap(), None);
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "main".to_owned(),
            base: RangeBase::Direct,
        }
        .swap(),
        None
    );
    assert_eq!(
        RevisionRange::Range {
            from: "main".to_owned(),
            to: "feat/topic".to_owned(),
            base: RangeBase::MergeBase,
        }
        .swap(),
        Some(RevisionRange::Range {
            from: "feat/topic".to_owned(),
            to: "main".to_owned(),
            base: RangeBase::MergeBase,
        })
    );

    // toggle_base(): Range toggles; WorkingTree toggles unless `from` is HEAD; others return None.
    assert_eq!(RevisionRange::Worktree.toggle_base(&commits), None);
    assert_eq!(
        RevisionRange::Commit("cccc333".to_owned()).toggle_base(&commits),
        None
    );
    assert_eq!(
        RevisionRange::Staged("main".to_owned()).toggle_base(&commits),
        None
    );
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "HEAD".to_owned(),
            base: RangeBase::Direct,
        }
        .toggle_base(&commits),
        None
    );
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "feat/topic".to_owned(),
            base: RangeBase::Direct,
        }
        .toggle_base(&commits),
        None,
        "checked-out branch resolves to HEAD so merge-base toggle is disabled"
    );
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "cccc333".to_owned(),
            base: RangeBase::MergeBase,
        }
        .toggle_base(&commits),
        None,
        "HEAD hash resolves to HEAD so merge-base toggle is disabled"
    );
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "main".to_owned(),
            base: RangeBase::Direct,
        }
        .toggle_base(&commits),
        Some(RevisionRange::WorkingTree {
            from: "main".to_owned(),
            base: RangeBase::MergeBase,
        })
    );
    assert_eq!(
        RevisionRange::Range {
            from: "main".to_owned(),
            to: "cccc333".to_owned(),
            base: RangeBase::MergeBase,
        }
        .toggle_base(&commits),
        Some(RevisionRange::Range {
            from: "main".to_owned(),
            to: "cccc333".to_owned(),
            base: RangeBase::Direct,
        })
    );

    // to_commit(): Commit returns None; Range targets `to`; others target HEAD hash (or "HEAD").
    assert_eq!(
        RevisionRange::Commit("cccc333".to_owned()).to_commit(&commits),
        None
    );
    assert_eq!(
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "bbbb222".to_owned(),
            base: RangeBase::Direct,
        }
        .to_commit(&commits),
        Some(RevisionRange::Commit("bbbb222".to_owned()))
    );
    assert_eq!(
        RevisionRange::Worktree.to_commit(&commits),
        Some(RevisionRange::Commit("cccc333".to_owned()))
    );
    assert_eq!(
        RevisionRange::WorkingTree {
            from: "main".to_owned(),
            base: RangeBase::Direct,
        }
        .to_commit(&[]),
        Some(RevisionRange::Commit("HEAD".to_owned()))
    );

    // expand_commit(): non-root expands to Direct parent..commit; root & unknown fall back to Worktree.
    assert_eq!(
        RevisionRange::expand_commit("HEAD", &commits),
        RevisionRange::Range {
            from: "bbbb222".to_owned(),
            to: "cccc333".to_owned(),
            base: RangeBase::Direct,
        }
    );
    assert_eq!(
        RevisionRange::expand_commit("aaaa111", &commits),
        RevisionRange::Worktree
    );
    assert_eq!(
        RevisionRange::expand_commit("unknown", &commits),
        RevisionRange::Worktree
    );
}
