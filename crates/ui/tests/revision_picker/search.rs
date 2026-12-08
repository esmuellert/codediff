use std::cell::RefCell;
use std::rc::Rc;

use loom::crokey::key;
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx};
use ui::components::{Context, PickerTarget, RevisionPicker, RevisionPickerProps, Ui, UiProps};
use ui::services::{VcsService, WorkPool};
use ui::{Commit, Theme};
use ui::{RangeBase, RevisionRange};

use crate::common::{
    PickerFixture, PickerHost, PickerHostProps, commit, decorated_commits, fake_worktree_files,
    harness, mount_picker, mount_picker_with_pool, press_text, selected_row_containing, wait_pool,
};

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
    assert!(h.screen_line(0).ends_with("\u{e0b6}Esc close\u{e0b4}"));
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} ▏Search revisions…")
    );
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    // Empty query keeps Browse Mode continuous graph visible below search bar.
    assert!(h.screen_line(2).contains("Working tree"));
    assert!(h.screen_line(3).chars().all(|ch| ch == '─'));
    assert!(h.screen_line(5).contains("◎─╮"));

    // Type "v0.28" — distant commits #3 and #4 pack into rows 2 and 3 at 1-col left margin!
    press_text(&mut h, "v0.28");
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    let first_match = h.screen_line(2);
    let second_match = h.screen_line(3);
    assert!(
        first_match.starts_with(" \u{e0b6}v0.28.4\u{e0b4}"),
        "{first_match:?}"
    );
    assert!(
        second_match.starts_with(" \u{e0b6}v0.28.3\u{e0b4}"),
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
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} j k q▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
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
    let (mut h, pool) = mount_picker_with_pool(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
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
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} 搜索过滤🦀▏")
    );
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    // While background search may still be in flight or just settled, wait for pool before asserting final empty state.
    wait_pool(&pool, &mut h);
    assert_eq!(h.screen_line(2), " No revisions match.");

    // Backspace deletes '🦀' (4-byte UTF-8), then '滤' (3-byte UTF-8) -> "搜索过" matches!
    h.press(key!(backspace)).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} 搜索过滤▏"));
    assert!(h.screen_line(2).contains("修复修订选择器搜索过滤"));

    h.press(key!(backspace)).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} 搜索过▏"));
    // First Enter locks the query, second Enter confirms the selected revision.
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} 搜索过 "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);
    h.press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "c7c7c7c".to_owned(),
            base: RangeBase::MergeBase
        }
    );

    // Re-enter editing, append non-matching suffix -> wait for search to settle -> " No revisions match.", Enter locks cleanly.
    h.press(key!('/')).force_draw();
    press_text(&mut h, "zzzz");
    wait_pool(&pool, &mut h);
    assert_eq!(h.screen_line(2), " No revisions match.");
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} 搜索过zzzz ")
    );
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(h.screen_line(2), " No revisions match.");
    // Second Enter on empty locked list is a safe no-op.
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
            .contains("scrollbind\u{e0b4} feat: working tree status badge"),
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
    let (mut h, pool) = mount_picker_with_pool(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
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
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert!(h.screen_line(2).starts_with(" \u{e0b6}v0.28.4\u{e0b4}"));
    assert!(h.screen_line(3).starts_with(" \u{e0b6}v0.28.3\u{e0b4}"));
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);

    // Burst 3: appending `".3"` + `Enter` locks `"v0.28.3"`, then `Enter` opens 89480e6 (v0.28.3)!
    for ch in ".3".chars() {
        let combo =
            loom::crokey::KeyCombination::from(loom::crokey::crossterm::event::KeyCode::Char(ch));
        h.press(combo);
    }
    h.press(key!(enter));
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28.3 "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);

    h.press(key!(enter)).force_draw().force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "89480e6".to_owned(),
            base: RangeBase::MergeBase
        }
    );

    // Burst 4: `/` re-enters Editing, two Backspaces -> `"v0.28"`, `Down` + `Enter` (lock) + `Enter` (open)!
    h.press(key!('/'))
        .press(key!(backspace))
        .press(key!(backspace))
        .press(key!(down))
        .press(key!(enter))
        .press(key!(enter));
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28 "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "89480e6".to_owned(),
            base: RangeBase::MergeBase
        }
    );

    // Burst 5: `Esc` + `q` in one batch closes search (restoring commit #2) and quits!
    h.press(key!(esc)).press(key!(q));
    h.force_draw();
    assert!(h.exiting());
}

