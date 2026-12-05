use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use crokey::key;
use file_types::{CommitHash, File, RepoPath, Revs, Stats};
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx, use_memo, use_state};
use ratatui::style::Modifier;
use ui::components::{
    App, AppProps, CommitInspector, CommitInspectorProps, Context, InspectedRev, Ui, UiProps,
};
use ui::services::{DiffService, SyntaxService, VcsService, WatcherService, WorkPool};
use ui::{Commit, KeyMap, RevisionRange, Theme};

#[path = "support/fake_services.rs"]
mod fake_services;
use fake_services::wait_pool;

#[component]
fn InspectorHost(
    scope: &mut Scope,
    vcs: Rc<VcsService>,
    watcher: Rc<WatcherService>,
    commit: Commit,
    file_log: Rc<RefCell<Option<Rc<File>>>>,
    dir_log: Rc<RefCell<Option<Rc<ui::components::DirectorySelection>>>>,
) -> Node {
    let base = use_memo(scope, (), Context::default);
    let theme_rc = use_memo(scope, Theme::DARK.name, || Theme::DARK);
    let (selected_file, set_file) = use_state(scope, || None::<Rc<File>>);
    let (selected_dir, set_directory) =
        use_state(scope, || None::<Rc<ui::components::DirectorySelection>>);
    *file_log.borrow_mut() = selected_file;
    *dir_log.borrow_mut() = selected_dir;

    let mut ctx = (*base).clone();
    ctx.theme = theme_rc;
    ctx.set_file = Some(set_file);
    ctx.set_directory = Some(set_directory);
    ctx.vcs = Some(Rc::clone(vcs));
    ctx.watcher = Some(Rc::clone(watcher));

    rsx! {
        Ui {
            value: ctx,
            CommitInspector { selection: Some(InspectedRev::Commit(Box::new(commit.clone()))) }
        }
    }
}

fn make_commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().copied().map(CommitHash::new).collect(),
        current: false,
        origin_head: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: subject.to_owned(),
        author: "Alice Chen".to_owned(),
        date: "2026-12-03".to_owned(),
        timestamp: 0,
    }
}

fn assert_no_bold_cells(h: &mut Harness) {
    let cells = h.cells();
    for y in 0..cells.area.height {
        for x in 0..cells.area.width {
            let cell = &cells[(x, y)];
            assert!(
                !cell.modifier.contains(Modifier::BOLD),
                "unexpected BOLD modifier at ({x}, {y}) in {:?}",
                cell.symbol()
            );
        }
    }
}

#[test]
fn renders_metadata_grid_wrapped_message_and_changes_from_real_repo() {
    let dir = std::env::temp_dir().join(format!("codediff-ci-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src/nested")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_AUTHOR_DATE", "2026-12-03T18:42:00Z")
            .env("GIT_COMMITTER_DATE", "2026-12-03T18:42:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Alice Chen"]);
    git(&["config", "user.email", "alice@acme.dev"]);
    std::fs::write(dir.join("src/nested/lib.rs"), "fn a() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "feat: base"]);
    std::fs::write(dir.join("src/nested/lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-qm",
        "feat: add inspector (#42)",
        "-m",
        "Detailed explanation that wraps cleanly across narrow widths.",
    ]);
    git(&["tag", "v1.0.0"]);

    let repo = vcs::Repository::open(&dir).unwrap();
    let commits = repo
        .list_commits(vcs::CommitOrder::Topological, vcs::CommitScope::All, 0, 10)
        .unwrap();
    let head_commit = commits[0].clone();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(pool.clone(), repo));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit: head_commit.clone(),
            file_log: Rc::clone(&file_log),
            dir_log: Rc::clone(&dir_log),
        },
        44,
        24,
    );
    wait_pool(&pool, &mut h);
    let screen = h.screen().join("\n");
    assert!(screen.contains(" commit "), "missing commit row: {screen}");
    assert!(
        screen.contains(head_commit.hash.as_str()),
        "missing hash: {screen}"
    );
    assert!(screen.contains(" author "), "missing author row: {screen}");
    assert!(screen.contains("Alice Chen"), "missing author: {screen}");
    assert!(
        screen.contains("<alice@acme.dev>"),
        "missing email: {screen}"
    );
    assert!(screen.contains(" parent "), "missing parent row: {screen}");
    assert!(screen.contains(" refs   "), "missing refs row: {screen}");
    assert!(screen.contains("#42"), "missing PR pill: {screen}");
    assert!(screen.contains(" tags   "), "missing tags row: {screen}");
    assert!(screen.contains("v1.0.0"), "missing tag pill: {screen}");
    assert!(
        screen.contains("add inspector"),
        "missing subject: {screen}"
    );
    assert!(
        screen.contains("Detailed explanation"),
        "missing wrapped body: {screen}"
    );
    assert!(
        screen.contains("Changes (1 · +1)"),
        "missing Changes summary: {screen}"
    );
    assert_eq!(
        screen.matches("Changes (").count(),
        1,
        "duplicate Changes heading in: {screen}"
    );
    assert!(screen.contains("lib.rs"), "missing changed file: {screen}");
    assert_no_bold_cells(&mut h);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn root_commit_omits_parent_refs_and_tags_rows() {
    let root = make_commit("aaaa1111", &[], "chore: initial commit");
    let pool = WorkPool::new();
    let root_c = root.clone();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, _| Ok(vec![root_c.clone()]),
    ));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit: root,
            file_log,
            dir_log,
        },
        40,
        16,
    );
    wait_pool(&pool, &mut h);
    let screen = h.screen().join("\n");
    assert!(screen.contains(" commit "));
    assert!(screen.contains(" author "));
    assert!(
        !screen.contains(" parent "),
        "root commit should omit parent"
    );
    assert!(
        !screen.contains(" refs   "),
        "no-ref commit should omit refs"
    );
    assert!(
        !screen.contains(" tags   "),
        "no-tag commit should omit tags"
    );
    assert!(screen.contains("Changes (0)"));
    assert_no_bold_cells(&mut h);
}

