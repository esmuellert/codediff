use std::cell::RefCell;
use std::rc::Rc;

use file_types::CommitHash;
use loom::crokey::key;
use loom::testing::Harness;
use ui::components::PickerTarget;
use ui::services::{VcsService, WorkPool};
use ui::{Commit, Theme};
use ui::{RangeBase, RevisionRange};

use crate::common::{
    PickerFixture, PickerHost, PickerHostProps, commit, decorated_commits, fake_worktree_files,
    harness, mount_picker, press_text, selected_row_containing, wait_pool,
};

#[test]
fn browse_mode_renders_header_working_tree_separator_and_skips_separator_on_j_k() {
    let mut h = harness(
        decorated_commits(),
        Some("changed · 6 files"),
        true,
        110,
        20,
    );

    assert!(!h.screen().join("\n").contains('›'));

    let header = h.screen_line(0);
    assert!(header.starts_with("git log"), "{header:?}");
    assert!(header.ends_with("\u{e0b6}/ search\u{e0b4}"), "{header:?}");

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
    assert!(commit0.contains("\u{e0b6}⇅ main\u{e0b4}"), "{commit0:?}");

    // Working tree aligns cleanly at left margin (1-space inset + marker), matching tight 1-lane row 0!
    assert!(row_wt.starts_with(" \u{f5ee} Working tree"), "{row_wt:?}");
    assert_eq!(
        row_wt[..row_wt.find("Working tree").unwrap()]
            .chars()
            .count(),
        commit0[..commit0.find("\u{e0b6}⇅ main\u{e0b4}").unwrap()]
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
            initial_range: RevisionRange::Range {
                from: "HEAD".to_owned(),
                to: target_hash.as_str().to_owned(),
                base: RangeBase::Direct,
            },
            initial_picking: Some(PickerTarget::To),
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
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, limit| {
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
            initial_range: RevisionRange::WorkingTree {
                from: target_hash.as_str().to_owned(),
                base: RangeBase::Direct,
            },
            initial_picking: Some(PickerTarget::From),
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
    wait_pool(&pool, &mut async_h);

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
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files.clone()),
        move |_, limit| {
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
    wait_pool(&pool, &mut h);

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
    wait_pool(&pool, &mut h);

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

    // Even if `head` is not at index 0 (e.g. another branch tip precedes it), `PickerTarget::From`
    // with `RevisionRange::Worktree` resolves `"HEAD"` to `head.hash` once commits arrive!
    let tip = commit("0000000", &["1111111"], "ahead branch tip");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![tip, head, older]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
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
    assert!(h.screen_line(2).contains("\u{e0b6}main\u{e0b4}"));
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
    let picking_log = Rc::new(RefCell::new(Some(PickerTarget::From)));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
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
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::From));

    // Clicking the now-selected row applies it (same as Enter)
    h.click(5, 2);
    h.force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::WorkingTree {
            from: "bbbbbbb".to_owned(),
            base: RangeBase::MergeBase
        }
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
            initial_picking: Some(PickerTarget::From),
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
        RevisionRange::WorkingTree {
            from: "ccccccc".to_owned(),
            base: RangeBase::MergeBase
        }
    );
}

#[test]
fn prefetched_vcs_paints_revision_picker_on_first_frame_without_blank_flash() {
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

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, limit| Ok(commits.iter().take(limit).cloned().collect()),
    ));
    vcs.prefetch_commits();

    let diff = Rc::new(ui::services::DiffService::fake(pool.clone(), |_| {
        Err("no files".to_owned())
    }));
    let syntax = Rc::new(ui::services::SyntaxService::new(pool.clone()));
    let watcher = Rc::new(ui::services::WatcherService::fake());

    let mut app = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: RevisionRange::WorkingTree {
                from: target_hash.as_str().to_owned(),
                base: RangeBase::Direct,
            },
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
    wait_pool(&pool, &mut app);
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
    app.press(key!(g)).press(key!(enter)).force_draw();
    let header_line = app.screen_line(0);
    assert!(
        header_line.contains("\u{f418} main ▾"),
        "expected RevisionHeader to update in 1 frame from warm cache: {header_line:?}"
    );
}