#[test]
fn two_step_esc_exits_search_before_closing_picking_and_q_closes_without_exiting() {
    let picking_log = Rc::new(RefCell::new(Some(PickerTarget::To)));

    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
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
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::To));

    // First `Esc`: closes search and restores browse mode; keeps `picking` open.
    h.press(key!(esc)).force_draw();
    assert!(h.screen_line(0).ends_with("\u{e0b6}/ search\u{e0b4}"));
    assert!(h.screen_line(1).contains("Working tree"));
    assert_eq!(*picking_log.borrow(), Some(PickerTarget::To));
    assert!(!h.exiting());

    // Second `Esc` in browse mode: clears `picking` without exiting the app.
    h.press(key!(esc)).force_draw();
    assert_eq!(*picking_log.borrow(), None);
    assert!(!h.exiting());

    // Pressing `q` in browse mode with `picking: Some(...)` also clears `picking` instead of `exit()`.
    let picking_log_q = Rc::new(RefCell::new(Some(PickerTarget::From)));
    let mut h_q = mount_picker(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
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
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |scope, limit| {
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
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: None,
        },
        100,
        8,
    );
    wait_pool(&pool, &mut h);

    // Default scope is Smart (`[r] smart` shown in header, `stale release branch` absent).
    assert_eq!(*calls.lock().unwrap(), vec![ui::CommitScope::Smart]);
    let header0 = h.screen_line(0);
    assert!(header0.contains("\u{e0b6}r smart\u{e0b4}"), "{header0:?}");
    let assert_neutral_scope_pill = |h: &mut Harness, needle: &str| {
        let line = h.screen_line(0);
        let byte_idx = line.find(needle).unwrap();
        let pill_col = line[..byte_idx].chars().count() as u16;
        let neutral_bg = Theme::DARK.surface.bg.unwrap();
        let cells = h.cells();
        let prefix_cell = cells.cell((pill_col + 1, 0)).unwrap();
        let label_cell = cells.cell((pill_col + 3, 0)).unwrap();
        assert_eq!(prefix_cell.fg, Theme::DARK.change.modified);
        assert_eq!(prefix_cell.bg, neutral_bg);
        assert_eq!(label_cell.fg, Theme::DARK.tree.name);
        assert_eq!(label_cell.bg, neutral_bg);
    };
    assert_neutral_scope_pill(&mut h, "\u{e0b6}r smart\u{e0b4}");
    assert!(header0.ends_with("\u{e0b6}/ search\u{e0b4}"), "{header0:?}");
    assert!(!h.screen().join("\n").contains("stale release branch"));
    assert!(selected_row_containing(&mut h, "current feature head").is_some());

    // Select `shared trunk base` and press `r` -> switches to All refs, keeping `shared trunk base` selected!
    h.press(key!(j)).force_draw();
    assert!(selected_row_containing(&mut h, "shared trunk base").is_some());

    h.press(key!(r)).force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All]
    );
    assert!(h.screen_line(0).contains("\u{e0b6}r all refs\u{e0b4}"));
    assert_neutral_scope_pill(&mut h, "\u{e0b6}r all refs\u{e0b4}");
    assert!(h.screen().join("\n").contains("stale release branch"));
    assert!(
        selected_row_containing(&mut h, "shared trunk base").is_some(),
        "anchor must stay on shared trunk base across scope switch:\n{}",
        h.screen().join("\n")
    );

    // Move up to `stale release branch` (only in All refs), then click `[r] all refs` in header:
    // Smart first page is already cached in `FirstPageCache`, so it updates synchronously on Frame 0
    // without calling the worker again, and falls back cleanly to row 0 (`current feature head`)!
    h.press(key!(g)).force_draw();
    assert!(selected_row_containing(&mut h, "stale release branch").is_some());

    let toggle_col = h.screen_line(0).find("\u{e0b6}r all refs\u{e0b4}").unwrap() as u16 + 2;
    h.click(toggle_col, 0).force_draw();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All],
        "switching back to Smart must hit FirstPageCache in 0ms without re-querying worker"
    );
    assert!(h.screen_line(0).contains("\u{e0b6}r smart\u{e0b4}"));
    assert!(!h.screen().join("\n").contains("stale release branch"));
    assert!(selected_row_containing(&mut h, "current feature head").is_some());

    // Pressing `r` again ALSO hits `FirstPageCache` for `All` synchronously on Frame 0!
    h.press(key!(r)).force_draw();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![ui::CommitScope::Smart, ui::CommitScope::All],
        "switching back to All must also hit FirstPageCache in 0ms"
    );
    assert!(h.screen_line(0).contains("\u{e0b6}r all refs\u{e0b4}"));
    assert!(h.screen().join("\n").contains("stale release branch"));

    // While typing in `/` search mode, `r` types `'r'` into query rather than toggling scope!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "release");
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} release▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert!(h.screen_line(2).contains("stale release branch"));
    h.press(key!(esc)).force_draw();
    assert!(h.screen_line(0).contains("\u{e0b6}r all refs\u{e0b4}"));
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

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(fake_worktree_files(2)),
        move |scope, limit| {
            let source = match scope {
                ui::CommitScope::Smart => &smart_history,
                ui::CommitScope::All => &full_repo_history,
            };
            Ok(source.iter().take(limit).cloned().collect())
        },
    ));
    vcs.prefetch_commits();

    let watcher = Rc::new(ui::services::WatcherService::fake());
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        110,
        10,
    );
    wait_pool(&pool, &mut h);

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
        h.screen_line(2).contains("\u{e0b6}v0.1.0-ancient\u{e0b4}"),
        "expected 0ms synchronous ref match from preloaded list_refs:\n{}",
        h.screen().join("\n")
    );
    // Also matches unmerged remote branch outside Smart scope in 0ms!
    for _ in 0.."v0.1.0-ancient".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "unmerged-experiment");
    assert!(
        h.screen_line(2).contains("rged-experiment"),
        "expected unmerged remote ref outside Smart scope in 0ms:\n{}",
        h.screen().join("\n")
    );

    // 2. Searching by author (`lovelace`) finds commit #695 via full-repo `search_commits`, and
    //    locking + pressing Enter on that search-only commit applies its revision cleanly!
    for _ in 0.."unmerged-experiment".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "lovelace");
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(2).contains("deep analytical engine commit"),
        "expected full-repo author search result beyond page 1:\n{}",
        h.screen().join("\n")
    );
    h.press(key!(enter)).force_draw();
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);
    h.press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "a000000".to_owned(),
            to: format!("a{:06x}", 695),
            base: RangeBase::MergeBase
        }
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

    let pool = WorkPool::new();
    let opened = vcs::Repository::open(repo_dir.path()).unwrap();
    let vcs = Rc::new(VcsService::new(pool.clone(), opened));
    #[component]
    fn RealRepoPickerHost(scope: &mut Scope, vcs: Rc<VcsService>) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    ..Context::default()
                },
                RevisionPicker { on_highlight: None }
            }
        }
    }

    let mut h = Harness::new::<RealRepoPickerHost>(
        RealRepoPickerHostProps {
            vcs: Rc::clone(&vcs),
        },
        100,
        8,
    );
    wait_pool(&pool, &mut h);
    assert!(h.screen().join("\n").contains("feat: latest head"));

    // 1. Search by commit BODY token (`INC-94821`) that is NOT in subject, author name, date, or refs!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "INC-94821");
    wait_pool(&pool, &mut h);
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
    wait_pool(&pool, &mut h);
    assert_eq!(h.screen_line(2), " No revisions match.");

    // 2. Search by author `<email>` (`security-team@corp.internal`) that is NOT in `commit.author` (`Plain Name`)!
    for _ in 0.."INC-94821Z".len() {
        h.press(key!(backspace)).force_draw();
    }
    press_text(&mut h, "security-team@corp");
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(2).contains("chore: routine cleanup"),
        "author email match from git log --author must survive into RevisionPicker:\n{}",
        h.screen().join("\n")
    );
}