#[test]
fn many_tags_collapse_to_single_row_and_expand_with_hanging_indent_and_scroll() {
    let mut commit = make_commit("bbbb2222", &["aaaa1111"], "release: many tags");
    commit.tags = (1..=26).map(|i| format!("v0.1.{i}")).collect();
    let commit_c = commit.clone();
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, _| Ok(vec![commit_c.clone()]),
    ));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit,
            file_log,
            dir_log,
        },
        40,
        14,
    );
    wait_pool(&pool, &mut h);

    let collapsed = h.screen();
    let tags_line_idx = collapsed
        .iter()
        .position(|line| line.contains(" tags   "))
        .expect("tags row present");
    assert!(
        collapsed[tags_line_idx].contains('+'),
        "expected +N overflow capsule on single tags row: {}",
        collapsed[tags_line_idx]
    );
    // Line immediately after tags row should be the divider, not more tags.
    assert!(
        collapsed[tags_line_idx + 1].contains('─'),
        "expected divider right after collapsed tags row, got: {}",
        collapsed[tags_line_idx + 1]
    );

    // Focus CommitInspector via Tab and press `t` to expand tags.
    h.press(key!(Tab));
    h.press(key!(t));
    h.force_draw();
    let expanded = h.screen();
    assert!(
        expanded[tags_line_idx + 1].starts_with("        "),
        "expected 8-col hanging indent on expanded tags row: {:?}",
        expanded[tags_line_idx + 1]
    );

    // Scroll to bottom with `G` and back to top with `g`.
    h.press(key!(shift - g));
    h.force_draw();
    let at_bottom = h.screen().join("\n");
    assert!(
        at_bottom.contains("Changes (0)"),
        "expected Changes at bottom: {at_bottom}"
    );

    h.press(key!(g));
    h.force_draw();
    let at_top = h.screen().join("\n");
    assert!(
        at_top.contains(" commit "),
        "expected commit row back at top: {at_top}"
    );
    assert_no_bold_cells(&mut h);
}

#[test]
fn toggle_explorer_mode_and_directory_fold_do_not_mutate_ui_context() {
    let commit = make_commit("cccc3333", &["bbbb2222"], "feat: tree toggle");
    let commit_c = commit.clone();
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| {
            Ok(vec![
                File::added(
                    RepoPath::new("src/alpha/one.rs", Path::new("/repo")),
                    Revs::new(
                        file_types::Rev::Commit(CommitHash::new("bbbb2222")),
                        file_types::Rev::Commit(CommitHash::new("cccc3333")),
                    ),
                )
                .set_stats(Stats::new(3, 0)),
                File::added(
                    RepoPath::new("src/alpha/two.rs", Path::new("/repo")),
                    Revs::new(
                        file_types::Rev::Commit(CommitHash::new("bbbb2222")),
                        file_types::Rev::Commit(CommitHash::new("cccc3333")),
                    ),
                )
                .set_stats(Stats::new(2, 0)),
            ])
        },
        move |_, _| Ok(vec![commit_c.clone()]),
    ));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit,
            file_log: Rc::clone(&file_log),
            dir_log: Rc::clone(&dir_log),
        },
        40,
        20,
    );
    wait_pool(&pool, &mut h);
    let tree_screen = h.screen();
    let dir_row = tree_screen
        .iter()
        .position(|line| line.contains("src/alpha"))
        .expect("collapsed-chain src/alpha directory in tree mode");
    assert!(tree_screen.iter().any(|l| l.contains("one.rs")));

    // Clicking the directory row folds it without mutating Ui context.
    h.click(4, dir_row as u16);
    h.force_draw();
    let folded_screen = h.screen();
    assert!(!folded_screen.iter().any(|l| l.contains("one.rs")));
    assert!(file_log.borrow().is_none());
    assert!(dir_log.borrow().is_none());

    // Pressing `i` switches to flat list mode showing full relative paths.
    h.press(key!(Tab));
    h.press(key!(i));
    h.force_draw();
    let flat_screen = h.screen().join("\n");
    assert!(flat_screen.contains("src/alpha/one.rs"));
    assert!(flat_screen.contains("src/alpha/two.rs"));
    assert!(file_log.borrow().is_none());
    assert!(dir_log.borrow().is_none());
}

