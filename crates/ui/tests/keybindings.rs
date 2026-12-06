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

fn mount_app(
    files: Vec<File>,
    diffs: Vec<(String, diff::DiffContent)>,
    commits: Vec<Commit>,
    wrap: bool,
    width: u16,
    height: u16,
) -> (Harness, WorkPool) {
    let mut config = Config::default();
    config.ui.wrap = wrap;
    config.ui.explorer_width = 24;
    config.ui.inspector_width = 24;
    config.ui.theme = "catppuccin-mocha".to_owned();
    mount_app_with_config(files, diffs, commits, config, width, height)
}

fn mount_app_with_config(
    files: Vec<File>,
    diffs: Vec<(String, diff::DiffContent)>,
    commits: Vec<Commit>,
    config: Config,
    width: u16,
    height: u16,
) -> (Harness, WorkPool) {
    let pool = WorkPool::new();
    let config = Rc::new(config);
    let keybindings = Rc::new(KeyMap::from_config(&config.keybindings).expect("valid keys"));

    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files.clone()),
        move |_, limit| {
            let mut slice = commits.clone();
            if slice.is_empty() {
                slice.push(commit("aaaaaaa", &[], "initial commit"));
            }
            Ok(slice.into_iter().take(limit).collect())
        },
    ));

    let diff_map: std::collections::HashMap<String, diff::DiffContent> =
        diffs.into_iter().collect();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        let key = file.path().as_str().to_owned();
        Ok(diff_map.get(&key).cloned().unwrap_or_else(|| {
            make_diff(
                file.clone(),
                "a
",
                "b
",
            )
        }))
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

#[test]
fn q_closes_revision_picker_when_open_without_exiting_even_from_explorer() {
    let files = vec![test_file("src/a.rs")];
    let (mut harness, _pool) = mount_app(files, vec![], vec![], true, 100, 20);

    // Open left RevisionPicker with `a` while Explorer is focused.
    harness.press(key!(a)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("Working tree")),
        "picker should be open"
    );
    assert!(!harness.exiting());

    // Pressing `q` while Explorer is focused closes RevisionPicker and does NOT exit.
    harness.press(key!(q)).force_draw();
    assert!(!harness.exiting());
    assert!(
        !harness.screen().iter().any(|l| l.contains("/ search")),
        "picker should be closed"
    );

    // Pressing `q` again when RevisionPicker is closed exits the app.
    harness.press(key!(q)).force_draw();
    assert!(harness.exiting());
}

#[test]
fn t_and_w_work_globally_when_explorer_is_focused_and_t_expands_refs_in_picker() {
    let f = test_file("src/a.rs");
    let long_orig = format!("let x = \"{}\";\n", "a".repeat(90));
    let long_mod = format!("let x = \"{}\";\n", "b".repeat(90));
    let d = make_diff(f.clone(), &long_orig, &long_mod);

    let mut c = commit("1111111", &[], "multi-ref commit");
    c.branches = vec!["main".to_owned(), "feature".to_owned()];
    c.tags = vec!["v1.0.0".to_owned()];

    let (mut harness, pool) = mount_app(
        vec![f],
        vec![("src/a.rs".to_owned(), d)],
        vec![c],
        true,
        120,
        20,
    );

    // Select `src/a.rs` in Explorer (Explorer remains focused).
    harness.press(key!(j)).press(key!(j)).force_draw();
    fake_services::wait_pool(&pool, &mut harness);

    // Side-by-side has a vertical divider `│` in the diff pane.
    let sbs_screen = harness.screen().join(
        "
",
    );
    assert!(sbs_screen.contains("│  1 let x ="), "{sbs_screen}");

    // Press `t` while Explorer is focused -> switches DiffViewer to Inline immediately.
    harness.press(key!(t)).force_draw();
    let inline_screen = harness.screen().join("\n");
    assert!(!inline_screen.contains("│  1 let x ="), "{inline_screen}");

    // Press `w` while Explorer is focused -> disables wrap (continuation lines disappear).
    let wrapped_lines = harness
        .screen()
        .iter()
        .filter(|l| l.contains("aaaa"))
        .count();
    harness.press(key!(w)).force_draw();
    let unwrapped_lines = harness
        .screen()
        .iter()
        .filter(|l| l.contains("aaaa"))
        .count();
    assert!(
        unwrapped_lines < wrapped_lines,
        "wrap should toggle from Explorer: wrapped={wrapped_lines} unwrapped={unwrapped_lines}"
    );

    // Open RevisionPicker with `a` (auto-focused) and press `t`:
    // `t` must expand refs inside RevisionPicker and NOT toggle DiffViewer layout!
    harness.press(key!(a)).force_draw();
    harness.press(key!(t)).force_draw();
    let picker_screen = harness.screen().join(
        "
",
    );
    assert!(
        picker_screen.contains("v1.0.0") && picker_screen.contains("feature"),
        "t should expand refs in RevisionPicker: {picker_screen}"
    );

    // Close picker with `q` and verify DiffViewer is still in Inline mode.
    harness.press(key!(q)).force_draw();
    let after_picker = harness.screen().join(
        "
",
    );
    assert!(!after_picker.contains("│  1 let x ="), "{after_picker}");
}