#[test]
fn two_step_search_locks_on_enter_navigates_with_j_k_re_edits_and_restores_on_esc() {
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let (mut h, pool) = mount_picker_with_pool(
        PickerFixture {
            commits: Rc::new(decorated_commits()),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::To),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        100,
        10,
    );

    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    let accent = Theme::DARK
        .border_focused
        .fg
        .unwrap_or(Theme::DARK.tree.heading);

    // Move selection to commit #1 before opening search, and capture the browse screen.
    h.press(key!(j)).press(key!(j)).force_draw();
    let pre_search_row = selected_row_containing(&mut h, "restore native scrollbind")
        .expect("expected commit #1 selected before search");
    let pre_search_screen = h.screen();

    // Enter Editing mode with `/` and type "v0.28".
    h.press(key!('/')).force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} ▏Search revisions…")
    );
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert_eq!(h.style_at(3, 1).fg, Some(accent));
    assert_eq!(h.style_at(5, 1).fg, Some(accent));
    press_text(&mut h, "v0.28");
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28▏"));
    assert_eq!(h.style_at(10, 1).fg, Some(accent));

    // Pressing Enter on non-empty query locks it without confirming: range_log stays unchanged!
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28 "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(h.style_at(3, 1).fg, Some(Theme::DARK.tree.count));
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);

    // In Locked mode, `j` and `k` navigate the filtered list instead of mutating the query.
    h.press(key!(j)).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28 "));
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    h.press(key!(k)).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28 "));
    assert_eq!(h.style_at(0, 2).bg, cursor_bg);

    // Clicking row 1 on the SearchBar re-enters Editing mode while keeping the query and selection.
    h.click(5, 1).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert_eq!(h.style_at(3, 1).fg, Some(accent));

    // Ctrl+U clears the query in Editing mode, type a new query, lock with Enter, then open with Enter.
    h.press(key!(ctrl - u)).force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} ▏Search revisions…")
    );
    press_text(&mut h, "quick jump");
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} quick jump▏")
    );
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} quick jump ")
    );
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);

    // Re-enter Editing with `/`, delete word with Ctrl+W, type "v0.28.3", lock + open!
    h.press(key!('/')).force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} quick jump▏")
    );
    h.press(key!(ctrl - w)).force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} quick ▏"));
    h.press(key!(ctrl - u)).force_draw();
    press_text(&mut h, "v0.28.3");
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} v0.28.3 "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    assert_eq!(*range_log.borrow(), RevisionRange::Worktree);
    h.press(key!(enter)).force_draw();
    assert_eq!(
        *range_log.borrow(),
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "89480e6".to_owned(),
            base: RangeBase::MergeBase
        }
    );

    // Pressing Esc in Locked mode closes search and restores the exact pre-search browse selection and scroll!
    h.press(key!(esc)).force_draw().force_draw();
    assert_eq!(h.screen(), pre_search_screen);
    assert_eq!(h.style_at(0, pre_search_row).bg, cursor_bg);

    // Pressing Enter on an empty Editing query also closes search cleanly.
    h.press(key!('/')).force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(" \u{e0b6} \u{f422} ▏Search revisions…")
    );
    h.press(key!(enter)).force_draw();
    assert_eq!(h.screen(), pre_search_screen);
}