fn mount_full_app(
    files: Vec<File>,
    commits: Vec<Commit>,

    width: u16,
    height: u16,
) -> (Harness, WorkPool) {
    let pool = WorkPool::new();
    let files_c = files.clone();
    let commits_c = commits.clone();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |range| match range {
            RevisionRange::Worktree => Ok(files_c.clone()),
            RevisionRange::Range { to, .. } => Ok(files_c
                .iter()
                .map(|f| {
                    File::added(
                        RepoPath::new(format!("{to}_{}", f.path().as_str()), Path::new("/repo")),
                        Revs::new(
                            file_types::Rev::Commit(CommitHash::new("base")),
                            file_types::Rev::Commit(CommitHash::new(to)),
                        ),
                    )
                    .set_stats(Stats::new(1, 0))
                })
                .collect()),
            _ => Ok(Vec::new()),
        },
        move |_, limit| Ok(commits_c.iter().take(limit).cloned().collect()),
    ));
    let diff = Rc::new(DiffService::fake(pool.clone(), |_| {
        Err("no diff".to_owned())
    }));
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let watcher = Rc::new(WatcherService::fake());
    let mut cfg = config::Config::default();
    cfg.ui.theme = "catppuccin-mocha".to_owned();
    let config = Rc::new(cfg);
    let keybindings = Rc::new(KeyMap::from_config(&config.keybindings).unwrap());

    let mut h = Harness::new::<App>(
        AppProps {
            repo_name: Some(Rc::from("codediff")),
            revision_range: RevisionRange::Worktree,
            config,
            keybindings,
            vcs,
            diff,
            syntax,
            watcher,
        },
        width,
        height,
    );
    wait_pool(&pool, &mut h);
    (h, pool)
}

#[test]
fn app_opening_picker_browsing_searching_tabbing_and_closing_syncs_inspector_and_restores_explorer()
{
    let files = vec![
        File::unchanged_path(
            RepoPath::new("src/alpha/one.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("base")),
        ),
        File::unchanged_path(
            RepoPath::new("src/alpha/two.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("base")),
        ),
    ];
    let mut c1 = make_commit("aaaa1111", &[], "feat: first commit");
    c1.current = true;
    c1.branches = vec!["main".to_owned()];
    c1.tags = (1..=20).map(|i| format!("v0.1.{i}")).collect();
    let c2 = make_commit("bbbb2222", &["aaaa1111"], "fix: second commit");

    let (mut h, pool) = mount_full_app(files, vec![c2, c1], 100, 24);

    // Fold directory in Explorer before opening RevisionPicker.
    h.press(key!(j)).force_draw();
    h.press(key!(enter)).force_draw();
    assert!(!h.screen().join("\n").contains("one.rs"));

    // 1. Open PickRight (`b`) -> Working tree is highlighted -> left pane shows Working tree.
    h.press(key!(b)).force_draw();
    wait_pool(&pool, &mut h);
    let on_worktree = h.screen().join("\n");
    assert!(
        on_worktree.contains("● Working tree"),
        "expected Working tree inspector on PickRight: {on_worktree}"
    );

    // 2. Press `j` in RevisionPicker -> highlights bbbb2222 -> left pane updates immediately.
    h.press(key!(j)).force_draw();
    wait_pool(&pool, &mut h);
    let on_c2 = h.screen().join("\n");
    assert!(
        on_c2.contains("bbbb2222"),
        "expected bbbb2222 in inspector: {on_c2}"
    );
    assert!(
        on_c2.contains("second commit"),
        "expected second commit subject: {on_c2}"
    );

    // 3. Press `j` again -> highlights aaaa1111 -> left pane updates immediately.
    h.press(key!(j)).force_draw();
    wait_pool(&pool, &mut h);
    let on_c1 = h.screen().join("\n");
    assert!(
        on_c1.contains("aaaa1111"),
        "expected aaaa1111 in inspector: {on_c1}"
    );
    assert!(
        on_c1.contains("first commit"),
        "expected first commit subject: {on_c1}"
    );

    // 4. Search `/first` -> filters to aaaa1111; `/zzzz_no_match` -> "No commit selected"; Esc restores.
    h.press(key!('/'));
    for ch in "first".chars() {
        h.press(crokey::KeyCombination::from(
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(ch)),
        ));
    }
    h.force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen().join("\n").contains("aaaa1111"));

    for _ in 0..5 {
        h.press(key!(backspace));
    }
    for ch in "zzzz_no_match".chars() {
        h.press(crokey::KeyCombination::from(
            crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(ch)),
        ));
    }
    h.force_draw();
    wait_pool(&pool, &mut h);
    assert!(
        h.screen().join("\n").contains("No commit selected"),
        "expected empty search inspector state: {}",
        h.screen().join("\n")
    );

    // Esc exits search and restores aaaa1111.
    h.press(key!(esc)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen().join("\n").contains("aaaa1111"));

    // 5. Tab to CommitInspector, expand tags with `t`, and close with `q` without exiting.
    let focused_fg = Theme::DARK.border_focused.fg;
    assert_eq!(
        h.style_at(99, 2).fg,
        focused_fg,
        "RevisionPicker focused initially"
    );
    h.press(key!(tab)).force_draw();
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "CommitInspector focused after Tab"
    );

    h.press(key!(t)).force_draw();
    let expanded = h.screen().join("\n");
    assert!(
        expanded.contains("v0.1.20"),
        "expected expanded tags in CommitInspector: {expanded}"
    );

    // `q` closes RevisionPicker without exiting App, restoring Explorer's folded state on Frame 0.
    h.press(key!(q)).force_draw();
    assert!(
        !h.exiting(),
        "q from CommitInspector should close picker, not exit App"
    );
    let restored = h.screen().join("\n");
    assert!(
        restored.contains("src/alpha"),
        "Explorer restored: {restored}"
    );
    assert!(
        !restored.contains("one.rs"),
        "Explorer folded state preserved: {restored}"
    );
}

