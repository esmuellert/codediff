//! Tests for the `RevisionPicker` component.

use std::cell::RefCell;
use std::rc::Rc;

use std::path::Path;

use file_types::{CommitHash, File, RepoPath, Revs};
use loom::crokey::key;
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx, use_memo, use_state};
use ratatui::style::{Color, Modifier};
use ui::RevisionRange;
use ui::components::{Context, RevisionPicker, RevisionSide, Ui, UiProps};
use ui::services::VcsService;
use ui::{Commit, Theme};

fn commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().copied().map(CommitHash::new).collect(),
        current: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: subject.to_owned(),
        author: "Yanuo Ma".to_owned(),
        date: "2026-09-10".to_owned(),
    }
}

fn decorated_commits() -> Vec<Commit> {
    let mut head = commit("fb0d76c", &["91dba92"], "release: v0.29.0 [skip ci]");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    head.remotes = vec!["origin/main".to_owned()];
    head.tags = vec!["v0.29.0".to_owned()];
    head.author = "github-actions[bot]".to_owned();

    let merge = commit(
        "91dba92",
        &["3493f95", "f8b977f"],
        "refactor(ui): restore native scrollbind (#557)",
    );

    let mut topic = commit(
        "f8b977f",
        &["3493f95"],
        "feat: quick jump keys j k q in viewer",
    );
    topic.remotes = vec!["origin/feat/scrollbind".to_owned()];

    let mut tagged = commit("3493f95", &["89480e6"], "release: v0.28.4 [skip ci]");
    tagged.tags = vec!["v0.28.4".to_owned()];
    tagged.author = "github-actions[bot]".to_owned();

    let mut older_tag = commit("89480e6", &[], "release: v0.28.3 [skip ci]");
    older_tag.tags = vec!["v0.28.3".to_owned()];
    older_tag.author = "github-actions[bot]".to_owned();

    vec![head, merge, topic, tagged, older_tag]
}

fn fake_worktree_files(count: usize) -> Vec<File> {
    (1..=count)
        .map(|i| {
            File::unchanged_path(
                RepoPath::new(format!("src/file_{i}.rs"), Path::new("/repo")),
                Revs::worktree_against(CommitHash::new("base")),
            )
        })
        .collect()
}

mod support {
    pub mod fake_services;
}

#[component]
fn PickerHost(
    scope: &mut Scope,
    vcs: Rc<VcsService>,
    watcher: Rc<ui::services::WatcherService>,
    initial_range: RevisionRange,
    initial_picking: Option<RevisionSide>,
    theme: Theme,
    branch_drawing: bool,
    range_log: Option<Rc<RefCell<RevisionRange>>>,
    picking_log: Option<Rc<RefCell<Option<RevisionSide>>>>,
) -> Node {
    let init_range = initial_range.clone();
    let init_picking = *initial_picking;
    let (revision_range, set_revision_range) = use_state(scope, move || init_range);
    let (picking, set_picking) = use_state(scope, move || init_picking);
    if let Some(log) = range_log.as_ref() {
        *log.borrow_mut() = revision_range.clone();
    }
    if let Some(log) = picking_log.as_ref() {
        *log.borrow_mut() = picking;
    }
    let base = use_memo(scope, (), Context::default);
    let theme_val = *theme;
    let theme_rc = use_memo(scope, theme_val.name, move || theme_val);
    let mut ctx = (*base).clone();
    ctx.theme = theme_rc;
    ctx.branch_drawing = *branch_drawing;
    ctx.revision_range = revision_range;
    ctx.set_revision_range = Some(set_revision_range);
    ctx.picking = picking;
    ctx.set_picking = picking_log.is_some().then_some(set_picking);
    ctx.vcs = Some(Rc::clone(vcs));
    ctx.watcher = Some(Rc::clone(watcher));
    rsx! {
        Ui {
            value: ctx,
            RevisionPicker {}
        }
    }
}

struct PickerFixture {
    commits: Rc<Vec<Commit>>,
    worktree_files: Option<usize>,
    initial_range: RevisionRange,
    initial_picking: Option<RevisionSide>,
    theme: Theme,
    branch_drawing: bool,
    range_log: Option<Rc<RefCell<RevisionRange>>>,
    picking_log: Option<Rc<RefCell<Option<RevisionSide>>>>,
}

fn mount_picker(props: PickerFixture, width: u16, height: u16) -> Harness {
    let commits_vec = (*props.commits).clone();
    let files = props
        .worktree_files
        .map(fake_worktree_files)
        .unwrap_or_default();
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        move |_, _| Ok(files.clone()),
        move |_, _, limit| Ok(commits_vec.iter().take(limit).cloned().collect()),
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: props.initial_range,
            initial_picking: props.initial_picking,
            theme: props.theme,
            branch_drawing: props.branch_drawing,
            range_log: props.range_log,
            picking_log: props.picking_log,
        },
        width,
        height,
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    h
}

fn harness(
    commits: Vec<Commit>,
    worktree_summary: Option<&str>,
    branch_drawing: bool,
    width: u16,
    height: u16,
) -> Harness {
    let (worktree_files, initial_picking) = match worktree_summary {
        Some("changed · 6 files") => (Some(6), None),
        Some("changed · 1 file") => (Some(1), None),
        Some(_) => (Some(0), None),
        None => (None, Some(RevisionSide::Left)),
    };
    mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files,
            initial_range: RevisionRange::Worktree,
            initial_picking,
            theme: Theme::DARK,
            branch_drawing,
            range_log: None,
            picking_log: None,
        },
        width,
        height,
    )
}

fn press_text(h: &mut Harness, text: &str) {
    for ch in text.chars() {
        let combo =
            loom::crokey::KeyCombination::from(loom::crokey::crossterm::event::KeyCode::Char(ch));
        h.press(combo).force_draw();
    }
}