#[test]
fn bracketed_paste_updates_search_atomically_in_editing_and_ignores_closed_and_locked() {
    let full_sha = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    let mut target = commit(full_sha, &["fb0d76c"], "feat: target full sha commit");
    target.tags = vec!["sha-target".to_owned()];
    let mut commits = decorated_commits();
    commits.insert(0, target);

    let (mut h, pool) = mount_picker_with_pool(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: Some(6),
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: false,
            range_log: None,
            picking_log: None,
        },
        110,
        10,
    );
    let initial_screen = h.screen();

    // In SearchMode::Closed, pasting does not open search or alter selection.
    h.paste(&format!("{full_sha}\n")).force_draw();
    assert_eq!(h.screen(), initial_screen);

    // Enter SearchMode::Editing and paste the 40-char SHA with trailing newline.
    h.press(key!('/')).force_draw();
    h.paste(&format!("{full_sha}\n")).force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(&format!(" \u{e0b6} \u{f422} {full_sha}▏")),
        "{:?}",
        h.screen_line(1)
    );
    assert!(
        h.screen_line(2).contains("feat: target full sha commit"),
        "expected pasted SHA to filter immediately:\n{}",
        h.screen().join("\n")
    );
    assert!(h.screen_line(3).is_empty());

    // Lock search with Enter: subsequent paste in Locked mode must NOT mutate query.
    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));
    h.paste("extra-ignored").force_draw();
    assert!(
        h.screen_line(1)
            .starts_with(&format!(" \u{e0b6} \u{f422} {full_sha} ")),
        "{:?}",
        h.screen_line(1)
    );
    assert!(!h.screen_line(1).contains("extra-ignored"));
}