#[test]
fn stress_focus_restoration_on_close_from_inspector_and_picker() {
    let files = vec![
        File::unchanged_path(
            RepoPath::new("src/alpha.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("base")),
        ),
        File::unchanged_path(
            RepoPath::new("src/beta.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("base")),
        ),
    ];
    let mut c1 = make_commit("aaaa1111", &[], "feat: base");
    c1.current = true;
    let c2 = make_commit("bbbb2222", &["aaaa1111"], "fix: second");
    let (mut h, pool) = mount_full_app(files, vec![c2, c1], 100, 24);
    let focused_fg = Theme::DARK.border_focused.fg;

    // Case 1: a -> Tab (CommitInspector focused) -> Esc
    h.press(key!(a)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(tab)).force_draw();
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "CommitInspector focused after Tab"
    );
    h.press(key!(esc)).force_draw();
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "Explorer border must be focused after Esc from CommitInspector"
    );
    h.press(key!(j)).force_draw();
    // Moving down in Explorer should still work immediately.
    h.press(key!(j)).force_draw();

    // Case 2: a -> Tab -> q
    h.press(key!(a)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(tab)).force_draw();
    assert_eq!(h.style_at(0, 2).fg, focused_fg);
    h.press(key!(q)).force_draw();
    assert!(!h.exiting());
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "Explorer border must be focused after q from CommitInspector"
    );

    // Case 3: a (RevisionPicker focused, no Tab) -> Esc
    h.press(key!(a)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(h.style_at(99, 2).fg, focused_fg);
    h.press(key!(esc)).force_draw();
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "Explorer border must be focused after Esc from RevisionPicker"
    );

    // Case 4: a -> j -> Enter (select commit)
    h.press(key!(a)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(j)).force_draw();
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "Explorer border must be focused after Enter in RevisionPicker"
    );
    assert_no_bold_cells(&mut h);
}

#[test]
fn stress_switch_left_to_right_picker_and_select_commit() {
    let files = vec![File::unchanged_path(
        RepoPath::new("src/main.rs", Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("base")),
    )];
    let mut c1 = make_commit("aaaa1111", &[], "feat: first");
    c1.tags = (1..=25).map(|i| format!("v0.2.{i}")).collect();
    let c2 = make_commit("bbbb2222", &["aaaa1111"], "fix: second");
    let (mut h, pool) = mount_full_app(files, vec![c2, c1], 100, 24);
    let focused_fg = Theme::DARK.border_focused.fg;

    // Open Left picker (`a`), Tab to CommitInspector, scroll to bottom (`G`), expand tags (`t`).
    h.press(key!(a)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(tab)).force_draw();
    assert_eq!(h.style_at(0, 2).fg, focused_fg);
    h.press(key!(shift - g)).force_draw();
    h.press(key!(t)).force_draw();

    // Press `b` (PickRight) directly without closing first.
    h.press(key!(b)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        h.style_at(99, 2).fg,
        focused_fg,
        "RevisionPicker must take focus after switching a -> b"
    );
    let screen = h.screen().join("\n");
    assert!(
        screen.contains("● Working tree"),
        "CommitInspector must switch to Working tree on PickRight: {screen}"
    );

    // Select a commit (`j` -> `Enter`), closing picker and updating RevisionHeader.
    h.press(key!(j)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);

    assert_eq!(
        h.style_at(0, 2).fg,
        focused_fg,
        "Explorer must regain focus after selecting commit"
    );
    let after_enter = h.screen().join("\n");
    assert!(
        after_enter.contains("bbbb2222"),
        "RevisionHeader must show newly picked commit: {after_enter}"
    );
    // Navigation keys j/k/Tab must work immediately.
    h.press(key!(j)).force_draw();
    h.press(key!(k)).force_draw();
    h.press(key!(tab)).force_draw();
    assert_eq!(
        h.style_at(99, 2).fg,
        focused_fg,
        "Tab must focus DiffViewer"
    );
    assert_no_bold_cells(&mut h);
}