fn selected_row_containing(h: &mut Harness, needle: &str) -> Option<u16> {
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    let lines = h.screen();
    (0..lines.len() as u16)
        .find(|&y| lines[y as usize].contains(needle) && h.style_at(0, y).bg == cursor_bg)
}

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
fn search_filters_into_compact_flat_list_without_pipes_and_treats_j_k_q_as_query_text() {
    let mut h = harness(
        decorated_commits(),
        Some("changed · 6 files"),
        false,
        110,
        10,
    );

    // Click `[/] search` on the right side of header row 0 to open search.
    h.click(105, 0).force_draw();
    assert!(h.screen_line(0).ends_with("[Esc] close"));
    assert!(h.screen_line(1).contains("> Search revisions…"));
    // Empty query keeps Browse Mode continuous graph visible below search bar.
    assert!(h.screen_line(2).contains("Working tree"));
    assert!(h.screen_line(3).chars().all(|ch| ch == '─'));
    assert!(h.screen_line(5).contains("◎─╮"));

    // Type "v0.28" — distant commits #3 and #4 pack into rows 2 and 3 at 1-col left margin!
    press_text(&mut h, "v0.28");
    assert_eq!(h.screen_line(1), " > v0.28");
    let first_match = h.screen_line(2);
    let second_match = h.screen_line(3);
    assert!(first_match.starts_with(" tag: v0.28.4"), "{first_match:?}");
    assert!(
        second_match.starts_with(" tag: v0.28.3"),
        "{second_match:?}"
    );
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);
    assert_ne!(h.style_at(0, 3).bg, cursor_bg);
    assert!(!h.screen().join("\n").contains('›'));
    assert!(!h.screen().join("\n").contains("Working tree"));
    assert!(!h.screen().join("\n").contains("◎─╮"));

    // Clear via Backspace and type a query containing 'j', 'k', 'q' — must NOT quit or navigate!
    for _ in 0..5 {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "j k q");
    assert!(!h.exiting());
    assert_eq!(h.screen_line(1), " > j k q");
    assert!(h.screen_line(2).contains("quick jump keys j k q in viewer"));
    assert!(h.screen_line(3).is_empty());
}

#[test]
fn exiting_search_via_esc_or_backspace_restores_exact_browse_selection_and_scroll_offset() {
    let commits: Vec<Commit> = (0..40)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let mut c = commit(&hash, &[&parent], &format!("subject-{index:02}"));
            if index == 2 || index == 30 {
                c.tags = vec![format!("match-tag-{index:02}")];
            }
            c
        })
        .collect();

    let mut h = harness(commits, Some("changed · 6 files"), true, 100, 10);

    // Move down to commit #15 (candidate 16: Working tree is 0, commit #0..#15 are 1..=16).
    for _ in 0..16 {
        h.press(key!(j)).force_draw();
    }
    h.force_draw();

    let pre_search_row = selected_row_containing(&mut h, "subject-15")
        .expect("expected commit #15 selected before search");
    let pre_search_screen = h.screen();
    assert!(
        !pre_search_screen
            .iter()
            .any(|line| line.contains("Working tree")),
        "expected viewport scrolled past Working tree:\n{}",
        pre_search_screen.join("\n")
    );

    // Open `/` search, type "match-tag", move down in filtered list, then press Esc.
    h.press(key!('/')).force_draw();
    press_text(&mut h, "match-tag");
    h.force_draw();
    assert!(h.screen_line(2).contains("match-tag-02"));
    assert!(h.screen_line(3).contains("match-tag-30"));

    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!(down)).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);

    h.press(key!(esc)).force_draw().force_draw();
    assert_eq!(
        h.screen(),
        pre_search_screen,
        "Esc must restore exact viewport scroll offset"
    );
    assert_eq!(h.style_at(0, pre_search_row).bg, cursor_bg);

    // Now repeat and clear query via Backspace back to empty, then close search:
    h.press(key!('/')).force_draw();
    press_text(&mut h, "30");
    h.force_draw();
    assert!(h.screen_line(2).contains("subject-30"));

    // Backspace back to empty while search bar is still open -> Browse position already restored!
    h.press(key!(backspace)).force_draw();
    h.press(key!(backspace)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "subject-15").is_some(),
        "Backspace-to-empty must restore commit #15 in Browse mode:\n{}",
        h.screen().join("\n")
    );

    // Clicking `[Esc] close` closes the bar and matches pre_search_screen + cursor_line!
    h.click(95, 0).force_draw().force_draw();
    assert_eq!(h.screen(), pre_search_screen);
    assert_eq!(h.style_at(0, pre_search_row).bg, cursor_bg);
}

#[test]
fn cjk_query_backspace_enter_on_open_and_empty_no_matches_state() {
    let mut commits = decorated_commits();
    let mut cjk = commit("c7c7c7c", &[], "修复修订选择器搜索过滤 🦀");
    cjk.branches = vec!["功能/搜索".to_owned()];
    commits.push(cjk);

    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        100,
        10,
    );

    // Enter on initial row opens Rev::Worktree.
    h.press(key!(enter)).force_draw();
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);

    // Search with CJK + emoji, Backspace emoji + one CJK char safely on char boundaries, then Enter.
    h.press(key!('/')).force_draw();
    press_text(&mut h, "搜索过滤🦀");
    assert_eq!(h.screen_line(1), " > 搜索过滤🦀");
    assert_eq!(h.screen_line(2), " No revisions match.");

    // Backspace deletes '🦀' (4-byte UTF-8), then '滤' (3-byte UTF-8) -> "搜索过" matches!
    h.press(key!(backspace)).force_draw();
    assert_eq!(h.screen_line(1), " > 搜索过滤");
    assert!(h.screen_line(2).contains("修复修订选择器搜索过滤"));

    h.press(key!(backspace)).force_draw();
    assert_eq!(h.screen_line(1), " > 搜索过");
    h.press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Between("fb0d76c".to_owned(), "c7c7c7c".to_owned())
    );

    // Non-matching query renders " No revisions match." and Enter is a safe no-op.
    press_text(&mut h, "zzzz");
    assert_eq!(h.screen_line(2), " No revisions match.");
    h.press(key!(enter)).force_draw();
}