#[test]
fn honest_searching_state_transitions_to_no_matches_after_gated_search_finishes() {
    use std::sync::mpsc;

    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let started_tx = std::sync::Mutex::new(Some(started_tx));
    let release_rx = std::sync::Mutex::new(Some(release_rx));

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        |_, _| Ok(decorated_commits()),
    ));
    let search = Rc::new(ui::services::CommitSearchService::fake_stream(
        pool.clone(),
        move |_query, _limit, _cancel, _on_batch| {
            if let Some(tx) = started_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = release_rx.lock().unwrap().take() {
                let _ = rx.recv();
            }
            Ok(())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());

    #[component]
    fn GatedSearchHost(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        search: Rc<ui::services::CommitSearchService>,
        watcher: Rc<ui::services::WatcherService>,
    ) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    commit_search: Some(Rc::clone(search)),
                    watcher: Some(Rc::clone(watcher)),
                    ..Context::default()
                },
                RevisionPicker { on_highlight: None }
            }
        }
    }

    let mut h = Harness::new::<GatedSearchHost>(
        GatedSearchHostProps {
            vcs,
            search,
            watcher,
        },
        100,
        10,
    );
    wait_pool(&pool, &mut h);

    h.press(key!('/')).force_draw();
    press_text(&mut h, "nonexistent");
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    h.force_draw();
    assert_eq!(h.screen_line(2), " Searching revisions…");

    // Locking while search is still in-flight surfaces Searching… in the SearchBar badge.
    h.press(key!(enter)).force_draw();
    assert!(
        h.screen_line(1).ends_with("Searching… \u{e0b4}"),
        "{:?}",
        h.screen_line(1)
    );
    assert_eq!(h.screen_line(2), " Searching revisions…");

    release_tx.send(()).unwrap();
    wait_pool(&pool, &mut h);

    assert!(
        h.screen_line(1).ends_with("/ edit \u{e0b4}"),
        "{:?}",
        h.screen_line(1)
    );
    assert_eq!(h.screen_line(2), " No revisions match.");
}