#[test]
fn stress_rapid_navigation_120_commits_out_of_order_async_and_lru_eviction() {
    let commits: Vec<Commit> = (0..120)
        .map(|i| {
            let hash = format!("{i:08x}");
            let parent_hash = if i + 1 < 120 {
                vec![format!("{:08x}", i + 1)]
            } else {
                Vec::new()
            };
            let p_refs: Vec<&str> = parent_hash.iter().map(String::as_str).collect();
            let mut c = make_commit(&hash, &p_refs, &format!("feat: commit {i:03}"));
            if i == 0 {
                c.current = true;
            }
            c
        })
        .collect();

    let slow_hash = commits[0].hash.as_str().to_owned();
    let pool = WorkPool::new();
    let commits_c = commits.clone();
    let slow_hash_c = slow_hash.clone();
    let commit_0_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let commit_0_calls_worker = std::sync::Arc::clone(&commit_0_calls);
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |range| {
            if let RevisionRange::Range { to, .. } = range
                && to == &slow_hash_c
            {
                commit_0_calls_worker.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(35));
            }
            let file_name = match range {
                RevisionRange::Range { to, .. } => format!("src/file_{to}.rs"),
                _ => "src/worktree.rs".to_owned(),
            };
            Ok(vec![File::unchanged_path(
                RepoPath::new(&file_name, Path::new("/repo")),
                Revs::worktree_against(CommitHash::new("base")),
            )])
        },
        move |_, limit| Ok(commits_c.iter().take(limit).cloned().collect()),
    ));
    let diff = Rc::new(DiffService::fake(pool.clone(), |_| {
        Err("no diff".to_owned())
    }));
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let watcher = Rc::new(WatcherService::fake());
    let mut cfg = config::Config::default();
    cfg.ui.theme = "catppuccin-mocha".to_owned();
    let config = Rc::new(cfg);
    let keybindings = Rc::new(KeyMap::from_config(&config.keybindings).unwrap());

    let mut h = Harness::new::<App>(
        AppProps {
            repo_name: Some(Rc::from("codediff")),
            revision_range: RevisionRange::Worktree,
            config,
            keybindings,
            vcs: Rc::clone(&vcs),
            diff,
            syntax,
            watcher,
        },
        110,
        28,
    );
    wait_pool(&pool, &mut h);

    // Open Right picker (`b`), move onto commit 0 (triggers slow 35ms load), then rapidly jump to commit 15.
    h.press(key!(b)).force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(j)).force_draw(); // commit 0 (slow)
    std::thread::sleep(std::time::Duration::from_millis(2));
    for _ in 0..15 {
        h.press(key!(j)).force_draw();
    }
    wait_pool(&pool, &mut h);

    let on_15 = h.screen().join("\n");
    assert!(
        on_15.contains(&commits[15].hash.as_str()[..8]),
        "expected commit 15 in inspector: {on_15}"
    );
    assert!(
        on_15.contains("file_0000000f.rs"),
        "commit 0 late arrival must not overwrite commit 15 files: {on_15}"
    );
    assert!(
        !on_15.contains("file_00000000.rs"),
        "commit 0 file must not appear while on commit 15: {on_15}"
    );

    // Rapid G, g, Ctrl-d, Ctrl-u across 120 commits.
    h.press(key!(shift - g)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen().join("\n").contains("00000077"));
    h.press(key!(g)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen().join("\n").contains("● Working tree"));
    h.press(key!(ctrl - d)).force_draw();
    h.press(key!(ctrl - u)).force_draw();
    wait_pool(&pool, &mut h);

    // Revisiting commit 0 hits the 32-entry LRU without querying the backend again.
    h.press(key!(j)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        commit_0_calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "commit 0 should be served from 32-entry LRU on revisit"
    );
    // Visit 35 other commits to exceed 32-entry LRU capacity and evict commit 0.
    for _ in 0..35 {
        h.press(key!(j)).force_draw();
        wait_pool(&pool, &mut h);
    }
    // Jumping back to commit 0 misses the evicted LRU entry and reloads cleanly.
    h.press(key!(g)).force_draw();
    h.press(key!(j)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        commit_0_calls.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "commit 0 should be evicted after 35 newer commits and reloaded on revisit"
    );
    assert!(h.screen().join("\n").contains("file_00000000.rs"));
    assert_no_bold_cells(&mut h);
}