#[test]
fn matching_working_tree_and_commits_together_keeps_separator_between_them() {
    let mut commits = decorated_commits();
    commits[2].subject = "feat: working tree status badge".to_owned();

    let mut h = harness(commits, Some("changed · 6 files"), false, 100, 10);

    h.press(key!('/')).force_draw();
    press_text(&mut h, "working tree");

    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    assert!(h.screen_line(2).starts_with(" Working tree"));
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);
    assert!(h.screen_line(3).chars().all(|ch| ch == '─'));
    assert!(
        h.screen_line(4)
            .starts_with(" origin/feat/scrollbind  feat: working tree status badge"),
        "{:?}",
        h.screen_line(4)
    );
    assert_ne!(h.style_at(0, 4).bg, cursor_bg);

    // Clicking the separator (row 3: y=3 in component, local.y=1 in Scroll) does not change selection.
    h.click(10, 3).force_draw();
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);

    // Clicking the matching commit row (y=4) selects it.
    h.click(10, 4).force_draw();
    assert_eq!(h.style_at(0, 4).bg, cursor_bg);
    assert_ne!(h.style_at(0, 2).bg, cursor_bg);
}

#[test]
fn multi_key_bursts_in_a_single_frame_preserve_every_keystroke_and_navigation() {
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        100,
        10,
    );

    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;

    // Burst 1: rapid `j`, `j`, `j` in a single frame without intermediate draws.
    h.press(key!(j)).press(key!(j)).press(key!(j));
    h.force_draw().force_draw();
    assert_eq!(
        h.style_at(0, 5).bg,
        cursor_bg,
        "expected commit #2 selected after 3 rapid j presses:\n{}",
        h.screen().join("\n")
    );

    // Burst 2: pasting `"/v0.28"` in one crossterm poll batch without intermediate draws!
    for ch in "/v0.28".chars() {
        let combo =
            loom::crokey::KeyCombination::from(loom::crokey::crossterm::event::KeyCode::Char(ch));
        h.press(combo);
    }
    h.force_draw().force_draw();
    assert_eq!(h.screen_line(1), " > v0.28");
    assert!(h.screen_line(2).starts_with(" tag: v0.28.4"));
    assert!(h.screen_line(3).starts_with(" tag: v0.28.3"));
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);

    // Burst 3: appending `".3"` + `Enter` in one batch selects/opens 89480e6 (v0.28.3)!
    for ch in ".3".chars() {
        let combo =
            loom::crokey::KeyCombination::from(loom::crokey::crossterm::event::KeyCode::Char(ch));
        h.press(combo);
    }
    h.press(key!(enter));
    h.force_draw().force_draw();
    assert_eq!(h.screen_line(1), " > v0.28.3");
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Between("fb0d76c".to_owned(), "89480e6".to_owned())
    );

    // Burst 4: multiple Backspaces in a single batch (`".3"` removed -> back to `"v0.28"`),
    // followed by `Down` + `Enter` in the same batch!
    h.press(key!(backspace))
        .press(key!(backspace))
        .press(key!(down))
        .press(key!(enter));
    h.force_draw().force_draw();
    assert_eq!(h.screen_line(1), " > v0.28");
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Between("fb0d76c".to_owned(), "89480e6".to_owned())
    );

    // Burst 5: `Esc` + `q` in one batch closes search (restoring commit #2) and quits!
    h.press(key!(esc)).press(key!(q));
    h.force_draw();
    assert!(h.exiting());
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

    // Case 2: while `VcsService` is still in flight on frame 0, `RevisionPicker` renders only the quiet
    // header shell (no `"No commits"` flash), then mounts `PickerList` scrolled to commit #25 once ready.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(Some(release_rx));
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        |_, _| Ok(Vec::new()),
        move |_, _, limit| {
            if let Some(rx) = release_rx.lock().unwrap().take() {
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

    let _ = release_tx.send(());
    support::fake_services::wait_vcs(&vcs, &redraws, &mut async_h);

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
fn two_step_esc_exits_search_before_closing_picking_and_q_closes_without_exiting() {
    let picking_log = Rc::new(RefCell::new(Some(RevisionSide::Right)));

    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: Some(Rc::clone(&picking_log)),
        },
        110,
        10,
    );

    // Open search and type a query.
    h.press(key!('/')).force_draw();
    press_text(&mut h, "v0.28");
    assert_eq!(h.screen_line(1), " > v0.28");
    assert_eq!(*picking_log.borrow(), Some(RevisionSide::Right));

    // First `Esc`: closes search and restores browse mode; keeps `picking` open.
    h.press(key!(esc)).force_draw();
    assert!(h.screen_line(0).ends_with("[/] search"));
    assert!(h.screen_line(1).contains("Working tree"));
    assert_eq!(*picking_log.borrow(), Some(RevisionSide::Right));
    assert!(!h.exiting());

    // Second `Esc` in browse mode: clears `picking` without exiting the app.
    h.press(key!(esc)).force_draw();
    assert_eq!(*picking_log.borrow(), None);
    assert!(!h.exiting());

    // Pressing `q` in browse mode with `picking: Some(...)` also clears `picking` instead of `exit()`.
    let picking_log_q = Rc::new(RefCell::new(Some(RevisionSide::Left)));
    let mut h_q = mount_picker(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: Some(Rc::clone(&picking_log_q)),
        },
        110,
        10,
    );
    h_q.press(key!(q)).force_draw();
    assert_eq!(*picking_log_q.borrow(), None);
    assert!(!h_q.exiting());
}