#[test]
fn streaming_batch_arrival_preserves_user_selection_anchor() {
    use std::sync::mpsc;

    let (batch1_tx, batch1_rx) = mpsc::channel::<()>();
    let (allow_batch2_tx, allow_batch2_rx) = mpsc::channel::<()>();
    let batch1_tx = std::sync::Mutex::new(Some(batch1_tx));
    let allow_batch2_rx = std::sync::Mutex::new(Some(allow_batch2_rx));

    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        |_, _| Ok(Vec::new()),
    ));

    // Commit A (older timestamp, matched in batch 1) and Commit B (newer timestamp, streamed in batch 2
    // so ranking places B above A). Commit C is also in batch 1 so user can select A with Down.
    let mut commit_c = commit("c000001", &[], "streamed alpha first");
    commit_c.timestamp = 300;
    let mut commit_a = commit("a000002", &[], "streamed beta target");
    commit_a.timestamp = 100;
    let mut commit_b = commit("b000003", &[], "streamed top newer");
    commit_b.timestamp = 500;

    let search = Rc::new(ui::services::CommitSearchService::fake_stream(
        pool.clone(),
        move |query, _limit, _cancel, on_batch| {
            on_batch(vec![commit_c.clone(), commit_a.clone()]);
            if query == "streamed" {
                if let Some(tx) = batch1_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = allow_batch2_rx.lock().unwrap().take() {
                    let _ = rx.recv();
                }
            }
            on_batch(vec![commit_b.clone()]);
            Ok(())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());

    #[component]
    fn StreamAnchorHost(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        search: Rc<ui::services::CommitSearchService>,
        watcher: Rc<ui::services::WatcherService>,
    ) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    commit_search: Some(Rc::clone(search)),
                    watcher: Some(Rc::clone(watcher)),
                    ..Context::default()
                },
                RevisionPicker { on_highlight: None }
            }
        }
    }

    let mut h = Harness::new::<StreamAnchorHost>(
        StreamAnchorHostProps {
            vcs,
            search,
            watcher,
        },
        100,
        10,
    );
    wait_pool(&pool, &mut h);

    h.press(key!('/')).force_draw();
    press_text(&mut h, "streamed");
    batch1_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    // Drain any delivered batch chunks before checking rendered rows (`batch1_rx` fires on the worker
    // thread immediately after `on_batch` returns, before the Harness main thread pumps Loom wakeups).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.screen_line(2).contains("streamed alpha first") {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for batch 1 render:\n{}",
            h.screen().join("\n")
        );
        h.force_draw();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(h.screen_line(2).contains("streamed alpha first"));
    assert!(h.screen_line(3).contains("streamed beta target"));

    // User explicitly navigates Down to `streamed beta target` while batch 2 is still pending.
    h.press(key!(down)).force_draw();
    assert_eq!(
        selected_row_containing(&mut h, "streamed beta target"),
        Some(3)
    );

    // Batch 2 arrives and inserts `streamed top newer` at row 2 (above `streamed beta target`),
    // shifting `streamed beta target` down to row 4 — selection MUST remain anchored on `streamed beta target`!
    allow_batch2_tx.send(()).unwrap();
    wait_pool(&pool, &mut h);

    assert!(h.screen_line(2).contains("streamed top newer"));
    assert!(h.screen_line(3).contains("streamed alpha first"));
    assert!(h.screen_line(4).contains("streamed beta target"));
    assert_eq!(
        selected_row_containing(&mut h, "streamed beta target"),
        Some(4)
    );
}