#[test]
fn right_side_shows_loading_commits_below_working_tree_while_first_batch_is_in_flight() {
    let commits = decorated_commits();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(fake_worktree_files(3)),
        move |_, limit| {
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
            initial_picking: Some(PickerTarget::To),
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
    wait_pool(&pool, &mut h);
    let ready_screen = h.screen().join("\n");
    assert!(!ready_screen.contains("Loading commits…"), "{ready_screen}");
    assert!(ready_screen.contains("⇅ main"), "{ready_screen}");
}

#[test]
fn deduplicates_branches_prioritizes_semver_tags_extracts_pr_and_cleans_authors() {
    let mut head = commit(
        "aa11223",
        &["bb22334"],
        "Merged PR 4201: [router] fix fallback route",
    );
    head.current = true;
    head.branches = vec!["main".to_owned(), "release/v1".to_owned()];
    head.remotes = vec!["origin/main".to_owned(), "origin/other".to_owned()];
    head.tags = vec!["@scope/pkg@1.0.0".to_owned(), "v1.4.2".to_owned()];
    head.author = "Montgomery, Alexandria (Vendor Corp)".to_owned();
    head.timestamp = 1_755_777_600; // 2025-08-21 12:00:00 UTC
    head.date = "2025-08-21".to_owned();

    let base = commit("bb22334", &[], "chore: init");
    let mut h = harness(vec![head, base], None, true, 140, 8);

    let line = h.screen_line(1);
    assert!(line.contains("\u{e0b6}⇅ main\u{e0b4}"), "{line:?}");
    assert!(line.contains("\u{e0b6}release/v1\u{e0b4}"), "{line:?}");
    assert!(line.contains("\u{e0b6}origin/other\u{e0b4}"), "{line:?}");
    assert!(line.contains("\u{e0b6}v1.4.2\u{e0b4}"), "{line:?}");
    assert!(
        line.contains("\u{e0b6}@scope/pkg@1.0.0\u{e0b4}"),
        "{line:?}"
    );
    assert!(
        line.find("v1.4.2").unwrap() < line.find("@scope/pkg@1.0.0").unwrap(),
        "semver tag must precede scoped tag: {line:?}"
    );
    assert!(line.contains("\u{e0b6}#4201\u{e0b4}"), "{line:?}");
    assert!(line.contains("[router] fix fallback route"), "{line:?}");
    assert!(!line.contains("Merged PR"), "{line:?}");
    assert!(
        line.contains("Alexandria …") || line.contains("Alexandria"),
        "{line:?}"
    );
    assert!(
        line.contains("2025-08-21") || line.contains("Aug 21, 25") || line.contains("21 Aug 25"),
        "{line:?}"
    );
    assert!(line.contains("aa11223"), "{line:?}");

    // Author OKLCH color matches non-selected commit dot color.
    h.press(key!(j)).force_draw();
    let line_after = h.screen_line(1);
    let dot_col = 1u16;
    let author_col = line_after[..line_after.find("Alexandria").unwrap()]
        .chars()
        .count() as u16;
    assert_eq!(
        h.style_at(dot_col, 1).fg,
        h.style_at(author_col, 1).fg,
        "graph dot and author column must share OKLCH color"
    );
}

#[test]
fn responsive_compact_tier_shows_initials_and_relative_age_without_hash() {
    let mut c = commit("aa11223", &[], "feat: compact layout");
    c.author = "Alice Chen".to_owned();
    c.timestamp = 1; // old timestamp -> relative age in years
    c.date = "2020-01-01".to_owned();

    let mut h = harness(vec![c], None, true, 60, 6);

    let line = h.screen_line(1);
    assert!(line.contains("AC "), "{line:?}");
    assert!(
        !line.contains("aa11223"),
        "hash must be hidden on compact tier: {line:?}"
    );
    assert!(line.contains("feat: compact layout"), "{line:?}");
}

#[test]
fn t_key_and_overflow_pill_click_toggle_inline_tag_drawer_with_continuous_pipes_and_esc_collapse() {
    let mut top = commit("aa11223", &["bb22334"], "release: multi-tag");
    top.current = true;
    top.branches = vec!["main".to_owned(), "develop".to_owned()];
    top.remotes = vec!["origin/main".to_owned()];
    top.tags = vec![
        "v1.0.0".to_owned(),
        "@pkg/a".to_owned(),
        "@pkg/b".to_owned(),
    ];

    let base = commit("bb22334", &[], "chore: base");
    let picking_log = Rc::new(RefCell::new(Some(PickerTarget::To)));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: Some(Rc::clone(&picking_log)),
        },
        50,
        20,
    );

    // Initially collapsed: row 3 is `top` (below Working tree + separator), row 4 is `base`.
    assert!(
        h.screen_line(3).contains("\u{e0b6}+4\u{e0b4}"),
        "{}",
        h.screen().join("\n")
    );
    assert!(
        h.screen_line(4).contains("chore: base"),
        "{}",
        h.screen().join("\n")
    );

    // Move from Working tree to `top`, then press `t` to expand drawer beneath `top`.
    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();
    let drawer = h.screen_line(4);
    assert!(
        drawer.starts_with(" \u{f5d1} "),
        "vertical graph pipe must continue across drawer: {drawer:?}"
    );
    assert!(drawer.contains("\u{e0b6}develop\u{e0b4}"), "{drawer:?}");
    assert!(drawer.contains("\u{e0b6}@pkg/a\u{e0b4}"), "{drawer:?}");
    assert!(drawer.contains("\u{e0b6}@pkg/b\u{e0b4}"), "{drawer:?}");
    assert!(
        h.screen_line(5).contains("chore: base"),
        "{}",
        h.screen().join("\n")
    );

    // `j` skips drawer lines and moves directly to `base` (row 5).
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!(j)).force_draw();
    assert_eq!(h.style_at(0, 5).bg, cursor_bg);

    // `Esc` collapses the drawer first without closing picking.
    h.press(key!(esc)).force_draw();
    assert!(
        h.screen_line(4).contains("chore: base"),
        "{}",
        h.screen().join("\n")
    );
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::To));

    // Clicking directly on `+3` pill expands without confirming/closing.
    let line3 = h.screen_line(3);
    let plus_col = line3[..line3.find("\u{e0b6}+4\u{e0b4}").unwrap()]
        .chars()
        .count() as u16
        + 1;
    h.click(plus_col, 3).force_draw();
    assert!(
        h.screen_line(4).contains("\u{e0b6}develop\u{e0b4}"),
        "{}",
        h.screen().join("\n")
    );
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::To));

    // Clicking on the drawer row collapses it without closing.
    h.click(6, 4).force_draw();
    assert!(
        h.screen_line(4).contains("chore: base"),
        "{}",
        h.screen().join("\n")
    );
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::To));
}