fn graph_fixture_commits() -> Vec<Commit> {
    let mut head = commit("fb0d76c", &["91dba92"], "release: v0.29.0 [skip ci]");
    head.current = true;
    head.branches = vec!["main".to_owned(), "develop".to_owned()];
    head.remotes = vec!["origin/main".to_owned()];
    head.tags = vec!["v0.29.0".to_owned()];
    head.author = "github-actions[bot]".to_owned();

    let merge = commit(
        "91dba92",
        &["3493f95", "f8b977f"],
        "refactor(ui): restore native scrollbind (#557)",
    );

    let mut topic = commit(
        "f8b977f",
        &["3493f95"],
        "refactor(ui): restore native scrollbind",
    );
    topic.remotes = vec!["origin/feat/scrollbind".to_owned()];

    let mut detached = commit("3493f95", &[], "initial baseline commit");
    detached.current = true;

    vec![head, merge, topic, detached]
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
fn branch_drawing_and_box_drawing_modes_render_dag_curves_and_merge_glyphs() {
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;

    // BranchDrawing mode (row 0 is `git log`, rows 1..4 are commits when worktree_summary is None).
    let mut branch_h = harness(graph_fixture_commits(), None, true, 120, 7);
    let row1 = branch_h.screen_line(1);
    assert!(row1.starts_with(" \u{f5f6}"), "{row1:?}");
    assert_eq!(branch_h.style_at(0, 1).bg, cursor_bg);
    assert!(
        row1.contains("HEAD -> main · develop · origin/main · tag: v0.29.0"),
        "{row1:?}"
    );
    assert!(row1.contains("GitHub Actions"), "{row1:?}");
    assert!(row1.contains("09-10"), "{row1:?}");
    assert!(row1.contains("fb0d76c"), "{row1:?}");
    assert!(
        branch_h
            .screen_line(2)
            .starts_with(" \u{f605}\u{f5d0}\u{f5d7}")
    );
    assert!(branch_h.screen_line(3).starts_with(" \u{f5d1} \u{f5fa}"));
    let row4 = branch_h.screen_line(4);
    assert!(row4.starts_with(" \u{f600}\u{f5d0}\u{f5d9}"), "{row4:?}");
    assert!(row4.contains("HEAD  initial baseline commit"), "{row4:?}");

    // BoxDrawing fallback mode.
    let mut box_h = harness(graph_fixture_commits(), None, false, 120, 7);
    assert!(box_h.screen_line(1).starts_with(" ○"));
    assert_eq!(box_h.style_at(0, 1).bg, cursor_bg);
    assert_eq!(
        box_h.screen_line(2).chars().take(4).collect::<String>(),
        " ◎─╮"
    );
    assert_eq!(
        box_h.screen_line(3).chars().take(4).collect::<String>(),
        " │ ○"
    );
    assert_eq!(
        box_h.screen_line(4).chars().take(4).collect::<String>(),
        " ○─╯"
    );
}

#[test]
fn selecting_a_merge_commit_highlights_its_outgoing_pipes_in_both_modes() {
    for branch_drawing in [false, true] {
        let mut h = harness(graph_fixture_commits(), None, branch_drawing, 100, 7);

        // Row 0 is header; row 1 = head, row 2 = merge, row 3 = topic, row 4 = root.
        // Pipe lane 0 starts at x = 1 (1-column left margin).
        assert!(!h.style_at(1, 3).add_modifier.contains(Modifier::BOLD));

        h.press(key!(j)).force_draw();
        let highlight_fg = Theme::DARK.line_number_current.fg;
        for x in [1u16, 2, 3] {
            assert_eq!(h.style_at(x, 2).fg, highlight_fg, "row 2 col {x}");
            assert!(h.style_at(x, 2).add_modifier.contains(Modifier::BOLD));
        }
        assert_eq!(h.style_at(1, 3).fg, highlight_fg);
        assert!(h.style_at(1, 3).add_modifier.contains(Modifier::BOLD));
        assert_eq!(h.style_at(1, 4).fg, highlight_fg);
        assert!(h.style_at(1, 4).add_modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn ref_colours_and_lane_colours_never_emit_rgb_in_basic_themes() {
    for theme in Theme::ALL {
        for branch_drawing in [false, true] {
            let mut h = mount_picker(
                PickerFixture {
                    commits: Rc::new(graph_fixture_commits()),
                    worktree_files: Some(6),
                    initial_range: RevisionRange::Worktree,
                    initial_picking: None,
                    theme,
                    branch_drawing,
                    range_log: None,
                    picking_log: None,
                },
                120,
                12,
            );

            // Row 0: header, Row 1: Working tree, Row 2: separator, Row 3: first commit.
            let line3 = h.screen_line(3);
            let head_col = line3[..line3.find("HEAD -> main").unwrap()].chars().count() as u16;
            let branch_col = line3[..line3.find("develop").unwrap()].chars().count() as u16;
            let tag_col = line3[..line3.find("tag: v0.29.0").unwrap()].chars().count() as u16;

            assert_eq!(
                h.style_at(head_col, 3).fg,
                Some(theme.tree.heading),
                "{}",
                theme.name
            );
            assert_eq!(
                h.style_at(branch_col, 3).fg,
                Some(theme.tree.directory),
                "{}",
                theme.name
            );
            assert_eq!(
                h.style_at(tag_col, 3).fg,
                Some(theme.code.constant),
                "{}",
                theme.name
            );

            if theme.name.starts_with("basic-") {
                let cells = h.cells();
                for y in 0..8 {
                    for x in 0..120 {
                        let style = cells.cell((x, y)).unwrap().style();
                        assert!(
                            !matches!(style.fg, Some(Color::Rgb(..))),
                            "{} leaked RGB fg at ({x}, {y}): {style:?}",
                            theme.name
                        );
                        assert!(
                            !matches!(style.bg, Some(Color::Rgb(..))),
                            "{} leaked RGB bg at ({x}, {y}): {style:?}",
                            theme.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn start_and_end_keys_jump_across_eighty_virtualized_commits() {
    let commits: Vec<Commit> = (0..80)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            commit(&hash, &[&parent], &format!("subject-{index:02}"))
        })
        .collect();

    let mut h = harness(commits, Some("changed · 6 files"), true, 90, 10);
    assert!(h.screen().join("\n").contains("Working tree"));
    assert!(h.screen().join("\n").contains("subject-00"));
    assert!(!h.screen().join("\n").contains("subject-40"));

    h.press(key!('$')).force_draw().force_draw();
    let bottom = h.screen().join("\n");
    assert!(bottom.contains("subject-79"), "{bottom}");
    assert!(!bottom.contains("subject-00"), "{bottom}");

    h.press(key!('0')).force_draw().force_draw();
    let top = h.screen().join("\n");
    assert!(top.contains("Working tree"), "{top}");
    assert!(top.contains("subject-00"), "{top}");
}

#[test]
fn reloading_commits_preserves_selected_commit_by_hash_and_settles() {
    let shared_commits = std::sync::Arc::new(std::sync::Mutex::new(vec![
        commit("1111111", &["2222222"], "first"),
        commit("2222222", &[], "target"),
    ]));
    let shared_for_vcs = std::sync::Arc::clone(&shared_commits);
    let files = fake_worktree_files(6);
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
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
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);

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
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);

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

    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        |_, _| Ok(Vec::new()),
        move |_, _, limit| Ok(commits.iter().take(limit).cloned().collect()),
    ));
    let repo_path: Rc<Path> = Rc::from(Path::new("/repo"));
    vcs.warm_commits(&repo_path);

    let diff = Rc::new(ui::services::DiffService::fake(
        || {},
        |_| Err("no files".to_owned()),
    ));
    let syntax = Rc::new(ui::services::SyntaxService::start(|| {}));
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
    support::fake_services::wait_vcs(&vcs, &redraws, &mut app);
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
fn lazy_loads_five_hundred_commit_batches_at_four_hundred_waterline_without_jumping_scroll_or_selection()
 {
    let all_commits: Vec<Commit> = (0..1200)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let parents: Vec<&str> = if index + 1 < 1200 {
                vec![parent.as_str()]
            } else {
                Vec::new()
            };
            let mut c = commit(&hash, &parents, &format!("subject-{index:04}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            c
        })
        .collect();

    let requested_limits = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let limits_for_vcs = std::sync::Arc::clone(&requested_limits);
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        |_, _| Ok(Vec::new()),
        move |_, _, limit| {
            if limit != usize::MAX {
                limits_for_vcs.lock().unwrap().push(limit);
            }
            Ok(all_commits.iter().take(limit).cloned().collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        21, // header = 1 row -> viewport_rows = 20 (PageDown steps by 19 rows)
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);

    // Initial mount fetched exactly batch 1 (`skip=0, limit=501`).
    assert_eq!(*requested_limits.lock().unwrap(), vec![501]);
    assert!(selected_row_containing(&mut h, "subject-0000").is_some());

    // Step down 20 times with PageDown (20 * 19 = 380 -> selected = 380, viewport_bottom = 384 < 400):
    // still below the 400 waterline, so NO second batch has been requested yet!
    for _ in 0..20 {
        h.press(key!(pagedown)).force_draw();
    }
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(
        *requested_limits.lock().unwrap(),
        vec![501],
        "must not prefetch before reaching row 400"
    );
    assert!(selected_row_containing(&mut h, "subject-0380").is_some());

    // One more PageDown brings selected = 399 and after layout clamping viewport_bottom = 403 >= 400!
    // Two draws settle `keep_y_visible` -> `view.clamped_offset()` -> `use_effect` waterline trigger,
    // while preserving the exact selected commit (`subject-0399`) and viewport lines without any jump!
    h.press(key!(pagedown)).force_draw().force_draw();
    let screen_before_append = h.screen();
    let row_before_append = selected_row_containing(&mut h, "subject-0399")
        .expect("subject-0399 selected at waterline");

    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(*requested_limits.lock().unwrap(), vec![501, 1001]);
    assert_eq!(
        selected_row_containing(&mut h, "subject-0399"),
        Some(row_before_append),
        "appending batch 2 must keep selection on subject-0399 at the exact same screen row"
    );
    assert_eq!(
        h.screen(),
        screen_before_append,
        "appending batch 2 must not jump scroll offset"
    );

    // Continue paging down past row 900 (27 * 19 = 513 -> 399 + 513 = 912 >= 900):
    // triggers batch 3 (`skip=1000, limit=501` -> fake closure receives `1501`), returning the remaining 200 commits (`1000..1200`) and setting `has_more = false`.
    for _ in 0..27 {
        h.press(key!(pagedown)).force_draw();
    }
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(*requested_limits.lock().unwrap(), vec![501, 1001, 1501]);
    assert!(selected_row_containing(&mut h, "subject-0912").is_some());

    // Jump to the very end (`$`) -> reaches commit #1199 (`subject-1199`) and triggers NO further batch requests!
    h.press(key!('$')).force_draw().force_draw();
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(
        *requested_limits.lock().unwrap(),
        vec![501, 1001, 1501],
        "must stop requesting once returned batch <= 500"
    );
    assert!(selected_row_containing(&mut h, "subject-1199").is_some());
}

#[test]
fn page_and_half_page_keys_step_by_viewport_height_in_browse_and_search_modes() {
    let commits: Vec<Commit> = (0..60)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let mut c = commit(&hash, &[&parent], &format!("entry-{index:02}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            c
        })
        .collect();

    // Height = 11 -> Browse header = 1 row -> viewport_rows = 10 -> full page = 9, half page = 5.
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        90,
        11,
    );

    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    // PageDown (+9) -> entry-09
    h.press(key!(pagedown)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "entry-09").is_some(),
        "screen:
{}",
        h.screen().join(
            "
"
        )
    );

    // Ctrl-d (+5) -> entry-14
    h.press(key!(ctrl - d)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "entry-14").is_some(),
        "screen:
{}",
        h.screen().join(
            "
"
        )
    );

    // Ctrl-u (-5) -> entry-09
    h.press(key!(ctrl - u)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-09").is_some());

    // PageUp (-9) -> entry-00
    h.press(key!(pageup)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    // In `/` search mode: header = 2 rows -> viewport_rows = 9 -> full page = 8, half page = 4,
    // and Ctrl-d / Ctrl-u / PageDown / PageUp navigate without inserting into the search query!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "entry-");
    h.force_draw();
    assert_eq!(h.screen_line(1), " > entry-");
    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    h.press(key!(pagedown)).force_draw().force_draw();
    assert_eq!(h.screen_line(1), " > entry-");
    assert!(selected_row_containing(&mut h, "entry-08").is_some());

    h.press(key!(ctrl - d)).force_draw().force_draw();
    assert_eq!(h.screen_line(1), " > entry-");
    assert!(selected_row_containing(&mut h, "entry-12").is_some());

    h.press(key!(ctrl - u)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-08").is_some());

    h.press(key!(pageup)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-00").is_some());
}

#[test]
fn scope_toggle_via_r_key_and_header_click_switches_smart_and_all_refs_with_frame_zero_cache_and_preserves_anchor()
 {
    let mut head = commit("1111111", &["3333333"], "current feature head");
    head.current = true;
    head.branches = vec!["feat/scope".to_owned()];

    let mut stale = commit("2222222", &["3333333"], "stale release branch");
    stale.remotes = vec!["origin/release/old".to_owned()];

    let mut trunk = commit("3333333", &[], "shared trunk base");
    trunk.branches = vec!["main".to_owned()];

    let smart_commits = vec![head.clone(), trunk.clone()];
    let all_commits = vec![stale, head, trunk];

    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<ui::CommitScope>::new()));
    let calls_for_vcs = std::sync::Arc::clone(&calls);
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        |_, _| Ok(Vec::new()),
        move |_, scope, limit| {
            if limit != usize::MAX {
                calls_for_vcs.lock().unwrap().push(scope);
            }
            let source = match scope {
                ui::CommitScope::Smart => &smart_commits,
                ui::CommitScope::All => &all_commits,
            };
            Ok(source.iter().take(limit).cloned().collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: None,
        },
        100,
        8,
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);

    // Default scope is Smart (`[r] smart` shown in header, `stale release branch` absent).
    assert_eq!(*calls.lock().unwrap(), vec![ui::CommitScope::Smart]);
    let header0 = h.screen_line(0);
    assert!(header0.contains("[r] smart"), "{header0:?}");
    assert!(header0.ends_with("[/] search"), "{header0:?}");
    assert!(!h.screen().join("\n").contains("stale release branch"));
    assert!(selected_row_containing(&mut h, "current feature head").is_some());

    // Select `shared trunk base` and press `r` -> switches to All refs, keeping `shared trunk base` selected!
    h.press(key!(j)).force_draw();
    assert!(selected_row_containing(&mut h, "shared trunk base").is_some());

    h.press(key!(r)).force_draw();
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All]
    );
    assert!(h.screen_line(0).contains("[r] all refs"));
    assert!(h.screen().join("\n").contains("stale release branch"));
    assert!(
        selected_row_containing(&mut h, "shared trunk base").is_some(),
        "anchor must stay on shared trunk base across scope switch:\n{}",
        h.screen().join("\n")
    );

    // Move up to `stale release branch` (only in All refs), then click `[r] all refs` in header:
    // Smart first page is already cached in `FirstPageCache`, so it updates synchronously on Frame 0
    // without calling the worker again, and falls back cleanly to row 0 (`current feature head`)!
    h.press(key!('0')).force_draw();
    assert!(selected_row_containing(&mut h, "stale release branch").is_some());

    let toggle_col = h.screen_line(0).find("[r] all refs").unwrap() as u16 + 2;
    h.click(toggle_col, 0).force_draw();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All],
        "switching back to Smart must hit FirstPageCache in 0ms without re-querying worker"
    );
    assert!(h.screen_line(0).contains("[r] smart"));
    assert!(!h.screen().join("\n").contains("stale release branch"));
    assert!(selected_row_containing(&mut h, "current feature head").is_some());

    // Pressing `r` again ALSO hits `FirstPageCache` for `All` synchronously on Frame 0!
    h.press(key!(r)).force_draw();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All],
        "switching back to All must also hit FirstPageCache in 0ms"
    );
    assert!(h.screen_line(0).contains("[r] all refs"));
    assert!(h.screen().join("\n").contains("stale release branch"));

    // While typing in `/` search mode, `r` types `'r'` into query rather than toggling scope!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "release");
    assert_eq!(h.screen_line(1), " > release");
    assert!(h.screen_line(2).contains("stale release branch"));
    h.press(key!(esc)).force_draw();
    assert!(h.screen_line(0).contains("[r] all refs"));
}

