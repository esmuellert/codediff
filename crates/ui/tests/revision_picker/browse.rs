use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use file_types::CommitHash;
use loom::crokey::key;
use loom::testing::Harness;
use ui::RevisionRange;
use ui::components::RevisionSide;
use ui::services::VcsService;
use ui::{Commit, Theme};

use crate::common::{
    PickerFixture, PickerHost, PickerHostProps, commit, decorated_commits, fake_worktree_files,
    harness, mount_picker, press_text, selected_row_containing, test_pool, wait_pool,
};

#[test]
fn browse_mode_renders_header_working_tree_separator_and_skips_separator_on_j_k() {
    let mut h = harness(
        decorated_commits(),
        Some("changed · 6 files"),
        true,
        110,
        10,
    );

    assert!(!h.screen().join("\n").contains('›'));

    let header = h.screen_line(0);
    assert!(header.starts_with("git log"), "{header:?}");
    assert!(header.ends_with("[/] search"), "{header:?}");

    let row_wt = h.screen_line(1);
    assert!(
        row_wt.contains("Working tree  changed · 6 files"),
        "{row_wt:?}"
    );

    let sep = h.screen_line(2);
    assert_eq!(sep.chars().count(), 110);
    assert!(sep.chars().all(|ch| ch == '─'), "{sep:?}");

    let commit0 = h.screen_line(3);
    assert!(commit0.starts_with(" \u{f5f6}"), "{commit0:?}");
    assert!(commit0.contains("HEAD -> main"), "{commit0:?}");

    // Working tree aligns cleanly at left margin (1-space inset + marker), matching tight 1-lane row 0!
    assert!(row_wt.starts_with(" \u{f5ee} Working tree"), "{row_wt:?}");
    assert_eq!(
        row_wt[..row_wt.find("Working tree").unwrap()]
            .chars()
            .count(),
        commit0[..commit0.find("HEAD -> main").unwrap()]
            .chars()
            .count(),
    );

    let commit1 = h.screen_line(4);
    assert!(
        commit1.starts_with(" \u{f605}\u{f5d0}\u{f5d7}"),
        "{commit1:?}"
    );

    // `j` steps straight over the separator from Working tree (row 1) to commit 0 (row 3).
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    assert_eq!(h.style_at(0, 1).bg, cursor_bg);

    h.press(key!(j)).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    assert_ne!(h.style_at(0, 1).bg, cursor_bg);
    assert_ne!(h.style_at(0, 2).bg, cursor_bg);

    // `k` steps straight back across the separator to Working tree (row 1).
    h.press(key!(k)).force_draw();
    assert_eq!(h.style_at(0, 1).bg, cursor_bg);
}

#[test]
fn initial_commit_scrolls_into_view_both_on_mount_and_after_async_load_and_restores_after_search() {
    let commits: Vec<Commit> = (0..40)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let mut c = commit(&hash, &[&parent], &format!("subject-{index:02}"));
            if index == 2 {
                c.tags = vec!["early-tag".to_owned()];
            }
            c
        })
        .collect();
    let target_hash = CommitHash::new("0000019"); // commit #25 (`subject-25`)
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;

    // Case 1: `commits` already populated at mount.
    let mut sync_h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits.clone()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Between(
                "HEAD".to_owned(),
                target_hash.as_str().to_owned(),
            ),
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        10,
    );

    let sync_row = selected_row_containing(&mut sync_h, "subject-25")
        .expect("expected commit #25 selected and visible at mount");
    let sync_screen = sync_h.screen();
    assert!(
        !sync_screen.iter().any(|line| line.contains("Working tree")),
        "expected viewport scrolled down to commit #25:\n{}",
        sync_screen.join("\n")
    );

    // Searching and pressing `Esc` restores back to commit #25 and its scroll offset.
    sync_h.press(key!('/')).force_draw();
    press_text(&mut sync_h, "early-tag");
    sync_h.force_draw();
    assert!(sync_h.screen_line(2).contains("subject-02"));
    sync_h.press(key!(esc)).force_draw().force_draw();
    assert_eq!(sync_h.screen(), sync_screen);
    assert_eq!(sync_h.style_at(0, sync_row).bg, cursor_bg);

    // Case 2: while `VcsService` is still in flight on frame 0, `RevisionPicker` renders an honest
    // `" Loading commits…"` row (never `"No commits"`), then scrolls to commit #25 once ready.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let (pool, redraws) = test_pool();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_, _| Ok(Vec::new()),
        move |_, _, limit| {
            if limit != usize::MAX
                && let Some(rx) = release_rx.lock().unwrap().take()
            {
                let _ = rx.recv();
            }
            Ok(commits.iter().take(limit).cloned().collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut async_h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Against(target_hash.as_str().to_owned()),
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        10,
    );
    async_h.force_draw().force_draw();
    assert!(async_h.screen_line(0).starts_with("git log"));
    assert_eq!(async_h.screen_line(1), " Loading commits…");
    assert!(!async_h.screen().join("\n").contains("No commits"));

    let _ = release_tx.send(());
    wait_pool(&pool, &redraws, &mut async_h);

    let async_row = selected_row_containing(&mut async_h, "subject-25")
        .expect("expected async-loaded commit #25 selected and scrolled into view");
    let async_screen = async_h.screen();
    assert!(
        !async_screen
            .iter()
            .any(|line| line.contains("Working tree")),
        "expected async viewport scrolled past Working tree:\n{}",
        async_screen.join("\n")
    );

    // Searching and pressing `Esc` in the async-loaded picker also restores commit #25 + scroll!
    async_h.press(key!('/')).force_draw();
    press_text(&mut async_h, "early-tag");
    async_h.force_draw();
    assert!(async_h.screen_line(2).contains("subject-02"));
    async_h.press(key!(esc)).force_draw().force_draw();
    assert_eq!(async_h.screen(), async_screen);
    assert_eq!(async_h.style_at(0, async_row).bg, cursor_bg);
}