#[test]
fn wide_pane_preserves_full_long_branch_and_tag_capsules_without_truncation() {
    let mut c = commit(
        "aa11223",
        &[],
        "Merged PR 4201: [ui] preserve full branch and tag capsules when pane has room",
    );
    c.remotes = vec!["origin/feat/long-nested-topic-branch-for-capsules".to_owned()];
    c.tags = vec![
        "v2.14.0-rc.1".to_owned(),
        "@scope/pkg-a@1.0.0".to_owned(),
        "@scope/pkg-b@1.0.0".to_owned(),
    ];

    let mut h = harness(vec![c], None, true, 160, 6);
    let line = h.screen_line(1);
    assert!(
        line.contains("\u{e0b6}origin/feat/long-nested-topic-branch-for-capsules\u{e0b4}"),
        "long branch should not be truncated on wide pane: {line:?}"
    );
    assert!(
        line.contains("\u{e0b6}v2.14.0-rc.1\u{e0b4}"),
        "full tag should not be truncated on wide pane: {line:?}"
    );
    assert!(line.contains("\u{e0b6}+2\u{e0b4}"), "{line:?}");
    assert!(line.contains("\u{e0b6}#4201\u{e0b4}"), "{line:?}");
    assert!(line.contains("[ui] preserve full branch"), "{line:?}");
}