#[test]
fn slash_search_finds_distant_tags_branches_and_commits_outside_smart_scope_and_esc_restores_browse_offset()
 {
    // Build 700 trunk commits (exceeding Smart's 500-commit first page) plus an unmerged branch
    // and an ancient tag at commit #680 outside Smart's loaded page.
    let smart_history: Vec<Commit> = (0..700)
        .map(|index| {
            let hash = format!("a{index:06x}");
            let parent = format!("a{:06x}", index + 1);
            let parents: Vec<&str> = if index + 1 < 700 {
                vec![parent.as_str()]
            } else {
                Vec::new()
            };
            let mut c = commit(&hash, &parents, &format!("trunk-{index:04}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            if index == 680 {
                c.tags = vec!["v0.1.0-ancient".to_owned()];
                c.subject = "ancient tagged milestone".to_owned();
            }
            if index == 695 {
                c.author = "Ada Lovelace".to_owned();
                c.subject = "deep analytical engine commit".to_owned();
            }
            c
        })
        .collect();

    let mut unmerged = commit("b999999", &["a000010"], "unmerged side experiment");
    unmerged.remotes = vec!["origin/feat/unmerged- experiment".replace(' ', "")];

    let mut full_repo_history = vec![unmerged];
    full_repo_history.append(&mut smart_history.clone());

    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::fake(
        move || {
            let _ = redraw_tx.send(());
        },
        |_, _| Ok(fake_worktree_files(2)),
        move |_, scope, limit| {
            let source = match scope {
                ui::CommitScope::Smart => &smart_history,
                ui::CommitScope::All => &full_repo_history,
            };
            Ok(source.iter().take(limit).cloned().collect())
        },
    ));
    let repo_path: Rc<Path> = Rc::from(Path::new("/repo"));
    vcs.warm_commits(&repo_path);

    let watcher = Rc::new(ui::services::WatcherService::fake());
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Right),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        110,
        10,
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);

    // Scroll down in Smart browse mode to commit #18 (`trunk-0018`) before opening search.
    for _ in 0..19 {
        h.press(key!(j)).force_draw();
    }
    h.force_draw();
    let pre_search_row =
        selected_row_containing(&mut h, "trunk-0018").expect("trunk-0018 selected");
    let pre_search_screen = h.screen();

    // 1. Preloaded `list_refs` matches `v0.1.0-ancient` (at index 680 > 500) in 0ms on the very
    //    first frame after typing — without waiting for any background worker!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "v0.1.0-ancient");
    assert!(
        h.screen_line(2).contains("tag: v0.1.0-ancient"),
        "expected 0ms synchronous ref match from preloaded list_refs:\n{}",
        h.screen().join("\n")
    );
    // Also matches unmerged remote branch outside Smart scope in 0ms!
    for _ in 0.."v0.1.0-ancient".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "unmerged-experiment");
    assert!(
        h.screen_line(2).contains("origin/feat/unmerged-experiment"),
        "expected unmerged remote ref outside Smart scope in 0ms:\n{}",
        h.screen().join("\n")
    );

    // 2. Searching by author (`lovelace`) finds commit #695 via full-repo `search_commits`, and
    //    pressing Enter on that search-only commit applies its revision cleanly!
    for _ in 0.."unmerged-experiment".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "lovelace");
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert!(
        h.screen_line(2).contains("deep analytical engine commit"),
        "expected full-repo author search result beyond page 1:\n{}",
        h.screen().join("\n")
    );
    h.press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Between("a000000".to_owned(), format!("a{:06x}", 695))
    );

    // 3. Pressing `Esc` restores the exact prior Smart browse scroll offset and selected commit!
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!(esc)).force_draw().force_draw();
    assert_eq!(h.screen(), pre_search_screen);
    assert_eq!(h.style_at(0, pre_search_row).bg, cursor_bg);
}