#[test]
fn tab_cycles_strictly_between_explorer_and_right_pane_in_one_press() {
    let files = vec![test_file("dir/a.rs"), test_file("dir/b.rs")];
    let d1 = make_diff(
        files[0].clone(),
        "old1
",
        "new1
",
    );
    let d2 = make_diff(
        files[1].clone(),
        "old2
",
        "new2
",
    );
    let (mut harness, pool) = mount_app(
        files,
        vec![("dir/a.rs".to_owned(), d1), ("dir/b.rs".to_owned(), d2)],
        vec![],
        true,
        100,
        20,
    );

    let focused_fg = Theme::DARK.normal.patch(Theme::DARK.border_focused).fg;
    let explorer_border_x = 0;
    let line1 = harness.screen_line(1);
    let right_border_x = line1
        .char_indices()
        .filter(|&(_, c)| c == '╭')
        .nth(1)
        .map(|(b, _)| line1[..b].chars().count())
        .unwrap() as u16;
    eprintln!("right_border_x={right_border_x} line1={line1:?}");

    // 1. DiffViewer: Explorer -> Tab -> DiffViewer -> Tab -> Explorer.
    assert_eq!(harness.style_at(explorer_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(right_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(explorer_border_x, 2).fg, focused_fg);

    // 2. Multi-card DiffCards: select `dir` (line 1) -> Tab -> DiffCards -> Tab -> Explorer in 1 press.
    harness.press(key!(j)).force_draw();
    fake_services::wait_pool(&pool, &mut harness);
    assert_eq!(harness.style_at(explorer_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(right_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(explorer_border_x, 2).fg, focused_fg);

    // 3. RevisionPicker: open (auto-focused) -> Tab -> Explorer -> Tab -> RevisionPicker.
    harness.press(key!(a)).force_draw();
    assert_eq!(harness.style_at(right_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(explorer_border_x, 2).fg, focused_fg);
    harness.press(key!(tab)).force_draw();
    assert_eq!(harness.style_at(right_border_x, 2).fg, focused_fg);
}

#[test]
fn all_four_panes_honor_unified_vertical_and_horizontal_navigation() {
    let files: Vec<File> = (1..=30)
        .map(|i| test_file(&format!("dir/f{i:02}.rs")))
        .collect();
    let long_orig = (1..=60)
        .map(|i| {
            format!(
                "ORIG_{i:02} {}
",
                "x".repeat(80)
            )
        })
        .collect::<String>();
    let long_mod = (1..=60)
        .map(|i| {
            format!(
                "MOD_{i:02} {}
",
                "y".repeat(80)
            )
        })
        .collect::<String>();
    let mut diffs = vec![(
        "dir/f01.rs".to_owned(),
        make_diff(files[0].clone(), &long_orig, &long_mod),
    )];
    for f in &files[1..5] {
        diffs.push((
            f.path().as_str().to_owned(),
            make_diff(f.clone(), &long_orig, &long_mod),
        ));
    }
    let commits: Vec<Commit> = (1..=40)
        .map(|i| commit(&format!("{i:07x}"), &[], &format!("commit {i:02}")))
        .collect();

    let (mut harness, pool) = mount_app(files, diffs, commits, false, 100, 16);

    // 1. Explorer: ctrl-d, ctrl-u, pagedown, pageup, G, g, home, end.
    harness.press(key!(shift - g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("f30.rs")),
        "G should jump to bottom of Explorer"
    );
    harness.press(key!(g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("Changes")),
        "g should jump to top of Explorer"
    );
    harness.press(key!(pagedown)).force_draw();
    assert!(
        !harness.screen().iter().any(|l| l.contains("Changes (30)")),
        "pagedown should scroll Explorer"
    );
    harness.press(key!(home)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("Changes")),
        "home should jump to top of Explorer"
    );
    harness.press(key!(end)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("f30.rs")),
        "end should jump to bottom of Explorer"
    );
    harness.press(key!(g)).force_draw();

    // Select `dir/f01.rs` (line 2: Changes -> dir -> f01.rs) and Tab into DiffViewer.
    harness.press(key!(j)).press(key!(j)).force_draw();
    fake_services::wait_pool(&pool, &mut harness);
    harness.press(key!(tab)).force_draw();

    // 2. DiffViewer: G, g, ctrl-d, ctrl-u, l/right/h/left.
    harness.press(key!(shift - g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("ORIG_60")),
        "G should jump to bottom of DiffViewer"
    );
    harness.press(key!(g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "g should jump to top of DiffViewer"
    );
    harness.press(key!(ctrl - d)).force_draw();
    assert!(
        !harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "ctrl-d should half-page down in DiffViewer"
    );
    harness.press(key!(ctrl - u)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "ctrl-u should half-page up in DiffViewer"
    );
    harness.press(key!(right)).press(key!(l)).force_draw();
    assert!(
        !harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "right/l should scroll DiffViewer horizontally when wrap=false"
    );
    harness.press(key!(left)).press(key!(h)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "left/h should scroll DiffViewer back left"
    );

    // 3. DiffCards: Tab back to Explorer, select `dir` (k), Tab into DiffCards.
    harness.press(key!(tab)).press(key!(k)).force_draw();
    fake_services::wait_pool(&pool, &mut harness);
    harness.press(key!(tab)).force_draw();
    harness.press(key!(ctrl - d)).force_draw();
    assert!(
        !harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "ctrl-d should scroll DiffCards"
    );
    harness.press(key!(g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "g should jump to top of DiffCards"
    );
    harness.press(key!(right)).press(key!(l)).force_draw();
    assert!(
        !harness.screen().iter().any(|l| l.contains("ORIG_01")),
        "right/l should scroll DiffCards horizontally when wrap=false"
    );

    // 4. RevisionPicker: open picker (auto-focused), G, g, ctrl-d, ctrl-u.
    harness.press(key!(a)).force_draw();
    harness.press(key!(shift - g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("commit 40")),
        "G should jump to bottom of RevisionPicker"
    );
    harness.press(key!(g)).force_draw();
    assert!(
        harness.screen().iter().any(|l| l.contains("Working tree")),
        "g should jump to top of RevisionPicker"
    );
}

#[test]
fn toggle_spotlight_is_independent_of_stage() {
    let mut config = Config::default();
    config.ui.explorer_width = 24;
    config.ui.inspector_width = 24;
    config.ui.theme = "catppuccin-mocha".to_owned();
    config.keybindings.stage = vec!["x".to_owned()];
    config.keybindings.toggle_spotlight = vec!["s".to_owned()];

    let mut head = commit("1111111", &["3333333"], "head commit");
    head.branches = vec!["main".to_owned()];
    let mut side = commit("2222222", &["3333333"], "side branch commit");
    side.branches = vec!["side".to_owned()];
    let base = commit("3333333", &[], "base commit");

    let (mut harness, _pool) = mount_app_with_config(
        vec![test_file("src/a.rs")],
        vec![],
        vec![head, side, base],
        config,
        120,
        20,
    );

    harness.press(key!(a)).force_draw();

    let find_subject_fg = |h: &mut Harness, needle: &str| {
        let screen = h.screen();
        let y = screen
            .iter()
            .position(|l| l.contains(needle))
            .expect("commit row") as u16;
        let x = screen[y as usize]
            .char_indices()
            .find(|&(b, _)| screen[y as usize][b..].starts_with(needle))
            .map(|(b, _)| screen[y as usize][..b].chars().count())
            .expect("needle column") as u16;
        h.style_at(x, y).fg
    };

    let full_fg = Theme::named("catppuccin-mocha").unwrap().tree.name;
    assert_eq!(
        find_subject_fg(&mut harness, "side branch commit"),
        Some(full_fg)
    );

    // Pressing rebound `stage` (`x`) inside RevisionPicker must NOT pin spotlight.
    harness.press(key!(x)).force_draw();
    assert_eq!(
        find_subject_fg(&mut harness, "side branch commit"),
        Some(full_fg)
    );

    // Pressing rebound `toggle_spotlight` (`s`) pins spotlight on `head` and dims `side`.
    harness.press(key!(s)).force_draw();
    assert_ne!(
        find_subject_fg(&mut harness, "side branch commit"),
        Some(full_fg)
    );

    // Pressing `s` again unpins spotlight and restores full brightness.
    harness.press(key!(s)).force_draw();
    assert_eq!(
        find_subject_fg(&mut harness, "side branch commit"),
        Some(full_fg)
    );
}

#[test]
fn app_honors_graph_style_config_advanced_and_native() {
    let mount_with_mode = |mode: config::GraphStyle| {
        let c1 = commit("aaaa1111", &[], "feat: first commit");
        let c2 = commit("bbbb2222", &["aaaa1111"], "feat: second commit");
        let mut cfg = Config::default();
        cfg.ui.theme = "catppuccin-mocha".to_owned();
        cfg.ui.graph_style = mode;
        let (mut h, pool) =
            mount_app_with_config(Vec::new(), Vec::new(), vec![c2, c1], cfg, 100, 16);
        fake_services::wait_pool(&pool, &mut h);
        h.press(key!(a)).force_draw();
        fake_services::wait_pool(&pool, &mut h);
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
fn commit_mode_a_and_b_toggle_commit_picker_without_working_tree_and_esc_closes() {
    let c1 = commit("1111111", &[], "initial");
    let mut c2 = commit("2222222", &["1111111"], "feat: single commit mode");
    c2.current = true;
    c2.branches = vec!["main".to_owned()];

    let (mut h, pool) = mount_app(Vec::new(), Vec::new(), vec![c2, c1], true, 100, 16);
    fake_services::wait_pool(&pool, &mut h);

    // Click "From" pill -> enters Commit mode AND automatically opens Commit picker without Working tree.
    let header = h.screen_line(0);
    let from_col = header.find("From").expect("From pill") as u16;
    h.click(from_col, 0).force_draw();
    fake_services::wait_pool(&pool, &mut h);
    assert!(
        h.screen_line(0).contains("Commit"),
        "expected Commit mode pill: {}",
        h.screen_line(0)
    );
    let opened = h.screen().join("\n");
    assert!(
        opened.contains("feat: single commit mode") && opened.contains("initial"),
        "expected commits in picker: {opened}"
    );
    assert!(
        !opened
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
            .contains("Working tree"),
        "Commit picker must not show Working tree: {opened}"
    );

    // Press Esc -> closes picker.
    h.press(key!(esc)).force_draw();
    let closed = h.screen().join("\n");
    assert!(
        !closed.contains("initial"),
        "Esc should close Commit picker: {closed}"
    );

    // Press 'b' -> also opens Commit picker, and pressing 'b' again closes it.
    h.press(key!(b)).force_draw();
    fake_services::wait_pool(&pool, &mut h);
    assert!(
        h.screen().join("\n").contains("initial"),
        "b should open Commit picker"
    );
    h.press(key!(b)).force_draw();
    assert!(
        !h.screen().join("\n").contains("initial"),
        "pressing b again should close Commit picker"
    );
}