#[test]
fn capsules_render_rounded_on_truecolor_without_branch_drawing_and_bracketed_on_basic_theme() {
    let mut head = commit("aaaaaaa", &["bbbbbbb"], "feat: capsule rendering");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    head.tags = vec!["v1.0.0".to_owned()];
    let base = commit("bbbbbbb", &[], "chore: init");

    let mut rgb_no_branch = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![head.clone(), base.clone()]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: None,
        },
        100,
        8,
    );
    let rgb_line = rgb_no_branch.screen_line(1);
    assert!(rgb_line.contains("\u{e0b6}main\u{e0b4}"), "{rgb_line:?}");
    assert!(rgb_line.contains("\u{e0b6}v1.0.0\u{e0b4}"), "{rgb_line:?}");

    let mut basic = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![head, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::named("basic-dark").expect("basic-dark theme"),
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        8,
    );
    let basic_line = basic.screen_line(1);
    assert!(basic_line.contains("[main]"), "{basic_line:?}");
    assert!(basic_line.contains("[v1.0.0]"), "{basic_line:?}");
}

#[test]
fn expanded_ref_capsules_render_all_tags_without_row_cap_and_collapse_cleanly() {
    let mut top = commit("aa11223", &[], "release: many packages");
    top.branches = vec!["main".to_owned()];
    top.remotes = vec!["origin/main".to_owned()];
    top.tags = (1..=42)
        .map(|i| format!("@scope/pkg-{i:02}@1.0.0"))
        .collect();

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        110,
        20,
    );

    // Move to `top` (row 3) and press `t` to expand all 42 tags.
    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    let expanded = h.screen().join("\n");
    assert!(
        !expanded.contains("more"),
        "unexpected truncation pill: {expanded}"
    );
    for i in 1..=42 {
        let pill = format!("\u{e0b6}@scope/pkg-{i:02}@1.0.0\u{e0b4}");
        assert!(
            expanded.contains(&pill),
            "missing expanded tag pill {pill} in rendered output:\n{expanded}"
        );
    }

    // Verify > 8 expanded rows between `top` and `base`.
    let top_row = selected_row_containing(&mut h, "release: many packages").unwrap();
    let base_row = (0..20)
        .find(|&r| h.screen_line(r).contains("chore: base"))
        .expect("base commit should be visible");
    assert!(
        base_row - top_row - 1 > 8,
        "expected > 8 expanded rows, got {}",
        base_row - top_row - 1
    );

    // Clicking an expanded drawer row collapses the entire expanded block back to 1 row.
    h.click(6, top_row + 1).force_draw();
    assert!(
        h.screen_line(top_row + 1).contains("chore: base"),
        "expected `base` immediately below collapsed `top`:\n{}",
        h.screen().join("\n")
    );

    // Re-expand with `t` and collapse with `Esc`.
    h.press(key!(t)).force_draw();
    assert!(
        h.screen_line(top_row + 1)
            .contains("\u{e0b6}@scope/pkg-02@1.0.0\u{e0b4}"),
        "{}",
        h.screen().join("\n")
    );
    for r in (top_row + 1)..base_row {
        let row_text = h.screen_line(r);
        assert!(
            !row_text.contains("\u{e0b6}\u{21c5} main\u{e0b4}")
                && !row_text.contains("\u{e0b6}@scope/pkg-01@1.0.0\u{e0b4}"),
            "expanded row {r} must not duplicate inline capsules: {row_text:?}"
        );
    }
    h.press(key!(esc)).force_draw();
    assert!(
        h.screen_line(top_row + 1).contains("chore: base"),
        "expected `Esc` to collapse drawer back to 1 row:\n{}",
        h.screen().join("\n")
    );
}

#[test]
fn expanded_oversized_single_tag_capsule_fits_on_its_own_line_with_middle_ellipsis() {
    let long_tag = format!("@scope/{}-package@1.0.0", "very-long-name-".repeat(6));
    let mut top = commit("aa11223", &[], "release: oversized tag");
    top.branches = vec!["main".to_owned()];
    top.tags = vec!["v1.0.0".to_owned(), long_tag.clone()];

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        60,
        10,
    );

    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    // Row 4: truncated oversized overflow tag (not dropped by paint_expanded_line).
    let tag_row = h.screen_line(4);
    assert!(
        tag_row.contains("@scope/") && tag_row.contains("\u{2026}") && tag_row.contains("@1.0.0"),
        "oversized tag should be middle-ellipsized on its own expanded row, not dropped: {tag_row:?}"
    );
    assert!(
        h.screen_line(5).contains("chore: base"),
        "{}",
        h.screen().join("\n")
    );
}