#[test]
fn slash_search_with_real_vcs_preserves_commit_body_and_author_email_hits_without_flashing_stale_rows()
 {
    use std::process::Command;

    let repo_dir = tempfile::tempdir().expect("temp git repo");
    let git = |args: &[&str], name: &str, email: &str| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo_dir.path())
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_AUTHOR_DATE", "2026-06-01T00:00:00Z")
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email)
            .env("GIT_COMMITTER_DATE", "2026-06-01T00:00:00Z")
            .output()
            .expect("running git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    git(&["init", "-q", "-b", "main"], "Bot", "bot@example.com");
    git(
        &["config", "core.autocrlf", "false"],
        "Bot",
        "bot@example.com",
    );

    std::fs::write(repo_dir.path().join("a.txt"), "one\n").unwrap();
    git(&["add", "-A"], "Plain Name", "security-team@corp.internal");
    git(
        &[
            "commit",
            "-qm",
            "chore: routine cleanup\n\nFixes incident ticket INC-94821 in production.",
        ],
        "Plain Name",
        "security-team@corp.internal",
    );

    std::fs::write(repo_dir.path().join("a.txt"), "two\n").unwrap();
    git(&["add", "-A"], "Bot", "bot@example.com");
    git(
        &["commit", "-qm", "feat: latest head"],
        "Bot",
        "bot@example.com",
    );

    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(VcsService::start(move || {
        let _ = redraw_tx.send(());
    }));
    #[component]
    fn RealRepoPickerHost(scope: &mut Scope, repo: Rc<Path>, vcs: Rc<VcsService>) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    repo: Rc::clone(repo),
                    picking: Some(RevisionSide::Left),
                    vcs: Some(Rc::clone(vcs)),
                    ..Context::default()
                },
                RevisionPicker {}
            }
        }
    }

    let repo_rc: Rc<Path> = Rc::from(repo_dir.path());

    let mut h = Harness::new::<RealRepoPickerHost>(
        RealRepoPickerHostProps {
            repo: repo_rc,
            vcs: Rc::clone(&vcs),
        },
        100,
        8,
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert!(h.screen().join("\n").contains("feat: latest head"));

    // 1. Search by commit BODY token (`INC-94821`) that is NOT in subject, author name, date, or refs!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "INC-94821");
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert!(
        h.screen_line(2).contains("chore: routine cleanup"),
        "commit body match from git log --grep must survive into RevisionPicker:\n{}",
        h.screen().join("\n")
    );

    // Immediately typing a non-matching suffix (`Z`) enters the 80ms debounce window while
    // `searched_commits` still holds the prior `INC-94821` result — stale body-only row must NOT
    // flash while debouncing!
    press_text(&mut h, "Z");
    assert!(
        !h.screen().join("\n").contains("chore: routine cleanup"),
        "stale body-only result must be filtered out during debounce window:\n{}",
        h.screen().join("\n")
    );
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(h.screen_line(2), " No revisions match.");

    // 2. Search by author `<email>` (`security-team@corp.internal`) that is NOT in `commit.author` (`Plain Name`)!
    for _ in 0.."INC-94821Z".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "security-team@corp");
    support::fake_services::wait_vcs(&vcs, &redraws, &mut h);
    assert!(
        h.screen_line(2).contains("chore: routine cleanup"),
        "author email match from git log --author must survive into RevisionPicker:\n{}",
        h.screen().join("\n")
    );
}