#[test]
fn tiered_ranking_multi_token_and_ref_hydration_render_exact_hits_first_with_capsules() {
    use std::process::Command;

    let repo_dir = tempfile::tempdir().expect("temp git repo");
    let git = |args: &[&str], date: &str| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo_dir.path())
            .env("GIT_AUTHOR_NAME", "Ada Lovelace")
            .env("GIT_AUTHOR_EMAIL", "ada@example.com")
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_NAME", "Ada Lovelace")
            .env("GIT_COMMITTER_EMAIL", "ada@example.com")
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

    git(&["init", "-q", "-b", "main"], "2026-06-01T00:00:00Z");
    git(
        &["config", "core.autocrlf", "false"],
        "2026-06-01T00:00:00Z",
    );

    std::fs::write(repo_dir.path().join("a.txt"), "1\n").unwrap();
    git(&["add", "-A"], "2026-06-01T00:00:00Z");
    git(
        &[
            "commit",
            "-qm",
            "chore: mention engine in body\n\nMentions v2.0-beta and engine keyword.",
        ],
        "2026-06-01T00:00:00Z",
    );
    let body_sha = git(&["rev-parse", "HEAD"], "2026-06-01T00:00:00Z");

    std::fs::write(repo_dir.path().join("a.txt"), "2\n").unwrap();
    git(&["add", "-A"], "2026-06-02T00:00:00Z");
    git(
        &["commit", "-qm", "feat: build analytical engine"],
        "2026-06-02T00:00:00Z",
    );
    git(&["tag", "v2.0-beta"], "2026-06-02T00:00:00Z");
    let tagged_sha = git(&["rev-parse", "--short", "HEAD"], "2026-06-02T00:00:00Z");

    std::fs::write(repo_dir.path().join("a.txt"), "3\n").unwrap();
    git(&["add", "-A"], "2026-06-03T00:00:00Z");
    git(
        &["commit", "-qm", "docs: follow up after v2.0-beta"],
        "2026-06-03T00:00:00Z",
    );

    let pool = WorkPool::new();
    let opened = vcs::Repository::open(repo_dir.path()).unwrap();
    let vcs = Rc::new(VcsService::new(pool.clone(), opened));
    vcs.prefetch_commits();
    let search = Rc::new(vcs.commit_search());

    #[component]
    fn TieredRepoHost(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        search: Rc<ui::services::CommitSearchService>,
    ) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    commit_search: Some(Rc::clone(search)),
                    ..Context::default()
                },
                RevisionPicker { on_highlight: None }
            }
        }
    }

    let mut h = Harness::new::<TieredRepoHost>(
        TieredRepoHostProps {
            vcs: Rc::clone(&vcs),
            search: Rc::clone(&search),
        },
        110,
        10,
    );
    wait_pool(&pool, &mut h);

    // 1. Exact tag `v2.0-beta` ranks Tier 0 at row 2 ahead of newer `docs: follow up after v2.0-beta`,
    //    AND renders its hydrated `v2.0-beta` tag capsule even when streamed via `--no-decorate`.
    h.press(key!('/')).force_draw();
    press_text(&mut h, "v2.0-beta");
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(2).contains("\u{e0b6}v2.0-beta\u{e0b4}"),
        "exact tag match must rank #1 with hydrated tag capsule:\n{}",
        h.screen().join("\n")
    );
    assert!(h.screen_line(2).contains(&tagged_sha));

    // 2. Multi-token query `"ada engine"` matches subject+author and body+author across tokens.
    h.press(key!(ctrl - u)).force_draw();
    press_text(&mut h, "ada engine");
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(2).contains("feat: build analytical engine"),
        "subject match must rank ahead of body-only match:\n{}",
        h.screen().join("\n")
    );
    assert!(h.screen_line(3).contains("chore: mention engine in body"));

    // 3. Pasting full 40-char SHA resolves Tier 0 directly via cat-file!
    h.press(key!(ctrl - u)).force_draw();
    h.paste(&body_sha).force_draw();
    wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(2).contains("chore: mention engine in body"),
        "full 40-char SHA paste must resolve directly:\n{}",
        h.screen().join("\n")
    );
    assert!(h.screen_line(3).is_empty());
}