#[test]
fn expanding_overflow_refs_does_not_duplicate_inline_branch_or_primary_tag() {
    let mut top = commit("aa11223", &["bb22334"], "release: v1.4.0");
    top.remotes = vec!["origin/release/v1.4.0".to_owned()];
    let mut tags = vec!["v1.4.0".to_owned()];
    tags.extend((1..=12).map(|i| format!("@scope/pkg-{i:02}@1.4.0")));
    top.tags = tags;

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        120,
        20,
    );

    let top_row = 3;
    let collapsed_row = h.screen_line(top_row);
    assert!(
        collapsed_row.contains("\u{e0b6}origin/release/v1.4.0\u{e0b4}")
            && collapsed_row.contains("\u{e0b6}v1.4.0\u{e0b4}")
            && collapsed_row.contains("\u{e0b6}@scope/pkg-01@1.4.0\u{e0b4}")
            && collapsed_row.contains("\u{e0b6}+11\u{e0b4}"),
        "expected inline branch, primary tag, first pkg tag, and +11 pill: {collapsed_row:?}"
    );

    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    // Row 0 keeps its inline pills but hides +11 when expanded.
    let expanded_top = h.screen_line(top_row);
    assert!(
        expanded_top.contains("\u{e0b6}origin/release/v1.4.0\u{e0b4}")
            && expanded_top.contains("\u{e0b6}v1.4.0\u{e0b4}")
            && expanded_top.contains("\u{e0b6}@scope/pkg-01@1.4.0\u{e0b4}")
            && !expanded_top.contains("\u{e0b6}+11\u{e0b4}"),
        "expected Row 0 to retain inline pills and hide +11 when expanded: {expanded_top:?}"
    );

    let base_row = (0..20)
        .find(|&r| h.screen_line(r).contains("chore: base"))
        .expect("base commit should be visible");
    let drawer_lines: Vec<String> = ((top_row + 1)..base_row)
        .map(|r| h.screen_line(r))
        .collect();
    let drawer_text = drawer_lines.join("\n");
    assert!(
        !drawer_text.contains("\u{e0b6}origin/release/v1.4.0\u{e0b4}"),
        "expanded drawer must not duplicate inline branch:\n{drawer_text}"
    );
    assert!(
        !drawer_text.contains("\u{e0b6}v1.4.0\u{e0b4}"),
        "expanded drawer must not duplicate inline primary tag:\n{drawer_text}"
    );
    assert!(
        !drawer_text.contains("\u{e0b6}@scope/pkg-01@1.4.0\u{e0b4}"),
        "expanded drawer must not duplicate inline pkg-01 tag:\n{drawer_text}"
    );
    for i in 2..=12 {
        let pill = format!("\u{e0b6}@scope/pkg-{i:02}@1.4.0\u{e0b4}");
        assert!(
            drawer_text.contains(&pill),
            "missing overflow pill {pill} in expanded drawer:\n{drawer_text}"
        );
    }
}

#[test]
fn toggle_refs_is_noop_when_commit_has_only_one_branch_and_one_tag() {
    let mut top = commit("aa11223", &["bb22334"], "release: single branch and tag");
    top.branches = vec!["main".to_owned()];
    top.tags = vec!["v1.4.0".to_owned()];

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        110,
        12,
    );

    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    assert!(
        h.screen_line(4).contains("chore: base"),
        "pressing t with 1 branch + 1 tag must not expand a duplicate row:\n{}",
        h.screen().join("\n")
    );
}

#[test]
fn regression_expanded_commit_entry_scrolls_header_off_top_without_pinning() {
    let mut c0 = commit("aaaa1111", &["bbbb2222"], "feat: many tags header");
    c0.tags = (1..=60).map(|i| format!("v0.9.{i}")).collect();
    let c1 = commit("bbbb2222", &["cccc3333"], "feat: second row");
    let c2 = commit("cccc3333", &["dddd4444"], "feat: third row");
    let c3 = commit("dddd4444", &["eeee5555"], "feat: fourth row");
    let c4 = commit("eeee5555", &[], "feat: fifth row");

    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![c0, c1, c2, c3, c4]),
            worktree_files: None,
            initial_range: RevisionRange::WorkingTree {
                from: "aaaa1111".to_owned(),
                base: RangeBase::Direct,
            },
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        90,
        8,
    );

    // Expand all 60 tags on c0 (`t`), then move down past c0 so c0's header scrolls off top.
    h.press(key!(t)).force_draw();
    assert!(h.screen().join("\n").contains("many tags header"));
    for _ in 0..4 {
        h.press(key!(j)).force_draw();
    }

    let after = h.screen().join("\n");
    assert!(
        !after.contains("many tags header"),
        "c0 header must scroll off the top instead of pinning at row 0: {after}"
    );
    assert!(
        after.contains("fifth row"),
        "expected fifth row visible: {after}"
    );
}

