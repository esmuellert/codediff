#[path = "support/fake_services.rs"]
mod fake_services;

use std::path::Path;
use std::rc::Rc;

use config::Config;
use file_types::{CommitHash, File, RepoPath, Revs, Stats};
use loom::crokey::key;
use loom::testing::Harness;
use ui::components::{App, AppProps};
use ui::services::{DiffService, SyntaxService, VcsService, WatcherService, WorkPool};
use ui::{Commit, KeyMap, RevisionRange, Theme};

fn test_file(path: &str) -> File {
    File::unchanged_path(
        RepoPath::new(path, Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("base")),
    )
    .set_stats(Stats::new(1, 1))
}

fn make_diff(file: File, original: &str, modified: &str) -> diff::DiffContent {
    let original: Vec<_> = original.lines().collect();
    let modified: Vec<_> = modified.lines().collect();
    let changed =
        diff::compute(&original, &modified, diff::Settings::default()).expect("diff computes");
    let alignment = diff::align(changed, &original, &modified).expect("alignment");
    diff::DiffContent::Diff(diff::Diff { file, alignment })
}

fn commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().map(|p| CommitHash::new(*p)).collect(),
        current: false,
        origin_head: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: subject.to_owned(),
        author: "Dev".to_owned(),
        date: "2026-01-01".to_owned(),
        timestamp: 0,
    }
}

fn mount_app(explorer_width: u16, width: u16, height: u16) -> (Harness, WorkPool) {
    mount_app_with_widths(explorer_width, explorer_width, width, height)
}

fn mount_app_with_widths(
    explorer_width: u16,
    inspector_width: u16,
    width: u16,
    height: u16,
) -> (Harness, WorkPool) {
    let pool = WorkPool::new();
    let mut config = Config::default();
    config.ui.explorer_width = explorer_width;
    config.ui.inspector_width = inspector_width;
    config.ui.theme = "catppuccin-mocha".to_owned();
    let config = Rc::new(config);
    let keybindings = Rc::new(KeyMap::from_config(&config.keybindings).expect("valid keys"));
    let files = vec![test_file("src/a.rs")];
    let commits = vec![commit("aaaaaaa", &[], "initial commit")];
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files.clone()),
        move |_, limit| Ok(commits.clone().into_iter().take(limit).collect()),
    ));
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        Ok(make_diff(file.clone(), "a\n", "b\n"))
    }));
    let syntax = Rc::new(SyntaxService::new(pool.clone()));
    let watcher = Rc::new(WatcherService::fake());

    let mut harness = Harness::new::<App>(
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
    harness.force_draw();
    fake_services::wait_pool(&pool, &mut harness);
    (harness, pool)
}

fn seam_x(line: &str) -> Option<usize> {
    line.chars()
        .collect::<Vec<_>>()
        .windows(2)
        .position(|w| w == ['│', '│'])
}

#[test]
fn dragging_seam_resizes_explorer_without_false_seam_highlight() {
    let (mut harness, _pool) = mount_app(24, 100, 20);
    let theme = Theme::named("catppuccin-mocha").unwrap();
    let focused_fg = theme.normal.patch(theme.border_focused).fg;
    let unfocused_fg = theme.normal.patch(theme.border).fg;

    // Initial seam: explorer_width 24 -> outer 28 -> seam at columns 27 and 28.
    assert_eq!(seam_x(&harness.screen_line(3)), Some(27));

    // Press on right border's left edge (x=28) focuses right pane without
    // painting a mismatched focused border onto the unfocused left pane.
    harness.click(28, 3).force_draw();
    assert_eq!(harness.style_at(27, 3).fg, unfocused_fg);
    assert_eq!(harness.style_at(28, 3).fg, focused_fg);

    // Drag right by 10 columns -> zero initial jump, seam moves to 37 and 38.
    harness.drag(38, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(37));
    assert_eq!(harness.style_at(37, 3).fg, unfocused_fg);
    assert_eq!(harness.style_at(38, 3).fg, focused_fg);

    // Drag left by 6 columns -> seam moves to 31 and 32.
    harness.drag(32, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(31));

    // Release -> left_border's right edge returns to unfocused color.
    harness.release(32, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(31));
    assert_eq!(harness.style_at(31, 3).fg, unfocused_fg);
    assert_eq!(harness.style_at(32, 3).fg, focused_fg);
}

#[test]
fn dragging_seam_clamps_to_min_explorer_and_min_right_pane_width() {
    let (mut harness, _pool) = mount_app(24, 100, 20);
    assert_eq!(seam_x(&harness.screen_line(3)), Some(27));

    // Drag past left edge -> clamps to MIN_SIDEBAR_WIDTH (16 -> outer 20 -> seam 19, 20).
    harness.click(27, 3).drag(2, 3).release(2, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(19));

    // Drag past right edge -> reserves MIN_CONTENT_OUTER_WIDTH (28 -> left outer 72 -> seam 71, 72).
    harness.click(19, 3).drag(95, 3).release(95, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(71));
}

#[test]
fn clicking_seam_without_dragging_focuses_respective_pane() {
    let (mut harness, _pool) = mount_app(24, 100, 20);
    let theme = Theme::named("catppuccin-mocha").unwrap();
    let focused_fg = theme.normal.patch(theme.border_focused).fg;
    let unfocused_fg = theme.normal.patch(theme.border).fg;

    // Click right border's left edge (x=28) -> focuses right pane.
    harness.click(28, 3).release(28, 3).force_draw();
    assert_eq!(harness.style_at(99, 3).fg, focused_fg);
    assert_eq!(harness.style_at(0, 3).fg, unfocused_fg);

    // Click left border's right edge (x=27) -> focuses left pane.
    harness.click(27, 3).release(27, 3).force_draw();
    assert_eq!(harness.style_at(0, 3).fg, focused_fg);
    assert_eq!(harness.style_at(99, 3).fg, unfocused_fg);
}

#[test]
fn explorer_and_inspector_widths_are_independent_across_mode_switches() {
    let (mut harness, _pool) = mount_app_with_widths(24, 34, 100, 20);

    // Explorer starts at 24 -> seam at 27.
    assert_eq!(seam_x(&harness.screen_line(3)), Some(27));

    // Drag Explorer to 30 -> seam at 33.
    harness.click(27, 3).drag(33, 3).release(33, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(33));

    // Switch to RevisionPicker (`a`) -> CommitInspector starts at configured 34 -> seam at 37.
    harness.press(key!(a)).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(37));

    // Drag CommitInspector to 42 -> seam at 45.
    harness.click(37, 3).drag(45, 3).release(45, 3).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(45));

    // Close RevisionPicker (`esc`) -> Explorer remembers 30 (seam at 33).
    harness.press(key!(esc)).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(33));

    // Re-open RevisionPicker (`a`) -> CommitInspector remembers 42 (seam at 45).
    harness.press(key!(a)).force_draw();
    assert_eq!(seam_x(&harness.screen_line(3)), Some(45));
}