#[test]
fn stress_extreme_content_viewports_mouse_scroll_and_resize() {
    let mut extreme = make_commit(
        "deadbeef12345678",
        &["1111aaaa", "2222bbbb", "3333cccc", "4444dddd"],
        "feat: 中文提交说明 🚀✨ https://example.com/very/long/unbroken/path/that/exceeds/any/narrow/sidebar/width/0123456789abcdef0123456789abcdef",
    );
    extreme.branches = (1..=6)
        .map(|i| format!("feature/extremely-long-nested-branch-name-{i}"))
        .collect();
    extreme.remotes = (1..=6)
        .map(|i| format!("origin/release/very-long-remote-ref-{i}"))
        .collect();
    extreme.tags = (1..=68).map(|i| format!("v1.0.{i}")).collect();

    let mut files = Vec::new();
    for dir_idx in 0..10 {
        for file_idx in 0..6 {
            files.push(File::unchanged_path(
                RepoPath::new(
                    format!("src/deep/dir_{dir_idx}/module_{file_idx}.rs"),
                    Path::new("/repo"),
                ),
                Revs::worktree_against(CommitHash::new("base")),
            ));
        }
    }

    let pool = WorkPool::new();
    let extreme_c = extreme.clone();
    let files_c = files.clone();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files_c.clone()),
        move |_, _| Ok(vec![extreme_c.clone()]),
    ));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    // Narrow viewport width=24, height=16.
    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs: Rc::clone(&vcs),
            watcher: Rc::clone(&watcher),
            commit: extreme.clone(),
            file_log: Rc::clone(&file_log),
            dir_log: Rc::clone(&dir_log),
        },
        24,
        16,
    );
    wait_pool(&pool, &mut h);
    let narrow = h.screen().join("\n");
    assert!(
        narrow.contains("+"),
        "expected +N overflow pill at width=24: {narrow}"
    );
    assert_no_bold_cells(&mut h);

    // Expand refs & tags with `t`, scroll to bottom (`G`), and verify bottom of Changes is reachable.
    h.press(key!(tab)).force_draw();
    h.press(key!(t)).force_draw();
    h.press(key!(shift - g)).force_draw();
    let at_bottom = h.screen().join("\n");
    assert!(
        at_bottom.contains("dir_9"),
        "dir_9 must be reachable at bottom: {at_bottom}"
    );
    assert!(
        at_bottom.contains("module_5.rs"),
        "last file must be reachable at bottom: {at_bottom}"
    );

    // Click `dir_9` while scroll_y > 0 and verify that exact directory folds while dir_8 remains open.
    let lines = h.screen();
    let target_row = lines
        .iter()
        .position(|line| line.contains("dir_9"))
        .expect("expected dir_9 visible when scrolled to bottom");
    h.click(4, target_row as u16).force_draw();
    let after_fold = h.screen().join("\n");
    assert!(
        after_fold.contains("dir_8"),
        "dir_8 should remain visible: {after_fold}"
    );
    assert!(
        after_fold.contains("dir_9"),
        "dir_9 header should remain visible: {after_fold}"
    );
    // dir_9 had 6 module lines after it; after folding it, dir_9 is the last line.
    let after_lines = h.screen();
    let dir9_idx = after_lines
        .iter()
        .position(|l| l.contains("dir_9"))
        .unwrap();
    assert!(
        after_lines[dir9_idx + 1..]
            .iter()
            .all(|l| l.trim().is_empty()),
        "dir_9 children must be folded after click at scroll_y > 0: {after_fold}"
    );

    // Scroll back to top (`g`), collapse refs & tags with `t` and verify single-row +N pills return.
    h.press(key!(g)).force_draw();
    h.press(key!(t)).force_draw();
    let collapsed = h.screen().join("\n");
    assert!(
        collapsed.contains("+"),
        "collapsed pills should return: {collapsed}"
    );

    // Resize stress: 140x40 -> 60x12 -> 32x8 -> 18x6 -> 220x60 -> 120x35.
    for (w, ht) in [(140, 40), (60, 12), (32, 8), (18, 6), (220, 60), (120, 35)] {
        h.resize(w, ht).force_draw();
        assert_no_bold_cells(&mut h);
    }

    // Empty commit (0 parents, 0 files) at narrow 20x8.
    let empty_commit = make_commit("00001111", &[], "chore: empty root commit");
    let pool2 = WorkPool::new();
    let empty_c = empty_commit.clone();
    let vcs2 = Rc::new(VcsService::fake(
        pool2.clone(),
        |_| Ok(Vec::new()),
        move |_, _| Ok(vec![empty_c.clone()]),
    ));
    let mut h2 = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs: vcs2,
            watcher: Rc::new(WatcherService::fake()),
            commit: empty_commit,
            file_log: Rc::new(RefCell::new(None)),
            dir_log: Rc::new(RefCell::new(None)),
        },
        20,
        8,
    );
    wait_pool(&pool2, &mut h2);
    assert!(h2.screen().join("\n").contains("Changes"));
    assert_no_bold_cells(&mut h2);
}

