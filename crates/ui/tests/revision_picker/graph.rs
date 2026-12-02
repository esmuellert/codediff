use std::rc::Rc;

use loom::crokey::key;
use loom::testing::Harness;

use ratatui::style::{Color, Modifier};
use ui::RevisionRange;
use ui::components::RevisionSide;
use ui::{Commit, Theme};

use crate::common::{
    PickerFixture, PickerHost, PickerHostProps, commit, harness, mount_picker, press_text,
    selected_row_containing, wait_vcs,
};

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

#[test]
fn parent_jump_crosses_elided_long_edge_and_trunk_merge_to_fork_base_with_jump_back_stack() {
    // Build a 45-commit trunk where a 2-commit side branch (`side_2 -> side_1`) merges at `merge00`
    // and forks from `fork_bs` 40 commits below (`> 30` elided edge `┆` / `\u{f5d4}`).
    let mut commits = Vec::new();
    let mut head = commit("head000", &["merge00"], "latest main commit");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    commits.push(head);
    commits.push(commit(
        "merge00",
        &["trk0001", "side_02"],
        "merge feature branch",
    ));
    commits.push(commit("side_02", &["side_01"], "feature commit two"));
    commits.push(commit("side_01", &["fork_bs"], "feature commit one"));

    for index in 1..40 {
        let cur = format!("trk{index:04}");
        let next = if index + 1 < 40 {
            format!("trk{:04}", index + 1)
        } else {
            "fork_bs".to_owned()
        };
        commits.push(commit(&cur, &[&next], &format!("trunk-{index:02}")));
    }
    commits.push(commit("fork_bs", &["root000"], "fork base commit"));
    commits.push(commit("root000", &[], "initial root commit"));

    let mut h = harness(commits, Some("changed · 6 files"), true, 100, 12);

    // Initially on Working tree: `p` is a clean no-op.
    h.press(key!(p)).force_draw();
    assert!(selected_row_containing(&mut h, "Working tree").is_some());

    // Step down to `side_02` (Working tree -> head000 -> merge00 -> side_02).
    h.press(key!(j)).press(key!(j)).press(key!(j)).force_draw();
    let before_jump_screen = h.screen();
    let before_jump_line =
        selected_row_containing(&mut h, "feature commit two").expect("side_02 selected");

    // Press `p` on `side_02` (contiguous mid-branch commit whose branch has an elided 40-commit edge):
    // teleports straight to `fork_bs` ("fork base commit") and scrolls it into view!
    h.press(key!(p)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "fork base commit").is_some(),
        "expected p on side branch to teleport to fork_bs:\n{}",
        h.screen().join("\n")
    );
    assert!(
        !h.screen().join("\n").contains("feature commit two"),
        "viewport should have scrolled down to fork_bs"
    );

    // Press `p` a second time on `fork_bs`: jumps to `root000` ("initial root commit").
    let fork_screen = h.screen();
    let fork_line = selected_row_containing(&mut h, "fork base commit").expect("fork_bs selected");
    h.press(key!(p)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "initial root commit").is_some());

    // Press `p` on root commit: no-op (does not push duplicate entry onto stack).
    h.press(key!(p)).force_draw();
    assert!(selected_row_containing(&mut h, "initial root commit").is_some());

    // Press `Ctrl-o`: pops back to `fork_bs` with exact scroll offset!
    h.press(key!(ctrl - o)).force_draw().force_draw();
    assert_eq!(
        selected_row_containing(&mut h, "fork base commit"),
        Some(fork_line)
    );
    assert_eq!(h.screen(), fork_screen);

    // Press `Backspace`: pops back to `side_02` with exact prior scroll offset!
    h.press(key!(backspace)).force_draw().force_draw();
    assert_eq!(
        selected_row_containing(&mut h, "feature commit two"),
        Some(before_jump_line)
    );
    assert_eq!(h.screen(), before_jump_screen);

    // Move up 1 commit to trunk merge commit `merge00` and press `p`:
    // jumps straight to the merged branch's fork base (`fork_bs`), and `Backspace` returns to `merge00`!
    h.press(key!(k)).force_draw();
    let merge_screen = h.screen();
    let merge_line =
        selected_row_containing(&mut h, "merge feature branch").expect("merge00 selected");
    h.press(key!(p)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "fork base commit").is_some());

    h.press(key!(backspace)).force_draw().force_draw();
    assert_eq!(
        selected_row_containing(&mut h, "merge feature branch"),
        Some(merge_line)
    );
    assert_eq!(h.screen(), merge_screen);
}

