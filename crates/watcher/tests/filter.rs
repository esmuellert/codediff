use ignore::gitignore::Gitignore;
use notify::EventKind;
use std::path::PathBuf;
use watcher::filter::{Context, get_refresh};

fn ctx(root: &str) -> Context {
    let repo_root = PathBuf::from(root);
    let worktree_git_dir = repo_root.join(".git");
    let (ignorer, _) = Gitignore::new(repo_root.join(".gitignore"));
    Context {
        repo_root,
        common_git_dir: worktree_git_dir.clone(),
        worktree_git_dir,
        ignorer,
    }
}

/// A linked worktree at /wt, whose main repository is /repo.
fn worktree_ctx() -> Context {
    let repo_root = PathBuf::from("/wt");
    let common_git_dir = PathBuf::from("/repo/.git");
    let (ignorer, _) = Gitignore::new(repo_root.join(".gitignore"));
    Context {
        repo_root,
        worktree_git_dir: common_git_dir.join("worktrees/wt"),
        common_git_dir,
        ignorer,
    }
}

fn ctx_with_ignore(root: &str, patterns: &[&str]) -> Context {
    let repo_root = PathBuf::from(root);
    let worktree_git_dir = repo_root.join(".git");
    let mut builder = ignore::gitignore::GitignoreBuilder::new(&repo_root);
    for p in patterns {
        builder.add_line(None, p).unwrap();
    }
    let ignorer = builder.build().unwrap();
    Context {
        repo_root,
        common_git_dir: worktree_git_dir.clone(),
        worktree_git_dir,
        ignorer,
    }
}

fn event(kind: EventKind, path: &str) -> notify::Event {
    notify::Event {
        kind,
        paths: vec![PathBuf::from(path)],
        attrs: Default::default(),
    }
}

#[test]
fn worktree_file_change_sets_worktree() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Data(
                notify::event::DataChange::Any,
            )),
            "/repo/src/main.rs",
        )],
        &c,
    );
    assert!(r.worktree);
    assert!(!r.index && !r.head && !r.refs);
}

#[test]
fn lock_file_is_ignored() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Create(notify::event::CreateKind::File),
            "/repo/.git/index.lock",
        )],
        &c,
    );
    assert!(r.is_empty());
}

#[test]
fn git_index_sets_index() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/index",
        )],
        &c,
    );
    assert!(r.index);
    assert!(!r.worktree);
}

#[test]
fn git_head_sets_head() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/HEAD",
        )],
        &c,
    );
    assert!(r.head);
}

#[test]
fn git_refs_sets_refs() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/refs/heads/main",
        )],
        &c,
    );
    assert!(r.refs);
}

#[test]
fn packed_refs_sets_refs() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/packed-refs",
        )],
        &c,
    );
    assert!(r.refs);
}

#[test]
fn info_exclude_sets_worktree() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/info/exclude",
        )],
        &c,
    );
    assert!(r.worktree);
}

#[test]
fn git_objects_is_skipped() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Create(notify::event::CreateKind::File),
            "/repo/.git/objects/ab/cdef1234",
        )],
        &c,
    );
    assert!(r.is_empty());
}

#[test]
fn git_logs_is_skipped() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/logs/HEAD",
        )],
        &c,
    );
    assert!(r.is_empty());
}

#[test]
fn git_hooks_is_skipped() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/hooks/pre-commit",
        )],
        &c,
    );
    assert!(r.is_empty());
}

#[test]
fn gitignored_path_is_skipped() {
    let c = ctx_with_ignore("/repo", &["target/"]);
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/target/debug/binary",
        )],
        &c,
    );
    assert!(r.is_empty());
}

#[test]
fn multiple_events_coalesce() {
    let c = ctx("/repo");
    let events = vec![
        event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/src/lib.rs",
        ),
        event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/index",
        ),
    ];
    let r = get_refresh(&events, &c);
    assert!(r.worktree && r.index);
}

#[test]
fn merge_head_sets_index() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Create(notify::event::CreateKind::File),
            "/repo/.git/MERGE_HEAD",
        )],
        &c,
    );
    assert!(r.index);
}

#[test]
fn read_only_access_triggers_nothing() {
    let c = ctx("/repo");
    // Opening a file for reading (IN_OPEN) must not trigger a refresh.
    let r = get_refresh(
        &[event(
            EventKind::Access(notify::event::AccessKind::Open(
                notify::event::AccessMode::Any,
            )),
            "/repo/.git/HEAD",
        )],
        &c,
    );
    assert!(r.is_empty(), "read-only access should not refresh, got {r}");
}

#[test]
fn read_only_access_on_worktree_triggers_nothing() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Access(notify::event::AccessKind::Open(
                notify::event::AccessMode::Any,
            )),
            "/repo/src/main.rs",
        )],
        &c,
    );
    assert!(r.is_empty(), "read-only access should not refresh, got {r}");
}

#[test]
fn access_time_metadata_triggers_nothing() {
    let c = ctx("/repo");
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Metadata(
                notify::event::MetadataKind::AccessTime,
            )),
            "/repo/.git/index",
        )],
        &c,
    );
    assert!(
        r.is_empty(),
        "access-time updates should not refresh, got {r}"
    );
}

// === Linked worktrees ===

#[test]
fn worktree_git_dir_index_sets_index() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/worktrees/wt/index",
        )],
        &c,
    );
    assert!(r.index, "the index belongs to this worktree, got {r}");
    assert!(!r.worktree);
}

#[test]
fn worktree_git_dir_head_sets_head() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/worktrees/wt/HEAD",
        )],
        &c,
    );
    assert!(r.head, "HEAD belongs to this worktree, got {r}");
}

#[test]
fn worktree_shared_refs_sets_refs() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/refs/heads/main",
        )],
        &c,
    );
    assert!(r.refs, "refs live in the shared dir, got {r}");
}

#[test]
fn worktree_shared_packed_refs_sets_refs() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/repo/.git/packed-refs",
        )],
        &c,
    );
    assert!(r.refs, "packed-refs lives in the shared dir, got {r}");
}

#[test]
fn linked_worktree_file_change_sets_worktree() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Modify(notify::event::ModifyKind::Any),
            "/wt/src/main.rs",
        )],
        &c,
    );
    assert!(r.worktree);
    assert!(!r.index && !r.head && !r.refs);
}

#[test]
fn worktree_shared_objects_are_skipped() {
    let c = worktree_ctx();
    let r = get_refresh(
        &[event(
            EventKind::Create(notify::event::CreateKind::File),
            "/repo/.git/objects/ab/cdef1234",
        )],
        &c,
    );
    assert!(r.is_empty());
}