#[test]
fn regression_long_multiline_body_and_100_files_scroll_past_top_without_freezing() {
    let dir = std::env::temp_dir().join(format!("codediff-ci-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_AUTHOR_DATE", "2026-12-03T18:42:00Z")
            .env("GIT_COMMITTER_DATE", "2026-12-03T18:42:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Alice Chen"]);
    git(&["config", "user.email", "alice@acme.dev"]);
    std::fs::write(dir.join("seed.txt"), "seed\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "chore: seed"]);

    for i in 1..=100 {
        std::fs::write(
            dir.join(format!("file_{i:03}.rs")),
            format!("fn f{i}() {{}}\n"),
        )
        .unwrap();
    }
    let body = (1..=60)
        .map(|i| format!("BodyLine {i:02}: details about change"))
        .collect::<Vec<_>>()
        .join("\n");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "feat: massive refactor", "-m", &body]);

    let repo = vcs::Repository::open(&dir).unwrap();
    let commits = repo
        .list_commits(vcs::CommitOrder::Topological, vcs::CommitScope::All, 0, 10)
        .unwrap();
    let head = commits[0].clone();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(pool.clone(), repo));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit: head,
            file_log,
            dir_log,
        },
        40,
        24,
    );
    wait_pool(&pool, &mut h);

    let initial = h.screen().join("\n");
    assert!(
        initial.contains("BodyLine 01:"),
        "initial top should show BodyLine 01"
    );

    // Focus CommitInspector and scroll down 35 lines with `j`.
    h.press(key!(tab));
    for _ in 0..35 {
        h.press(key!(j));
    }
    h.force_draw();
    let mid = h.screen().join("\n");
    assert!(
        !mid.contains("BodyLine 01:"),
        "BodyLine 01 must scroll off top: {mid}"
    );
    assert!(
        !mid.contains("BodyLine 02:"),
        "BodyLine 02 must scroll off top: {mid}"
    );
    assert!(
        mid.contains("BodyLine 45:"),
        "expected BodyLine 45 visible after 35x j: {mid}"
    );

    // Half-page down with Ctrl-d, then jump to bottom with G.
    h.press(key!(ctrl - d)).force_draw();
    h.press(key!(shift - g)).force_draw();
    let bottom = h.screen().join("\n");
    assert!(
        !bottom.contains("BodyLine 01:"),
        "BodyLine 01 must not freeze at row 0 when at bottom: {bottom}"
    );
    assert!(
        bottom.contains("file_100.rs"),
        "expected last file visible at bottom: {bottom}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn regression_mid_scroll_and_bottom_scroll_folder_fold_unfold_keep_row_anchored() {
    let commit = make_commit("dddd4444", &["cccc3333"], "feat: many folders");
    let commit_c = commit.clone();
    let mut files = Vec::new();
    for dir_idx in 0..10 {
        for file_idx in 0..5 {
            files.push(
                File::added(
                    RepoPath::new(
                        format!("dir_{dir_idx}/module_{file_idx}.rs"),
                        Path::new("/repo"),
                    ),
                    Revs::new(
                        file_types::Rev::Commit(CommitHash::new("cccc3333")),
                        file_types::Rev::Commit(CommitHash::new("dddd4444")),
                    ),
                )
                .set_stats(Stats::new(1, 0)),
            );
        }
    }

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files.clone()),
        move |_, _| Ok(vec![commit_c.clone()]),
    ));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit,
            file_log,
            dir_log,
        },
        40,
        24,
    );
    wait_pool(&pool, &mut h);

    // 1. Scroll to middle (30 lines down).
    h.press(key!(tab));
    for _ in 0..30 {
        h.press(key!(j));
    }
    h.force_draw();

    let mid_screen = h.screen();
    let mid_top_row = mid_screen[0].clone();
    let dir5_row = mid_screen
        .iter()
        .position(|line| line.contains("dir_5"))
        .expect("dir_5 visible in mid-scroll");

    // Click dir_5 to fold: dir_5 stays at exact same row, row 0 unchanged, children disappear.
    h.click(4, dir5_row as u16);
    h.force_draw();
    let mid_folded = h.screen();
    assert_eq!(
        mid_folded[0], mid_top_row,
        "row 0 should not shift on mid-scroll fold"
    );
    assert!(
        mid_folded[dir5_row].contains("dir_5"),
        "dir_5 should stay at row {dir5_row} on fold: {:?}",
        mid_folded
    );
    assert!(
        mid_folded[dir5_row + 1].contains("dir_6"),
        "dir_6 should pull up right below dir_5"
    );

    // Click dir_5 again to unfold: dir_5 stays at exact same row, children expand downward.
    h.click(4, dir5_row as u16);
    h.force_draw();
    let mid_unfolded = h.screen();
    assert_eq!(
        mid_unfolded[0], mid_top_row,
        "row 0 should not shift on mid-scroll unfold"
    );
    assert!(
        mid_unfolded[dir5_row].contains("dir_5"),
        "dir_5 should stay at row {dir5_row} on unfold"
    );
    assert!(
        mid_unfolded[dir5_row + 1].contains("module_0.rs"),
        "children should expand downward below dir_5"
    );

    // 2. Scroll to bottom (`G`), fold dir_9, then unfold dir_9: unfolding must NOT push dir_9 upward!
    h.press(key!(shift - g)).force_draw();
    let bottom_screen = h.screen();
    let dir9_row = bottom_screen
        .iter()
        .position(|line| line.contains("dir_9"))
        .expect("dir_9 visible at bottom");

    // Fold dir_9.
    h.click(4, dir9_row as u16);
    h.force_draw();
    let after_fold = h.screen();
    let r2 = after_fold
        .iter()
        .position(|line| line.contains("dir_9"))
        .expect("dir_9 still visible after fold");
    assert!(
        r2 >= dir9_row,
        "folding at bottom clamps downward, never upward"
    );

    // Unfold dir_9 at r2: dir_9 must stay anchored at r2 (NOT jump back up to dir9_row)!
    h.click(4, r2 as u16);
    h.force_draw();
    let after_unfold = h.screen();
    assert!(
        after_unfold[r2].contains("dir_9"),
        "dir_9 must stay at row {r2} on unfold instead of squeezing upward: {:?}",
        after_unfold
    );
    if r2 + 1 < after_unfold.len() {
        assert!(
            after_unfold[r2 + 1].contains("module_0.rs"),
            "dir_9 children must expand downward at row {}: {:?}",
            r2 + 1,
            after_unfold
        );
    }
}