#[test]
fn wide_pane_renders_two_branches_and_tag_inline_without_overflow_badge() {
    let mut top = commit("aa11223", &["bb22334"], "feat: wide inline capsules");
    top.branches = vec!["fix/topic".to_owned()];
    top.remotes = vec!["origin/main".to_owned()];
    top.tags = vec!["v0.47.2".to_owned()];

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        130,
        10,
    );

    let row = h.screen_line(3);
    assert!(row.contains("\u{e0b6}fix/topic\u{e0b4}"), "{row:?}");
    assert!(row.contains("\u{e0b6}origin/main\u{e0b4}"), "{row:?}");
    assert!(row.contains("\u{e0b6}v0.47.2\u{e0b4}"), "{row:?}");
    assert!(
        !row.contains("+1"),
        "unexpected +1 badge on wide pane: {row:?}"
    );

    // Pressing t is a no-op because all capsules fit on row 0.
    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();
    assert!(
        h.screen_line(4).contains("chore: base"),
        "expected no expanded row when all capsules fit:\n{}",
        h.screen().join("\n")
    );
}

#[test]
fn expanded_continuation_rows_align_with_row_zero_text_x_and_highlight_when_selected() {
    // Merge commit on row 0 has 2 graph lanes (main + side), while pass-through row 1 has 1 lane.
    let mut merge = commit("aa11223", &["bb22334", "cc33445"], "Merge branch 'topic'");
    merge.current = true;
    merge.branches = vec!["main".to_owned()];
    merge.remotes = vec!["origin/feat/long-branch-name".to_owned()];
    merge.tags = vec![
        "v1.0.0".to_owned(),
        "v1.0.1-alpha.1".to_owned(),
        "v1.0.2-alpha.2".to_owned(),
    ];
    let side = commit("cc33445", &["bb22334"], "feat: side branch");
    let base = commit("bb22334", &[], "chore: base");

    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![merge, side, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        88,
        12,
    );

    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    let row0 = h.screen_line(3);
    let row1 = h.screen_line(4);
    assert!(
        !row0.contains("+1") && !row0.contains("+2") && !row0.contains("+3"),
        "overflow badge must disappear when expanded: {row0:?}"
    );
    let row0_capsule_x = row0.find("\u{e0b6}").expect("row 0 capsule").to_owned();
    let row1_capsule_x = row1.find("\u{e0b6}").expect("row 1 capsule").to_owned();
    let col0 = row0[..row0_capsule_x].chars().count();
    let col1 = row1[..row1_capsule_x].chars().count();
    assert_eq!(
        col0, col1,
        "expanded continuation row must align flush-left with row 0 capsules:\nrow0={row0:?}\nrow1={row1:?}"
    );
    assert_eq!(
        h.style_at(0, 4).bg,
        cursor_bg,
        "expanded continuation row of selected commit must use cursor_line background"
    );
}

#[test]
fn expanded_long_first_capsule_uses_full_budget_without_overflow_badge_penalty() {
    let mut top = commit("aa11223", &["bb22334"], "feat: long branch");
    top.branches = vec!["feat/long-branch-name-fits-now".to_owned()];
    top.tags = vec!["v1.0.0".to_owned()];

    let base = commit("bb22334", &[], "chore: base");
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(vec![top, base]),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        62,
        10,
    );

    let collapsed = h.screen_line(3);
    assert!(collapsed.contains("\u{e0b6}+1\u{e0b4}"), "{collapsed:?}");

    h.press(key!(j)).force_draw();
    h.press(key!(t)).force_draw();

    let expanded_row0 = h.screen_line(3);
    let expanded_row1 = h.screen_line(4);
    assert!(
        expanded_row0.contains("\u{e0b6}feat/long-branch-name-fits-now\u{e0b4}"),
        "expanded row 0 should recover space previously reserved for +1: {expanded_row0:?}"
    );
    assert!(!expanded_row0.contains("+1"), "{expanded_row0:?}");
    assert!(
        expanded_row1.contains("\u{e0b6}v1.0.0\u{e0b4}"),
        "{expanded_row1:?}"
    );
}