#[test]
fn empty_list_without_worktree_renders_placeholder_without_markers() {
    for branch_drawing in [false, true] {
        let mut h = harness(Vec::new(), None, branch_drawing, 80, 6);
        let screen = h.screen().join("\n");
        assert!(screen.contains("No commits"), "{screen}");
        assert!(!screen.contains('›'), "{screen}");
        assert!(!screen.contains('○'), "{screen}");
        assert!(!screen.contains('◎'), "{screen}");
        assert!(
            !screen
                .chars()
                .any(|ch| ('\u{f5d0}'..='\u{f60d}').contains(&ch))
        );
    }
}

#[test]
fn reloading_commits_preserves_selected_commit_by_hash_and_settles() {
    let shared_commits = std::sync::Arc::new(std::sync::Mutex::new(vec![
        commit("1111111", &["2222222"], "first"),
        commit("2222222", &[], "target"),
    ]));
    let shared_for_vcs = std::sync::Arc::clone(&shared_commits);
    let files = fake_worktree_files(6);
    let (pool, redraws) = test_pool();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_, _| Ok(files.clone()),
        move |_, _, limit| {
            Ok(shared_for_vcs
                .lock()
                .unwrap()
                .iter()
                .take(limit)
                .cloned()
                .collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher: Rc::clone(&watcher),
            initial_range: RevisionRange::Worktree,
            initial_picking: None,
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        80,
        8,
    );
    wait_pool(&pool, &redraws, &mut h);

    // Row 0 = header, Row 1 = Working tree, Row 2 = separator, Row 3 = first, Row 4 = target.
    h.press(key!(j)).press(key!(j)).force_draw();
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    assert_eq!(h.style_at(0, 4).bg, cursor_bg);
    assert!(h.screen_line(4).contains("target"));

    *shared_commits.lock().unwrap() = vec![
        commit("0000000", &["1111111"], "newest"),
        commit("1111111", &["2222222"], "first"),
        commit("2222222", &[], "target"),
    ];
    watcher.notify(watcher::Refresh {
        head: true,
        ..Default::default()
    });
    wait_pool(&pool, &redraws, &mut h);

    assert!(!h.needs_draw());
    assert_eq!(h.style_at(0, 5).bg, cursor_bg);
    assert!(h.screen_line(5).contains("target"));
}

#[test]
fn left_side_worktree_range_resolves_head_commit_after_async_initial_batch() {
    let mut older = commit("2222222", &[], "older commit");
    older.tags = vec!["v0.1.0".to_owned()];
    let mut head = commit("1111111", &["2222222"], "head commit");
    head.current = true;
    head.branches = vec!["main".to_owned()];

    // Even if `head` is not at index 0 (e.g. another branch tip precedes it), `RevisionSide::Left`
    // with `RevisionRange::Worktree` resolves `"HEAD"` to `head.hash` once commits arrive!
    let tip = commit("0000000", &["1111111"], "ahead branch tip");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![tip, head, older]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        90,
        8,
    );
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);
    assert!(h.screen_line(2).contains("HEAD -> main"));
}

#[test]
fn narrow_and_cjk_widths_never_panic_in_browse_or_search_modes() {
    let mut cjk = commit(
        "fb0d76c",
        &["91dba92"],
        "修复宽字符提交标题截断与分支绘制对齐 🦀",
    );
    cjk.current = true;
    cjk.branches = vec!["主分支".to_owned()];
    let commits = vec![cjk, commit("91dba92", &[], "second")];

    for width in [1u16, 2, 4, 8, 12, 20, 32, 60] {
        let mut h = harness(commits.clone(), Some("changed · 6 files"), true, width, 6);
        assert_eq!(h.screen().len(), 6);
        assert!(!h.screen().join("\n").contains('›'));
        h.press(key!('/')).force_draw();
        press_text(&mut h, "主分支");
        assert_eq!(h.screen().len(), 6);
    }
}