#[test]
fn app_honors_graph_style_config_advanced_and_native() {
    let mount_with_mode = |mode: config::GraphStyle| {
        let pool = WorkPool::new();
        let c1 = make_commit("aaaa1111", &[], "feat: first commit");
        let c2 = make_commit("bbbb2222", &["aaaa1111"], "feat: second commit");
        let vcs = Rc::new(VcsService::fake(
            pool.clone(),
            |_| Ok(Vec::new()),
            move |_, _| Ok(vec![c2.clone(), c1.clone()]),
        ));
        let diff = Rc::new(DiffService::fake(pool.clone(), |_| {
            Err("no diff".to_owned())
        }));
        let syntax = Rc::new(SyntaxService::new(pool.clone()));
        let watcher = Rc::new(WatcherService::fake());
        let mut cfg = config::Config::default();
        cfg.ui.theme = "catppuccin-mocha".to_owned();
        cfg.ui.graph_style = mode;
        let config = Rc::new(cfg);
        let keybindings = Rc::new(KeyMap::from_config(&config.keybindings).unwrap());

        let mut h = Harness::new::<App>(
            AppProps {
                repo_name: Some(Rc::from("codediff")),
                revision_range: RevisionRange::Worktree,
                config,
                keybindings,
                vcs,
                diff,
                syntax,
                watcher,
            },
            100,
            16,
        );
        wait_pool(&pool, &mut h);
        h.press(key!(a)).force_draw();
        wait_pool(&pool, &mut h);
        h.screen().join("\n")
    };

    let always_screen = mount_with_mode(config::GraphStyle::Advanced);
    assert!(
        always_screen
            .chars()
            .any(|ch| ('\u{f5d0}'..='\u{f60d}').contains(&ch)),
        "expected branch-drawing glyphs for Advanced: {always_screen}"
    );

    let never_screen = mount_with_mode(config::GraphStyle::Native);
    assert!(
        !never_screen
            .chars()
            .any(|ch| ('\u{f5d0}'..='\u{f60d}').contains(&ch)),
        "expected no branch-drawing glyphs for Native: {never_screen}"
    );
    assert!(
        never_screen.contains('○'),
        "expected box-drawing commit dot for Native: {never_screen}"
    );
}

#[test]
fn message_wrapping_preserves_list_hanging_indent_leading_spaces_and_cjk_bounds() {
    let dir = std::env::temp_dir().join(format!("codediff-ci-wrap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_AUTHOR_DATE", "2026-12-03T18:42:00Z")
            .env("GIT_COMMITTER_DATE", "2026-12-03T18:42:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Alice Chen"]);
    git(&["config", "user.email", "alice@acme.dev"]);
    std::fs::write(dir.join("seed.txt"), "seed\n").unwrap();
    git(&["add", "-A"]);
    let body = "- alpha beta gamma delta epsilon\n    indented text wrapping here\nhttps://example.com/very/long/path/segment 你好世界测试";
    git(&["commit", "-qm", "feat: wrap check", "-m", body]);

    let repo = vcs::Repository::open(&dir).unwrap();
    let head = repo
        .list_commits(vcs::CommitOrder::Topological, vcs::CommitScope::All, 0, 5)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::new(pool.clone(), repo));
    let watcher = Rc::new(WatcherService::fake());
    let file_log = Rc::new(RefCell::new(None));
    let dir_log = Rc::new(RefCell::new(None));

    // Width 26 -> content_width = 24.
    let mut h = Harness::new::<InspectorHost>(
        InspectorHostProps {
            vcs,
            watcher,
            commit: head,
            file_log,
            dir_log,
        },
        26,
        20,
    );
    wait_pool(&pool, &mut h);
    let screen = h.screen().join("\n");
    assert!(
        screen.contains(" - alpha beta gamma delta\n   epsilon"),
        "expected full-width list hanging indent without premature wrap: {screen}"
    );
    assert!(
        screen.contains("     indented text\n     wrapping here"),
        "expected preserved 4-space leading indent on wrapped lines: {screen}"
    );
    assert!(
        screen.contains("你好世界"),
        "expected CJK text wrapped cleanly: {screen}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