#[test]
fn picking_from_or_to_in_merge_base_mode_preserves_merge_base() {
    let mut head = commit("aaaa111", &["bbbb222"], "head commit");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    let commits = vec![
        head,
        commit("bbbb222", &["cccc333"], "middle commit"),
        commit("cccc333", &[], "root commit"),
    ];
    let range_log = Rc::new(RefCell::new(RevisionRange::Range {
        from: "bbbb222".to_owned(),
        to: "aaaa111".to_owned(),
        base: RangeBase::MergeBase,
    }));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits.clone()),
            worktree_files: None,
            initial_range: RevisionRange::Range {
                from: "bbbb222".to_owned(),
                to: "aaaa111".to_owned(),
                base: RangeBase::MergeBase,
            },
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        80,
        14,
    );

    // Move down from bbbb222 to cccc333 and press Enter -> preserves RangeBase::MergeBase.
    h.press(key!(down)).press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "cccc333".to_owned(),
            to: "aaaa111".to_owned(),
            base: RangeBase::MergeBase,
        }
    );

    // Now pick To = Working tree while in MergeBase mode -> WorkingTree preserves MergeBase.
    let wt_log = Rc::new(RefCell::new(RevisionRange::Range {
        from: "cccc333".to_owned(),
        to: "aaaa111".to_owned(),
        base: RangeBase::MergeBase,
    }));
    let mut h_to = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: Some(2),
            initial_range: RevisionRange::Range {
                from: "cccc333".to_owned(),
                to: "aaaa111".to_owned(),
                base: RangeBase::MergeBase,
            },
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&wt_log)),
            picking_log: None,
        },
        80,
        14,
    );
    h_to.press(key!(up)).press(key!(enter)).force_draw();
    assert_eq!(
        *wt_log.borrow(),
        RevisionRange::WorkingTree {
            from: "cccc333".to_owned(),
            base: RangeBase::MergeBase,
        }
    );
}

#[test]
fn picking_from_worktree_defaults_to_merge_base_and_subsequent_picks_preserve_direct_after_toggle()
{
    let mut head = commit("aaaa111", &["bbbb222"], "head commit");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    let commits = vec![
        head,
        commit("bbbb222", &["cccc333"], "middle commit"),
        commit("cccc333", &[], "root commit"),
    ];

    // 1. Starting from Worktree and picking From = bbbb222 defaults to MergeBase.
    let from_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h_from = mount_picker(
        PickerFixture {
            commits: Rc::new(commits.clone()),
            worktree_files: Some(1),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&from_log)),
            picking_log: None,
        },
        80,
        14,
    );
    h_from.press(key!(down)).press(key!(enter)).force_draw();
    assert_eq!(
        *from_log.borrow(),
        RevisionRange::WorkingTree {
            from: "bbbb222".to_owned(),
            base: RangeBase::MergeBase,
        }
    );

    // 2. Starting from Worktree and picking To = bbbb222 defaults to MergeBase.
    let to_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h_to = mount_picker(
        PickerFixture {
            commits: Rc::new(commits.clone()),
            worktree_files: Some(1),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&to_log)),
            picking_log: None,
        },
        80,
        14,
    );
    h_to.press(key!(down))
        .press(key!(down))
        .press(key!(enter))
        .force_draw();
    assert_eq!(
        *to_log.borrow(),
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "bbbb222".to_owned(),
            base: RangeBase::MergeBase,
        }
    );

    // 3. Once toggled to Direct, subsequent From/To picks preserve Direct.
    let direct_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h_direct = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: Some(1),
            initial_range: RevisionRange::Range {
                from: "aaaa111".to_owned(),
                to: "bbbb222".to_owned(),
                base: RangeBase::Direct,
            },
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: Some(Rc::clone(&direct_log)),
            picking_log: None,
        },
        80,
        14,
    );
    h_direct.press(key!(down)).press(key!(enter)).force_draw();
    assert_eq!(
        *direct_log.borrow(),
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "cccc333".to_owned(),
            base: RangeBase::Direct,
        }
    );
}