#[test]
fn pagination_boundary_row_renders_trailing_fade_stub_without_becoming_selectable() {
    let commits = vec![
        {
            let mut c = commit("aaaaaaa", &["bbbbbbb", "ccccccc"], "top merge");
            c.current = true;
            c.branches = vec!["main".to_owned()];
            c
        },
        commit("ccccccc", &["unloaded_side"], "side tip"),
        commit("bbbbbbb", &["unloaded_trunk"], "trunk step"),
    ];
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        90,
        8,
    );

    // Row 0 = header; rows 1..=3 = 3 commits; row 4 = non-selectable trailing fade row (\u{f5d4}).
    let boundary_line = h.screen_line(4);
    assert!(
        boundary_line.starts_with(" \u{f5d4} \u{f5d4}"),
        "expected trailing boundary fade stubs on row 4, got: {boundary_line:?}"
    );

    // `$` jumps to the last real commit (row 3), never to the boundary row (row 4).
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!('$')).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    assert_ne!(h.style_at(0, 4).bg, cursor_bg);

    // Pressing `j` at the bottom and clicking the boundary row (y = 4) both keep row 3 selected!
    h.press(key!(j)).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    h.click(2, 4).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
}

#[test]
fn terminal_resize_dynamically_adapts_long_edge_fade_threshold_to_viewport_height() {
    // Build a side branch `side_tip` (commit index 1) whose parent `ancient` sits at commit
    // index 41 (delta = 40 rows: > 30 default threshold, <= 50 tall viewport height).
    let mut commits = Vec::new();
    let mut c0 = commit("c000000", &["c000001", "side_tp"], "merge side_tp");
    c0.current = true;
    c0.branches = vec!["main".to_owned()];
    commits.push(c0);
    commits.push(commit("side_tp", &["ancient"], "side branch tip"));

    for i in 1..40 {
        let cur = format!("c{i:06}");
        let next = if i + 1 < 40 {
            format!("c{:06}", i + 1)
        } else {
            "ancient".to_owned()
        };
        commits.push(commit(&cur, &[&next], &format!("trunk-{i:02}")));
    }
    commits.push(commit("ancient", &[], "fork base"));

    // Start at height = 16 -> `long_edge_threshold = max(16, 30) = 30`.
    // Since `delta = 40 > 30`, `side_tp` (screen row 2) elides on screen row 3 (`c000001`) via `\u{f5d4}`!
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(RevisionSide::Left),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        90,
        16,
    );
    h.force_draw();
    let short_row3 = h.screen_line(3);
    assert!(
        short_row3.contains('\u{f5d4}'),
        "expected fade-down U+F5D4 when span (40) > viewport threshold (30): {short_row3:?}"
    );
    assert!(
        !h.screen_line(4).contains(" \u{f5d1} \u{f5d1}"),
        "intermediate row 4 should have freed the elided side lane: {:?}",
        h.screen_line(4)
    );

    // Resize taller to height = 50 -> `use_measure` updates `size.height = 50`, raising
    // `long_edge_threshold = 50 >= 40` so the entire 40-row edge fits on screen as a solid pipe!
    h.resize(90, 50).force_draw().force_draw();
    let tall_row3 = h.screen_line(3);
    assert!(
        !tall_row3.contains('\u{f5d4}'),
        "expected solid pipe (no U+F5D4) after resizing taller to 50 rows: {tall_row3:?}"
    );
    assert!(
        tall_row3.starts_with(" \u{f5fa} \u{f5d1}"),
        "expected continuous trunk + solid side pipe on row 3: {tall_row3:?}"
    );

    // Resize back down to height = 20 -> `long_edge_threshold` drops back to `30 < 40`,
    // immediately restoring the `\u{f5d4}` fade-out stub!
    h.resize(90, 20).force_draw().force_draw();
    assert!(
        h.screen_line(3).contains('\u{f5d4}'),
        "expected U+F5D4 fade-down restored on shrink to 20 rows: {:?}",
        h.screen_line(3)
    );
}