#[test]
fn parent_jump_auto_paginates_across_batches_to_out_of_slice_fork_base_and_jumps_back() {
    // Build 820 commits where commit #1 (`side_tp`) has parent `c000780` at index 780 (in batch 2, > 500)!
    let mut all_commits = Vec::new();
    let mut c0 = commit(
        "c000000",
        &["c000002", "side_tp"],
        "merge long-lived branch",
    );
    c0.current = true;
    c0.branches = vec!["main".to_owned()];
    all_commits.push(c0);
    all_commits.push(commit("side_tp", &["c000780"], "long-lived side tip"));

    for index in 2..820 {
        let cur = format!("c{index:06}");
        let next = format!("c{:06}", index + 1);
        let parents: Vec<&str> = if index + 1 < 820 {
            vec![next.as_str()]
        } else {
            Vec::new()
        };
        all_commits.push(commit(&cur, &parents, &format!("trunk-{index:04}")));
    }

    let requested_limits = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let limits_for_vcs = std::sync::Arc::clone(&requested_limits);
    let (redraw_tx, redraws) = std::sync::mpsc::channel();
    let vcs = Rc::new(ui::services::VcsService::fake(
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
        14,
    );
    wait_vcs(&vcs, &redraws, &mut h);
    assert_eq!(*requested_limits.lock().unwrap(), vec![501]);

    // Select `side_tp` (index 1, parent `c000780` is outside the 500-commit first page).
    h.press(key!(j)).force_draw();
    let top_line_before =
        selected_row_containing(&mut h, "long-lived side tip").expect("side_tp selected");

    // Press `p`: sets `pending_jump` and automatically requests batch 2 (`1001`), landing on `trunk-0780`!
    h.press(key!(p)).force_draw();
    wait_vcs(&vcs, &redraws, &mut h);
    h.force_draw().force_draw();

    assert_eq!(*requested_limits.lock().unwrap(), vec![501, 1001]);
    assert!(
        selected_row_containing(&mut h, "trunk-0780").is_some(),
        "expected auto-pagination to land on trunk-0780:\n{}",
        h.screen().join("\n")
    );

    // Press `Backspace`: jumps right back to `side_tp` at the top of the list!
    h.press(key!(backspace)).force_draw().force_draw();
    assert_eq!(
        selected_row_containing(&mut h, "long-lived side tip"),
        Some(top_line_before)
    );
    assert!(h.screen_line(1).contains("merge long-lived branch"));
}

#[test]
fn search_mode_treats_p_and_backspace_as_query_edits_without_jumping() {
    let mut h = harness(
        graph_fixture_commits(),
        Some("changed · 6 files"),
        true,
        100,
        10,
    );

    // Jump once in browse mode so jump_stack is non-empty (`head -> merge`).
    h.press(key!(j)).force_draw();
    assert!(selected_row_containing(&mut h, "fb0d76c").is_some());
    h.press(key!(p)).force_draw();
    assert!(selected_row_containing(&mut h, "91dba92").is_some());

    // Enter `/` search mode: typing `p` and `Backspace` must edit the query and NEVER pop `jump_stack`!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "sp");
    assert_eq!(h.screen_line(1), " > sp");

    h.press(key!(backspace)).press(key!(backspace)).force_draw();
    assert_eq!(h.screen_line(1), " > Search revisions…");
    // Extra Backspace on empty search query stays in search mode without popping jump_stack!
    h.press(key!(backspace)).force_draw();
    assert!(h.screen_line(0).ends_with("[Esc] close"));
    assert!(selected_row_containing(&mut h, "91dba92").is_some());

    // Exit search with `Esc`, then `Backspace` in browse mode pops `jump_stack` back to `fb0d76c`!
    h.press(key!(esc)).force_draw();
    assert!(selected_row_containing(&mut h, "91dba92").is_some());
    h.press(key!(backspace)).force_draw();
    assert!(selected_row_containing(&mut h, "fb0d76c").is_some());
}