#[test]
fn clicking_an_unselected_row_selects_it_and_clicking_again_opens_it() {
    let commits = vec![
        commit("aaaaaaa", &["bbbbbbb"], "first commit"),
        commit("bbbbbbb", &["ccccccc"], "second commit"),
        commit("ccccccc", &[], "third commit"),
    ];
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let picking_log = Rc::new(RefCell::new(Some(RevisionSide::Left)));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: Some(Rc::clone(&picking_log)),
        },
        80,
        8,
    );

    // Row 0 is header, row 1 is first commit, row 2 is second commit
    h.click(5, 2);
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);
    assert_eq!(*picking_log.borrow(), Some(RevisionSide::Left));

    // Clicking the now-selected row applies it (same as Enter)
    h.click(5, 2);
    h.force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Against("bbbbbbb".to_owned())
    );
    assert_eq!(*picking_log.borrow(), None);

    // Rapid two-click batch on third commit (row 3) without intermediate draw
    let range_log2 = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h2 = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![
                commit("aaaaaaa", &["bbbbbbb"], "first commit"),
                commit("bbbbbbb", &["ccccccc"], "second commit"),
                commit("ccccccc", &[], "third commit"),
            ]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&range_log2)),
            picking_log: None,
        },
        80,
        8,
    );
    h2.click(5, 3);
    h2.click(5, 3);
    h2.force_draw();
    assert_eq!(
        *range_log2.borrow(),
        RevisionRange::Against("ccccccc".to_owned())
    );
}

#[test]
fn warmed_vcs_paints_revision_picker_on_first_frame_without_blank_flash() {
    let commits: Vec<Commit> = (0..40)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let mut c = commit(&hash, &[&parent], &format!("subject-{index:02}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            c
        })
        .collect();
    let target_hash = CommitHash::new("0000019"); // commit #25 (`subject-25`)

    let (pool, redraws) = test_pool();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_, _| Ok(Vec::new()),
        move |_, _, limit| Ok(commits.iter().take(limit).cloned().collect()),
    ));
    let repo_path: Rc<Path> = Rc::from(Path::new("/repo"));
    vcs.warm_commits(&repo_path);

    let diff = Rc::new(ui::services::DiffService::fake(pool.clone(), |_| {
        Err("no files".to_owned())
    }));
    let syntax = Rc::new(ui::services::SyntaxService::new(pool.clone()));
    let watcher = Rc::new(ui::services::WatcherService::fake());

    let mut app = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            cwd: Rc::clone(&repo_path),
            revision_range: RevisionRange::Against(target_hash.as_str().to_owned()),
            config: Rc::new(config::Config::default()),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&vcs),
            diff,
            syntax,
            watcher,
        },
        110,
        16,
    );
    wait_pool(&pool, &redraws, &mut app);
    assert!(!app.screen().join("\n").contains("git log"));

    // Press `a` and draw ONCE without waiting for any background worker:
    // Frame 0 must already show `git log` AND `subject-25` scrolled into view!
    app.press(key!(a)).force_draw();
    let first_frame = app.screen().join("\n");
    assert!(
        first_frame.contains("git log") && first_frame.contains("subject-25"),
        "expected populated RevisionPicker scrolled to subject-25 on very first frame:\n{first_frame}"
    );

    // Move up 25 commits to `main` (`0000000`) and press `Enter`:
    // `RevisionHeader` resolves `HEAD` synchronously from the warm first-page cache on Frame 0!
    app.press(key!('0')).press(key!(enter)).force_draw();
    let header_line = app.screen_line(0);
    assert!(
        header_line.contains(" \u{f418} main ▾ "),
        "expected RevisionHeader to update in 1 frame from warm cache: {header_line:?}"
    );
}

#[test]
fn right_side_shows_loading_commits_below_working_tree_while_first_batch_is_in_flight() {
    let commits = decorated_commits();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let (pool, redraws) = test_pool();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_, _| Ok(fake_worktree_files(3)),
        move |_, _, limit| {
            if limit != usize::MAX
                && let Some(rx) = release_rx.lock().unwrap().take()
            {
                let _ = rx.recv();
            }
            Ok(commits.iter().take(limit).cloned().collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        8,
    );
    h.force_draw().force_draw();
    let pending_screen = h.screen().join("\n");
    assert!(pending_screen.contains("Working tree"), "{pending_screen}");
    assert!(
        pending_screen.contains("Loading commits…"),
        "{pending_screen}"
    );
    assert!(!pending_screen.contains("No commits"), "{pending_screen}");

    let _ = release_tx.send(());
    wait_pool(&pool, &redraws, &mut h);
    let ready_screen = h.screen().join("\n");
    assert!(!ready_screen.contains("Loading commits…"), "{ready_screen}");
    assert!(ready_screen.contains("HEAD -> main"), "{ready_screen}");
}