#[test]
fn per_row_tight_layout_and_one_third_width_cap_rescue_clipped_commit_and_merge_dots() {
    // 8-parent octopus merge so active lanes reach lane 7, plus a merge and a single commit
    // positioned beyond the 1/3 width cap on a narrow 30-column picker (`30 / 3 = 10` cols -> 5 cells -> `pipe_limit = 4`).
    let mut head = commit(
        "head000",
        &["trunk01", "b1", "b2", "b3", "b4", "b5", "b6", "b7"],
        "octopus merge on trunk",
    );
    head.current = true;
    head.branches = vec!["main".to_owned()];

    let b6_merge = commit("b6merge", &["base000", "b7"], "nested side merge");
    let b5_single = commit("b5singl", &["base000"], "deep side commit");
    let b4 = commit("b400000", &["base000"], "b4");
    let b3 = commit("b300000", &["base000"], "b3");
    let b2 = commit("b200000", &["base000"], "b2");
    let b1 = commit("b100000", &["base000"], "b1");
    let b7 = commit("b700000", &["base000"], "b7");
    let trunk01 = commit("trunk01", &["base000"], "trunk step");
    let base000 = commit("base000", &[], "shared root");

    // 1. Wide 120-col picker with Working tree: Working tree stays pinned at left margin (` \u{f5ee} Working tree`),
    //    and a 1-lane row above a wide merge starts its text at col 3 (` \u{f5f6} HEAD -> main`), NOT padded to max lanes!
    let mut linear_top = commit("top0000", &["head000"], "top linear commit");
    linear_top.current = true;
    linear_top.branches = vec!["main".to_owned()];
    head.current = false;
    head.branches.clear();

    let all_commits = vec![
        linear_top, head, b6_merge, b5_single, b4, b3, b2, b1, b7, trunk01, base000,
    ];

    let mut wide_h = harness(
        all_commits.clone(),
        Some("changed · 6 files"),
        true,
        120,
        12,
    );
    let wt_line = wide_h.screen_line(1);
    assert!(
        wt_line.starts_with(" \u{f5ee} Working tree  changed · 6 files"),
        "Working tree must align cleanly at left margin: {wt_line:?}"
    );
    let row0_commit = wide_h.screen_line(3);
    assert!(
        row0_commit.starts_with(" \u{f5f6} HEAD -> main  top linear commit"),
        "1-lane row must start text 1 space after its own graph cell: {row0_commit:?}"
    );

    // 2. Narrow 30-col picker (`30 / 3 = 10` graph cols -> 5 cells max):
    //    - BranchDrawing rescues clipped merge (`\u{f5d2}\u{f5f3}`) and single commit (`\u{f5d2}\u{f5f2}`)
    //    - BoxDrawing rescues clipped merge (`┈◎`) and single commit (`┈○`)
    //    - Subjects remain readable on the remaining 2/3 of the row!
    let mut narrow_branch = harness(all_commits.clone(), None, true, 30, 8);
    let nb_octo = narrow_branch.screen_line(2); // `head000` (lane 0 merge, pipes overflow right)
    let nb_merge = narrow_branch.screen_line(3); // `b6merge` (clipped merge -> `\u{f5d2}\u{f5f3}`)
    let nb_single = narrow_branch.screen_line(4); // `b5singl` (clipped commit -> `\u{f5d2}\u{f5f2}`)
    assert!(
        nb_octo.contains('\u{f5d2}') && nb_octo.contains("octopus"),
        "expected rightward fade + readable subject on octopus row: {nb_octo:?}"
    );
    assert!(
        nb_merge.contains("\u{f5d2}\u{f5f3}") && nb_merge.contains("nested"),
        "expected rescued outline merge ring + readable subject: {nb_merge:?}"
    );
    assert!(
        nb_single.contains("\u{f5d2}\u{f5f2}") && nb_single.contains("deep"),
        "expected rescued filled commit dot + readable subject: {nb_single:?}"
    );

    let mut narrow_box = harness(all_commits, Some("changed · 1 file"), false, 30, 9);
    assert!(
        narrow_box.screen_line(1).starts_with(" ◌ Working tree"),
        "BoxDrawing Working tree must use left-margin marker: {:?}",
        narrow_box.screen_line(1)
    );
    let nx_merge = narrow_box.screen_line(5); // `b6merge`
    let nx_single = narrow_box.screen_line(6); // `b5singl`
    assert!(
        nx_merge.contains("┈◎") && nx_merge.contains("nested"),
        "expected BoxDrawing rescued merge ring `┈◎`: {nx_merge:?}"
    );
    assert!(
        nx_single.contains("┈○") && nx_single.contains("deep"),
        "expected BoxDrawing rescued commit dot `┈○`: {nx_single:?}"
    );
}