#[test]
fn slash_search_with_real_vcs_finds_prolific_author_commits_past_200_and_ambiguous_4_char_prefix() {
    use std::collections::HashMap;
    use std::io::Write;
    use std::process::{Command, Stdio};

    let repo_dir = tempfile::tempdir().expect("temp git repo");
    let fast_import = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(repo_dir.path())
        .status()
        .expect("git init");
    assert!(fast_import.success());

    let mut fi = Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(repo_dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git fast-import");
    {
        let stdin = fi.stdin.as_mut().expect("stdin");
        for i in 0..700usize {
            let ts = 1_700_000_000 + i as i64;
            let msg = if i == 50 {
                "early milestone-needle\n".to_owned()
            } else {
                format!("work item {i}\n")
            };
            writeln!(
                stdin,
                "commit refs/heads/main\nmark :{}\nauthor Prolific Builder <prolific@example.org> {ts} +0000\ncommitter Prolific Builder <prolific@example.org> {ts} +0000\ndata {}\n{msg}",
                i + 1,
                msg.len()
            )
            .unwrap();
        }
    }
    let out = fi.wait_with_output().unwrap();
    assert!(out.status.success());
    let co = Command::new("git")
        .args(["checkout", "-qf", "main"])
        .current_dir(repo_dir.path())
        .status()
        .unwrap();
    assert!(co.success());

    let rev_out = Command::new("git")
        .args(["rev-list", "HEAD"])
        .current_dir(repo_dir.path())
        .output()
        .unwrap();
    let rev_text = String::from_utf8(rev_out.stdout).unwrap();
    let mut by_prefix4: HashMap<&str, Vec<&str>> = HashMap::new();
    for sha in rev_text.lines() {
        by_prefix4.entry(&sha[..4]).or_default().push(sha);
    }
    let (&ambig_prefix, colliding) = by_prefix4
        .iter()
        .find(|(_, list)| list.len() >= 2)
        .expect("expected 4-char collision in 700 commits");

    let pool = WorkPool::new();
    let opened = vcs::Repository::open(repo_dir.path()).unwrap();
    let vcs = Rc::new(VcsService::new(pool.clone(), opened));
    let search = Rc::new(vcs.commit_search());

    #[component]
    fn LargeRepoHost(
        scope: &mut Scope,
        vcs: Rc<VcsService>,
        search: Rc<ui::services::CommitSearchService>,
    ) -> Node {
        let _ = scope;
        rsx! {
            Ui {
                value: Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    commit_search: Some(Rc::clone(search)),
                    ..Context::default()
                },
                RevisionPicker { on_highlight: None }
            }
        }
    }

    let mut h = Harness::new::<LargeRepoHost>(
        LargeRepoHostProps {
            vcs: Rc::clone(&vcs),
            search: Rc::clone(&search),
        },
        110,
        10,
    );
    wait_pool(&pool, &mut h);

    // 1. Searching `"prolific builder"` loads Page 1 (`SEARCH_BATCH_SIZE = 200`), then scrolling down
    //    past the waterline lazy-loads pages up to commit #0 (`work item 0`)!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "prolific builder");
    wait_pool(&pool, &mut h);
    h.press(key!(enter)).force_draw();
    for _ in 0..4 {
        for _ in 0..25 {
            h.press(key!(pagedown)).force_draw();
        }
        h.force_draw();
        wait_pool(&pool, &mut h);
    }
    h.press(key!(shift - g)).force_draw().force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(shift - g)).force_draw().force_draw();
    assert!(
        h.screen().join("\n").contains("work item 0"),
        "expected deepest Prolific Builder commit via lazy pagination:\n{}",
        h.screen().join("\n")
    );

    // 2. Searching ambiguous 4-char hex prefix lists all colliding commits (not 0 hits).
    h.press(key!('/')).force_draw();
    h.press(key!(ctrl - u)).force_draw();
    press_text(&mut h, ambig_prefix);
    wait_pool(&pool, &mut h);
    let screen_text = h.screen().join("\n");
    for full in colliding {
        assert!(
            screen_text.contains(&full[..7]),
            "expected colliding commit {} for prefix {ambig_prefix:?}:\n{screen_text}",
            &full[..7]
        );
    }
}
