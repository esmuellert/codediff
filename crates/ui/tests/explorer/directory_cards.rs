use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use file_types::{ChangeType, CommitHash, File, RepoPath, Revs, Stats};
use loom::testing::Harness;
use loom::{Basis, Layout, Row, RowProps, Scope, component, rsx, use_state};
use ui::Theme;
use ui::components::border::{Border, BorderProps};
use ui::components::diff_viewer::{DiffViewer, DiffViewerProps};
use ui::components::explorer::Explorer;
use ui::components::{Context, DirectorySelection, Ui, UiProps};
use ui::services::{DiffService, WorkPool};

use super::common::{FakeServices, fake_diff, fake_services, wait, wait_pool};

fn file(path: &str) -> File {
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

fn single_file(file: File, lines: &[&str]) -> diff::DiffContent {
    diff::DiffContent::SingleFile(diff::SingleFile {
        file,
        lines: Arc::new(lines.iter().map(|line| (*line).to_owned()).collect()),
    })
}

#[component]
fn SelectedDiffHost(scope: &mut Scope, context: Context) -> loom::Node {
    let (viewer_mode, set_viewer_mode) = use_state(scope, || file_types::ViewerMode::SideBySide);
    let (wrap, set_wrap) = use_state(scope, || context.config.ui.wrap);
    let keys = loom::Listeners::new().on_key(move |k| {
        if k == loom::crokey::key!(t) {
            set_viewer_mode.update(|mode| *mode = mode.other());
            loom::Bubble::Stop
        } else if k == loom::crokey::key!(w) {
            set_wrap.update(|wrapped| *wrapped = !*wrapped);
            loom::Bubble::Stop
        } else {
            loom::Bubble::Continue
        }
    });
    rsx! {
        Ui {
            value: context.clone(),
            loom::Column {
                listeners: keys,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
            }
        }
    }
}

#[component]
fn ExplorerDiffHost(
    scope: &mut Scope,
    vcs: Rc<ui::services::VcsService>,
    diff: Rc<DiffService>,
    syntax: Rc<ui::services::SyntaxService>,
) -> loom::Node {
    let (file, set_file) = use_state(scope, || None::<Rc<File>>);
    let (directory, set_directory) = use_state(scope, || None::<Rc<DirectorySelection>>);
    let (viewer_mode, set_viewer_mode) = use_state(scope, || file_types::ViewerMode::SideBySide);
    let (wrap, set_wrap) = use_state(scope, || true);
    rsx! {
        Ui {
            value: Context {
                theme: Rc::new(Theme::DARK),
                    file,
                set_file: Some(set_file),
                directory,
                set_directory: Some(set_directory),
                vcs: Some(Rc::clone(vcs)),
                diff: Some(Rc::clone(diff)),
                syntax: Some(Rc::clone(syntax)),
                ..Context::default()
            },
            Row {
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Border {
                    layout: Layout { basis: Basis::Length(32), shrink: 1, ..Default::default() },
                    Explorer {}
                }
                Border {
                    layout: Layout { grow: 1, ..Default::default() },
                    DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
                }
            }
        }
    }
}

fn setup(line_count: usize) -> (Harness, FakeServices) {
    let first = file("src/a.rs");
    let second = file("src/b.rs");
    let added = File::added(
        RepoPath::new("src/new.rs", Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("base")),
    )
    .set_stats(Stats::new(line_count as u32, 0));
    let outside = file("z-readme.rs");
    let files = vec![first.clone(), second.clone(), added.clone(), outside];
    let text = |marker: &str| {
        (0..line_count)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let added_lines: Vec<String> = (0..line_count)
        .map(|line| format!("added_new_marker_{line:02}"))
        .collect();
    let added_refs: Vec<&str> = added_lines.iter().map(String::as_str).collect();
    let services = fake_services(
        vec![files],
        vec![
            make_diff(first, &text("old_a_marker"), &text("new_a_marker")),
            make_diff(second, &text("old_b_marker"), &text("new_b_marker")),
            single_file(added, &added_refs),
        ],
    );
    let mut harness = Harness::new::<ExplorerDiffHost>(
        ExplorerDiffHostProps {
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
        },
        100,
        18,
    );
    wait(&services, &mut harness);
    (harness, services)
}

#[test]
fn folding_a_selected_directory_keeps_its_loaded_cards_and_scroll_position() {
    let (mut harness, services) = setup(32);
    let directory_row = harness
        .screen()
        .iter()
        .position(|line| line.chars().take(32).collect::<String>().contains("src"))
        .expect("src directory");
    harness.click(2, directory_row as u16).force_draw();
    wait(&services, &mut harness);
    let initial = harness.screen();
    harness.wheel(80, 6, 1).force_draw();
    assert_ne!(
        harness.screen(),
        initial,
        "the cards must be scrolled before folding"
    );
    let expected = harness.cells().clone();
    let area = harness.area_of("DiffViewer").expect("diff viewer area");
    for mouse in [true, false] {
        for expanded in [false, true] {
            if mouse {
                harness.click(2, directory_row as u16).force_draw();
            } else {
                harness.press(loom::crokey::key!(enter)).force_draw();
            }
            let screen = harness.screen();
            let explorer = screen
                .iter()
                .map(|line| line.chars().take(32).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(
                explorer.contains("a.rs"),
                expanded,
                "directory did not toggle"
            );
            assert!(
                !screen.join("\n").contains("Loading directory diffs…"),
                "folding reloaded the cards"
            );
            let actual = harness.cells().clone();
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    assert_eq!(
                        actual.cell((x, y)),
                        expected.cell((x, y)),
                        "card cell changed at {x},{y} after folding"
                    );
                }
            }
        }
    }
    assert!(!services.is_busy(), "folding opened the files again");
}

#[test]
fn changing_directories_clears_old_cards_and_resets_scrolling() {
    let first = file("first/a.rs");
    let second = file("second/b.rs");
    let content = |file: &File, marker: &str| {
        let original = (0..32)
            .map(|line| format!("old_{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let modified = (0..32)
            .map(|line| format!("new_{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        make_diff(file.clone(), &original, &modified)
    };
    let (diff, pool) = fake_diff(vec![content(&first, "a"), content(&second, "b")]);
    let directory = |path: &str, file: &File| {
        Rc::new(DirectorySelection {
            path: RepoPath::new(path, Path::new("/repo")),
            revs: file.revs().clone(),
            files: Rc::new(vec![file.clone()]),
        })
    };
    let first_context = Context {
        directory: Some(directory("first", &first)),
        diff: Some(Rc::clone(&diff)),
        ..Context::default()
    };
    let second_context = Context {
        directory: Some(directory("second", &second)),
        ..first_context.clone()
    };
    let mut harness = Harness::new::<SelectedDiffHost>(
        SelectedDiffHostProps {
            context: first_context.clone(),
        },
        80,
        10,
    );
    wait_pool(&pool, &mut harness);
    assert!(harness.screen().join("\n").contains("first/a.rs"));
    assert!(harness.screen().join("\n").contains("new_a_00"));
    harness.wheel(50, 5, 1).force_draw();
    assert!(harness.screen().join("\n").contains("first/a.rs"));
    assert!(!harness.screen().join("\n").contains("new_a_00"));

    harness
        .set_props::<SelectedDiffHost>(SelectedDiffHostProps {
            context: second_context.clone(),
        })
        .force_draw();
    let text = harness.screen().join("\n");
    assert!(!text.contains("new_a_"), "old cards stayed: {text}");
    wait_pool(&pool, &mut harness);
    let second_screen = harness.screen();
    let text = second_screen.join("\n");
    assert!(
        text.contains("second/b.rs") && text.contains("new_b_00"),
        "{text}"
    );
    assert!(!text.contains("new_a_"), "{text}");

    harness.set_props::<SelectedDiffHost>(SelectedDiffHostProps {
        context: Context {
            directory: None,
            file: Some(Rc::new(first.clone())),
            ..first_context
        },
    });
    wait_pool(&pool, &mut harness);
    assert!(harness.screen().join("\n").contains("new_a_00"));
    harness.set_props::<SelectedDiffHost>(SelectedDiffHostProps {
        context: second_context,
    });
    wait_pool(&pool, &mut harness);
    assert_eq!(harness.screen(), second_screen);
}

#[test]
fn selecting_a_directory_shows_all_changed_files_and_a_file_keeps_the_regular_viewer() {
    let (mut harness, services) = setup(1);

    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);
    let cards = harness
        .screen()
        .iter()
        .map(|line| line.chars().skip(35).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(cards.contains("src/a.rs"), "{cards}");
    assert!(cards.contains("src/b.rs"), "{cards}");
    assert!(cards.contains("src/new.rs"), "{cards}");
    assert!(cards.contains("new_a_marker"), "{cards}");
    assert!(cards.contains("added_new_marker_00"), "{cards}");
    assert!(
        !cards.contains("z-readme.rs"),
        "files outside the directory are omitted: {cards}"
    );

    let selected_file_row = harness
        .screen()
        .iter()
        .position(|line| line.chars().take(32).collect::<String>().contains("a.rs"))
        .expect("Explorer lists src/a.rs");
    harness.click(2, selected_file_row as u16).force_draw();
    wait(&services, &mut harness);

    let file_view = harness.screen().join("\n");
    assert!(file_view.contains("new_a_marker"), "{file_view}");
    assert!(
        !file_view.contains("new_b_marker"),
        "directory cards remain visible: {file_view}"
    );
}

/// The paths a diff service has read, in order.
type Reads = Arc<Mutex<Vec<String>>>;

/// A directory of `count` files with `lines` changed lines each, shown in a
/// viewer of `height` rows. Returns the paths read so far.
fn directory_viewer(count: usize, lines: usize, height: u16) -> (Harness, WorkPool, Reads) {
    let files: Vec<File> = (0..count)
        .map(|index| file(&format!("dir/{index}.rs")))
        .collect();
    let text = |marker: &str| {
        (0..lines)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let contents: Vec<_> = files
        .iter()
        .map(|file| make_diff(file.clone(), &text("old"), &text("new")))
        .collect();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let read_paths = Arc::clone(&reads);
    let pool = WorkPool::new();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        read_paths
            .lock()
            .unwrap()
            .push(file.path().as_str().to_owned());
        contents
            .iter()
            .find(|content| content.file() == file)
            .cloned()
            .ok_or_else(|| format!("cannot read {}", file.path()))
    }));
    let context = Context {
        directory: Some(Rc::new(DirectorySelection {
            path: RepoPath::new("dir", Path::new("/repo")),
            revs: files[0].revs().clone(),
            files: Rc::new(files),
        })),
        diff: Some(Rc::clone(&diff)),
        ..Context::default()
    };
    let mut harness =
        Harness::new::<SelectedDiffHost>(SelectedDiffHostProps { context }, 80, height);
    wait_pool(&pool, &mut harness);
    (harness, pool, reads)
}

#[test]
fn a_file_is_read_only_when_the_end_of_the_cards_comes_into_view() {
    let sorted_reads = |reads: &Mutex<Vec<String>>| {
        let mut v = reads.lock().unwrap().clone();
        v.sort();
        v
    };
    let (mut harness, pool, reads) = directory_viewer(6, 20, 11);
    assert_eq!(
        sorted_reads(&reads),
        ["dir/0.rs", "dir/1.rs", "dir/2.rs", "dir/3.rs"]
    );

    // Scroll partway down; the end line is still below the viewport.
    for _ in 0..10 {
        harness.wheel(40, 5, 1).force_draw();
    }
    wait_pool(&pool, &mut harness);
    assert_eq!(
        sorted_reads(&reads),
        ["dir/0.rs", "dir/1.rs", "dir/2.rs", "dir/3.rs"]
    );

    // Scroll until the end line comes into view; the next batch loads.
    for _ in 0..30 {
        harness.wheel(40, 5, 3).force_draw();
    }
    wait_pool(&pool, &mut harness);
    assert_eq!(
        sorted_reads(&reads),
        [
            "dir/0.rs", "dir/1.rs", "dir/2.rs", "dir/3.rs", "dir/4.rs", "dir/5.rs"
        ]
    );
}

#[test]
fn short_files_keep_loading_until_the_view_is_full() {
    let (mut harness, _pool, reads) = directory_viewer(3, 1, 30);
    let mut recorded = reads.lock().unwrap().clone();
    recorded.sort();
    assert_eq!(recorded, ["dir/0.rs", "dir/1.rs", "dir/2.rs"]);
    let screen = harness.screen().join("\n");
    for index in 0..3 {
        assert!(screen.contains(&format!("dir/{index}.rs")), "{screen}");
    }
    assert!(!screen.contains("Loading directory diffs…"), "{screen}");
}

#[test]
fn a_file_that_cannot_be_read_is_reported_and_the_next_one_still_loads() {
    let good = file("dir/good.rs");
    let bad = file("dir/bad.rs");
    let (diff, pool) = fake_diff(vec![make_diff(good.clone(), "a", "b")]);
    let context = Context {
        directory: Some(Rc::new(DirectorySelection {
            path: RepoPath::new("dir", Path::new("/repo")),
            revs: good.revs().clone(),
            files: Rc::new(vec![bad, good]),
        })),
        diff: Some(Rc::clone(&diff)),
        ..Context::default()
    };
    let mut harness = Harness::new::<SelectedDiffHost>(SelectedDiffHostProps { context }, 80, 20);
    wait_pool(&pool, &mut harness);

    let screen = harness.screen().join("\n");
    assert!(screen.contains("cannot read dir/bad.rs"), "{screen}");
    assert!(screen.contains("dir/good.rs"), "{screen}");
}

#[test]
fn only_one_batch_is_read_at_a_time_while_the_end_line_comes_and_goes() {
    let files: Vec<File> = (0..6)
        .map(|index| file(&format!("dir/{index}.rs")))
        .collect();
    let text = |marker: &str| {
        (0..20)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let contents: Vec<_> = files
        .iter()
        .map(|file| make_diff(file.clone(), &text("old"), &text("new")))
        .collect();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let read_paths = Arc::clone(&reads);
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let pool = WorkPool::new();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        read_paths
            .lock()
            .unwrap()
            .push(file.path().as_str().to_owned());
        if file.path().as_str() == "dir/4.rs" {
            released.lock().unwrap().recv().unwrap();
        }
        Ok(contents
            .iter()
            .find(|content| content.file() == file)
            .cloned()
            .unwrap())
    }));
    let context = Context {
        directory: Some(Rc::new(DirectorySelection {
            path: RepoPath::new("dir", Path::new("/repo")),
            revs: files[0].revs().clone(),
            files: Rc::new(files),
        })),
        diff: Some(Rc::clone(&diff)),
        ..Context::default()
    };
    let mut harness = Harness::new::<SelectedDiffHost>(SelectedDiffHostProps { context }, 80, 11);
    wait_pool(&pool, &mut harness);
    // Scroll until the second batch (dir/4.rs, dir/5.rs) starts loading.
    for _ in 0..30 {
        harness.wheel(40, 5, 3).force_draw();
    }
    // The second batch is in flight. Move the end line out of view and back.
    for lines in [-1, -1, 1, 1] {
        harness.wheel(40, 5, lines).force_draw();
    }
    release.send(()).unwrap();
    wait_pool(&pool, &mut harness);

    let mut recorded = reads.lock().unwrap().clone();
    recorded.sort();
    assert_eq!(
        recorded,
        [
            "dir/0.rs", "dir/1.rs", "dir/2.rs", "dir/3.rs", "dir/4.rs", "dir/5.rs"
        ]
    );
}

#[test]
fn directory_cards_render_added_deleted_untracked_empty_and_modified_files_and_scroll_horizontally()
{
    let revs = Revs::worktree_against(CommitHash::new("base"));
    let long_added_line = format!(
        "pub const ADDED_LONG: &str = \"{}TAIL_MARKER\";",
        "abcd_".repeat(16)
    );
    let added = File::added(
        RepoPath::new("src/added.rs", Path::new("/repo")),
        revs.clone(),
    )
    .set_stats(Stats::new(2, 0));
    let empty_added = File::added(
        RepoPath::new("src/empty.rs", Path::new("/repo")),
        revs.clone(),
    );
    let deleted = File::deleted(
        RepoPath::new("src/deleted.rs", Path::new("/repo")),
        revs.clone(),
    )
    .set_stats(Stats::new(0, 2));
    let untracked = File::added(
        RepoPath::new("src/untracked.rs", Path::new("/repo")),
        revs.clone(),
    )
    .set_change_type(ChangeType::Untracked);
    let modified = file("src/modified.rs");

    let files = vec![
        added.clone(),
        empty_added.clone(),
        deleted.clone(),
        untracked.clone(),
        modified.clone(),
    ];
    let (diff, pool) = fake_diff(vec![
        single_file(
            added,
            &[long_added_line.as_str(), "fn added_second_line() {}"],
        ),
        single_file(empty_added, &[]),
        single_file(
            deleted,
            &["fn deleted_first_line() {}", "fn deleted_second_line() {}"],
        ),
        single_file(untracked, &["fn untracked_full_line() {}"]),
        make_diff(modified, "fn old_mod() {}", "fn new_mod() {}"),
    ]);
    let mut config = config::Config::default();
    config.ui.wrap = false;
    let context = Context {
        config: Rc::new(config),
        theme: Rc::new(Theme::DARK),
        directory: Some(Rc::new(DirectorySelection {
            path: RepoPath::new("src", Path::new("/repo")),
            revs,
            files: Rc::new(files),
        })),
        diff: Some(Rc::clone(&diff)),
        ..Context::default()
    };
    let mut harness = Harness::new::<SelectedDiffHost>(SelectedDiffHostProps { context }, 72, 32);
    wait_pool(&pool, &mut harness);

    let screen = harness.screen().join("\n");
    assert!(
        screen.contains(" A src/added.rs") && screen.contains("+2 "),
        "{screen}"
    );
    assert!(
        !screen.contains("-0"),
        "added card should not show -0: {screen}"
    );
    assert!(screen.contains("fn added_second_line() {}"), "{screen}");
    assert!(screen.contains(" A src/empty.rs"), "{screen}");
    assert!(
        screen.contains(" D src/deleted.rs") && screen.contains("-2 "),
        "{screen}"
    );
    assert!(
        !screen.contains("+0"),
        "deleted card should not show +0: {screen}"
    );
    assert!(screen.contains("fn deleted_first_line() {}"), "{screen}");
    assert!(screen.contains("fn deleted_second_line() {}"), "{screen}");
    assert!(screen.contains(" A src/untracked.rs"), "{screen}");
    assert!(screen.contains("fn untracked_full_line() {}"), "{screen}");
    assert!(screen.contains(" M src/modified.rs"), "{screen}");
    assert!(screen.contains("fn new_mod() {}"), "{screen}");

    // Empty file card renders cleanly as a 3-row box (top border, header, bottom border).
    let lines = harness.screen();
    let empty_header = lines
        .iter()
        .position(|line| line.contains("src/empty.rs"))
        .expect("empty card header");
    assert!(lines[empty_header - 1].contains('╭'), "{screen}");
    assert!(lines[empty_header + 1].contains('╰'), "{screen}");

    // Horizontal scrolling (`l` / `h`) works inside the focused SingleFile card when `wrap = false`.
    assert!(!screen.contains("TAIL_MARKER"), "{screen}");
    for _ in 0..60 {
        harness.press(loom::crokey::key!(l));
    }
    harness.force_draw();
    let scrolled_right = harness.screen().join("\n");
    assert!(
        scrolled_right.contains("TAIL_MARKER"),
        "SingleFile card did not scroll right: {scrolled_right}"
    );
    // Gutter line number stays pinned while code scrolls horizontally.
    let code_row = harness
        .screen()
        .into_iter()
        .find(|line| line.contains("TAIL_MARKER"))
        .expect("scrolled code row");
    assert!(
        code_row.contains("  1 "),
        "gutter scrolled away: {code_row}"
    );

    for _ in 0..60 {
        harness.press(loom::crokey::key!(h));
    }
    harness.force_draw();
    let scrolled_left = harness.screen().join("\n");
    assert!(
        scrolled_left.contains("pub const ADDED_LONG"),
        "SingleFile card did not scroll back left: {scrolled_left}"
    );

    // Toggling layout (`t`) switches two-sided cards to Inline while keeping SingleFile cards intact.
    harness.press(loom::crokey::key!(t)).force_draw();
    let inline_screen = harness.screen().join("\n");
    assert!(
        inline_screen.contains("fn untracked_full_line() {}"),
        "{inline_screen}"
    );
    assert!(
        inline_screen.contains("fn deleted_first_line() {}"),
        "{inline_screen}"
    );
    assert!(inline_screen.contains("fn new_mod() {}"), "{inline_screen}");
}

#[test]
fn directory_with_only_added_and_untracked_files_renders_their_cards() {
    let revs = Revs::worktree_against(CommitHash::new("base"));
    let added = File::added(
        RepoPath::new("new_dir/first.rs", Path::new("/repo")),
        revs.clone(),
    )
    .set_stats(Stats::new(2, 0));
    let untracked = File::added(
        RepoPath::new("new_dir/second.rs", Path::new("/repo")),
        revs.clone(),
    )
    .set_change_type(ChangeType::Untracked);
    let files = vec![added.clone(), untracked.clone()];
    let services = fake_services(
        vec![files],
        vec![
            single_file(added, &["pub fn first_added() -> usize {", "    1", "}"]),
            single_file(untracked, &["pub fn second_untracked() {}"]),
        ],
    );
    let mut harness = Harness::new::<ExplorerDiffHost>(
        ExplorerDiffHostProps {
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
        },
        100,
        20,
    );
    wait(&services, &mut harness);

    // Select `new_dir` in Explorer.
    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);

    let pane = harness
        .screen()
        .iter()
        .map(|line| line.chars().skip(35).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(pane.contains("new_dir/first.rs"), "{pane}");
    assert!(pane.contains("pub fn first_added() -> usize {"), "{pane}");
    assert!(pane.contains("new_dir/second.rs"), "{pane}");
    assert!(pane.contains("pub fn second_untracked() {}"), "{pane}");
}

#[test]
fn app_folder_view_isolates_inner_card_focus_aligns_header_and_pins_sticky_header() {
    let text = |marker: &str, count: usize| {
        (1..=count)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let first = file("src/alpha.rs").set_stats(Stats::new(8, 8));
    let second = file("src/beta.rs").set_stats(Stats::new(8, 8));
    let files = vec![first.clone(), second.clone()];
    let services = fake_services(
        vec![files],
        vec![
            make_diff(first, &text("old_a", 8), &text("new_a", 8)),
            make_diff(second, &text("old_b", 8), &text("new_b", 8)),
        ],
    );
    let mut config = config::Config::default();
    config.ui.explorer_width = 30;
    config.ui.theme = "catppuccin-mocha".to_owned();
    let mut harness = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: ui::RevisionRange::Worktree,
            config: Rc::new(config),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
            watcher: Rc::new(ui::services::WatcherService::fake()),
        },
        100,
        16,
    );
    wait(&services, &mut harness);

    let theme = Theme::named("catppuccin-mocha").unwrap();
    let focused_fg = theme.normal.patch(theme.border_focused).fg;
    let unfocused_fg = theme.normal.patch(theme.border).fg;
    let outer_x: u16 = 34;
    let card_x: u16 = 35;

    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);

    // 1. Horizontal alignment: `` at `(outer_x + 3, 2)` aligns strictly above `M` at `(outer_x + 3, 4)`,
    //    and `▾` at `(96, 2)` aligns with `-8`'s `'8'` at `(96, 4)`!
    assert_eq!(
        harness.cells().cell((outer_x + 3, 2)).unwrap().symbol(),
        "\u{e5fe}"
    );
    assert_eq!(
        harness.cells().cell((outer_x + 3, 4)).unwrap().symbol(),
        "M"
    );
    assert_eq!(harness.cells().cell((96, 2)).unwrap().symbol(), "▾");
    assert_eq!(harness.cells().cell((96, 4)).unwrap().symbol(), "8");

    // 1b. Inner card header uses default `theme.normal.bg` (not `theme.status.bg`), matching outer `DiffHeader`!
    assert_eq!(harness.style_at(card_x + 4, 4).bg, theme.normal.bg);
    assert_ne!(harness.style_at(card_x + 4, 4).bg, theme.status.bg);
    assert_eq!(harness.style_at(card_x + 4, 4).fg, Some(theme.tree.name));

    // 2. Two-pane Tab focus (`Explorer` <-> `DiffCards`) + click-to-focus individual `DiffCard`:
    //    - Initially Explorer has focus (`(0, 1)` focused, outer right `(outer_x, 1)` calm, Card 0 `(card_x, 3)` calm).
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);

    //    - Pressing Tab ONCE from Explorer focuses `DiffCards` and lights up ONLY the outer `<Border>`,
    //      while Card 0 stays calm (`unfocused_fg`)!
    harness.press(loom::crokey::key!(tab)).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);

    //    - Pressing Tab AGAIN returns directly to Explorer in 1 press!
    harness.press(loom::crokey::key!(tab)).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    //    - Clicking inside Card 0 focuses ONLY Card 0 (`focused_fg`), while outer `<Border>` turns calm:
    harness.click(card_x + 4, 5).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);

    //    - Pressing Esc inside Card 0 steps focus back out to `DiffCards`'s outer `<Border>`:
    harness.press(loom::crokey::key!(esc)).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);

    //    - Clicking Card 0 again re-focuses Card 0:
    harness.click(card_x + 4, 5).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);

    // 3. CSS-sticky inner card header + 1-row push-off:
    //    Card 0 has 8 diff lines -> height = 11 (`start_y = 0`, `bottom_y = 10`).
    //    First `j` (`scroll_y = 1`) brings the end line into view so Card 1 lazy-loads,
    //    then 3 more `j`s reach `scroll_y = 4`:
    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);
    for _ in 0..3 {
        harness.press(loom::crokey::key!(j));
    }
    harness.force_draw();
    assert_eq!(harness.cells().cell((card_x, 3)).unwrap().symbol(), "╭");
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 3).fg, unfocused_fg);
    assert!(harness.screen_line(4).contains(" M src/alpha.rs"));
    assert_eq!(harness.style_at(card_x + 4, 4).bg, theme.normal.bg);
    assert!(harness.screen_line(5).contains("old_a_05"));

    //    Scroll to push-off tick (`scroll_y = 9 == bottom_y - 1`):
    //    `y = 3` shows `│ M src/alpha.rs ... │` (1-row sticky header), `y = 4` shows Card 0's `╰───╯`,
    //    and `y = 5` is immediately Card 1's `╭───╮` (`gap: 0` adjacent borders)!
    for _ in 0..5 {
        harness.press(loom::crokey::key!(j));
    }
    harness.force_draw();
    assert_eq!(harness.cells().cell((card_x, 3)).unwrap().symbol(), "│");
    assert!(harness.screen_line(3).contains(" M src/alpha.rs"));
    assert_eq!(harness.cells().cell((card_x, 4)).unwrap().symbol(), "╰");
    assert_eq!(harness.cells().cell((card_x, 5)).unwrap().symbol(), "╭");
    assert_eq!(harness.style_at(card_x, 5).fg, unfocused_fg);

    //    Clicking inside Card 1 moves focus to Card 1 (`y = 5` lights up, Card 0 at `y = 3` turns calm):
    harness.click(card_x + 4, 7).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 5).fg, focused_fg);

    //    Pressing Tab while Card 1 is focused jumps directly to Explorer in 1 press (never trapped inside cards)!
    harness.press(loom::crokey::key!(tab)).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    //    Resize taller (`100x30`) so empty space appears below Card 1, click Card 0, then click below Card 1:
    //    clicking blank space below the last card focuses `DiffCards`'s outer `<Border>`!
    harness.resize(100, 30).force_draw();
    harness.click(card_x + 4, 5).force_draw();
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);
    harness.click(card_x + 4, 27).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 14).fg, unfocused_fg);
    harness.resize(100, 16).force_draw();

    //    Single-file mode still lights up the outer right `<Border>` when focused!
    harness.press(loom::crokey::key!(tab)).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);
    harness.press(loom::crokey::key!(tab)).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
}

#[test]
fn directory_cards_and_single_file_view_and_picker_share_cached_diff_and_spans_on_frame_zero() {
    let first = file("src/a.rs");
    let second = file("src/b.rs");
    let reads = Arc::new(Mutex::new(Vec::new()));
    let reads_in_worker = Arc::clone(&reads);
    let pool = WorkPool::new();
    let vcs = Rc::new(ui::services::VcsService::fake(
        pool.clone(),
        {
            let files = vec![first.clone(), second.clone()];
            move |_| Ok(files.clone())
        },
        |_, _| Ok(Vec::new()),
    ));
    let syntax = Rc::new(ui::services::SyntaxService::new(pool.clone()));
    let first_diff = make_diff(
        first.clone(),
        "fn alpha() -> usize { 1 }",
        "fn alpha() -> usize { 2 }",
    );
    let second_diff = make_diff(
        second.clone(),
        "fn beta() -> usize { 3 }",
        "fn beta() -> usize { 4 }",
    );
    let diff = Rc::new(DiffService::fake(pool.clone(), move |requested| {
        reads_in_worker
            .lock()
            .unwrap()
            .push(requested.path().as_str().to_owned());
        match requested.path().as_str() {
            "src/a.rs" => Ok(first_diff.clone()),
            "src/b.rs" => Ok(second_diff.clone()),
            other => Err(format!("unexpected {other}")),
        }
    }));
    let services = FakeServices {
        pool,
        vcs: Rc::clone(&vcs),
        diff: Rc::clone(&diff),
        syntax: Rc::clone(&syntax),
    };
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut app = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: vcs::RevisionRange::Worktree,
            config: Rc::new(config::Config::default()),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs,
            diff,
            syntax,
            watcher,
        },
        110,
        20,
    );
    wait(&services, &mut app);

    // Select `src` directory: both cards load and highlight.
    app.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut app);
    let mut recorded = reads.lock().unwrap().clone();
    recorded.sort();
    assert_eq!(recorded, ["src/a.rs", "src/b.rs"]);

    // Step to `src/a.rs` single-file view: Frame 0 renders diff + syntax colors synchronously without `wait`!
    app.press(loom::crokey::key!(j)).force_draw();
    let frame0 = app.screen().join("\n");
    assert!(!frame0.contains("Loading file"), "{frame0}");
    assert!(frame0.contains("fn alpha()"), "{frame0}");
    assert!(
        !services.is_busy(),
        "cache hit should not schedule worker jobs"
    );
    assert_eq!(reads.lock().unwrap().len(), 2);

    // Verify syntax spans are already present on Frame 0 (coloured fg != normal fg).
    let normal_fg = Theme::DARK.normal.fg;
    let viewer_area = app.area_of("DiffViewer").expect("DiffViewer area");
    let has_syntax_colour = (viewer_area.y + 1..viewer_area.bottom()).any(|y| {
        (viewer_area.x..viewer_area.right()).any(|x| {
            app.cells().cell((x, y)).is_some_and(|cell| {
                cell.symbol().chars().any(char::is_alphabetic) && cell.style().fg != normal_fg
            })
        })
    });
    assert!(has_syntax_colour, "expected cached syntax spans on Frame 0");

    // Open `RevisionPicker` (`a`) and close (`Esc`): Frame 0 restores `src/a.rs` with zero loading flash!
    app.press(loom::crokey::key!(a)).force_draw();
    assert!(app.area_of("DiffViewer").is_none());
    app.press(loom::crokey::key!(esc)).force_draw();
    let restored = app.screen().join("\n");
    assert!(!restored.contains("Loading file"), "{restored}");
    assert!(restored.contains("fn alpha()"), "{restored}");
    assert_eq!(reads.lock().unwrap().len(), 2);

    // Navigate back up to `src` directory (`k`): both cached cards open synchronously on Frame 0!
    app.press(loom::crokey::key!(k)).force_draw();
    let dir_frame0 = app.screen().join("\n");
    assert!(
        !dir_frame0.contains("Loading directory diffs"),
        "{dir_frame0}"
    );
    assert!(
        dir_frame0.contains("src/a.rs") && dir_frame0.contains("src/b.rs"),
        "{dir_frame0}"
    );
    assert_eq!(reads.lock().unwrap().len(), 2);
}

#[test]
fn explorer_neighbor_prefetch_renders_adjacent_files_and_directories_on_frame_zero() {
    let a1 = file("alpha/a1.rs");
    let a2 = file("alpha/a2.rs");
    let a3 = file("alpha/a3.rs");
    let services = fake_services(
        vec![vec![a1.clone(), a2.clone(), a3.clone()]],
        vec![
            make_diff(
                a1,
                "pub fn a1() -> usize { 1 }",
                "pub fn a1() -> usize { 10 }",
            ),
            make_diff(
                a2,
                "pub fn a2() -> usize { 2 }",
                "pub fn a2() -> usize { 20 }",
            ),
            make_diff(
                a3,
                "pub fn a3() -> usize { 3 }",
                "pub fn a3() -> usize { 30 }",
            ),
        ],
    );
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut app = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: vcs::RevisionRange::Worktree,
            config: Rc::new(config::Config::default()),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
            watcher,
        },
        110,
        24,
    );

    // Initial Tree-mode settle at Heading (row 0) prefetches `alpha`'s cards in the background!
    wait(&services, &mut app);

    // Pressing `j` onto `alpha` directory renders all 3 cards on Frame 0 with zero loading flash!
    app.press(loom::crokey::key!(j)).force_draw();
    let alpha_screen = app.screen().join("\n");
    assert!(
        alpha_screen.contains("alpha/a1.rs")
            && alpha_screen.contains("alpha/a2.rs")
            && alpha_screen.contains("alpha/a3.rs"),
        "expected prefetched directory batch on Frame 0:\n{alpha_screen}"
    );
    assert!(
        !alpha_screen.contains("Loading directory diffs"),
        "{alpha_screen}"
    );

    // Pressing `j` onto `alpha/a1.rs` renders it on Frame 0 with zero loading flash!
    app.press(loom::crokey::key!(j)).force_draw();
    let a1_screen = app.screen().join("\n");
    assert!(!a1_screen.contains("Loading file"), "{a1_screen}");
    assert!(a1_screen.contains("pub fn a1()"), "{a1_screen}");
}

#[test]
fn clicking_diff_card_scrolls_only_that_card_horizontally() {
    let long_line = |prefix: &str| format!("{prefix}_{}", "z".repeat(80));
    let first = file("src/alpha.rs");
    let second = file("src/beta.rs");
    let files = vec![first.clone(), second.clone()];
    let services = fake_services(
        vec![files],
        vec![
            make_diff(first, &long_line("LEFT_ALPHA"), &long_line("RIGHT_ALPHA")),
            make_diff(second, &long_line("LEFT_BETA"), &long_line("RIGHT_BETA")),
        ],
    );
    let mut config = config::Config::default();
    config.ui.explorer_width = 24;
    config.ui.wrap = false;
    let mut harness = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: ui::RevisionRange::Worktree,
            config: Rc::new(config),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
            watcher: Rc::new(ui::services::WatcherService::fake()),
        },
        100,
        16,
    );
    wait(&services, &mut harness);

    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);

    let before = harness.screen().join("\n");
    assert!(before.contains("LEFT_ALPHA"), "{before}");
    assert!(before.contains("LEFT_BETA"), "{before}");

    // Click inside Card 0 (`src/alpha.rs`, row 5) and press `l` to scroll horizontally:
    // only Card 0 scrolls; Card 1 (`LEFT_BETA`) stays at `x = 0`!
    harness.click(30, 5).force_draw();
    for _ in 0..12 {
        harness.press(loom::crokey::key!(l));
    }
    harness.force_draw();
    let scrolled = harness.screen().join("\n");
    assert!(!scrolled.contains("LEFT_ALPHA"), "{scrolled}");
    assert!(scrolled.contains("LEFT_BETA"), "{scrolled}");

    // `h` scrolls Card 0 back to `x = 0`.
    for _ in 0..12 {
        harness.press(loom::crokey::key!(h));
    }
    harness.force_draw();
    let restored = harness.screen().join("\n");
    assert!(restored.contains("LEFT_ALPHA"), "{restored}");
}

#[test]
fn clicking_diff_header_and_border_focuses_right_container_and_revision_header_keeps_focus() {
    let lines = |marker: &str, count: usize| {
        (1..=count)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let first = file("src/alpha.rs").set_stats(Stats::new(30, 30));
    let second = file("src/beta.rs").set_stats(Stats::new(8, 8));
    let files = vec![first.clone(), second.clone()];
    let services = fake_services(
        vec![files],
        vec![
            make_diff(first, &lines("old_a", 30), &lines("new_a", 30)),
            make_diff(second, &lines("old_b", 8), &lines("new_b", 8)),
        ],
    );
    let mut config = config::Config::default();
    config.ui.explorer_width = 30;
    config.ui.theme = "catppuccin-mocha".to_owned();
    let mut harness = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: ui::RevisionRange::Worktree,
            config: Rc::new(config),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
            watcher: Rc::new(ui::services::WatcherService::fake()),
        },
        100,
        16,
    );
    wait(&services, &mut harness);

    let theme = Theme::named("catppuccin-mocha").unwrap();
    let focused_fg = theme.normal.patch(theme.border_focused).fg;
    let unfocused_fg = theme.normal.patch(theme.border).fg;
    let outer_x: u16 = 34;
    let card_x: u16 = 35;

    // Select `src` directory -> folder mode. Explorer is initially focused.
    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    // 1. Clicking `DiffHeader` (`y = 2`) from Explorer focuses outer `DiffCards`:
    //    outer right border lights up, Explorer blurs, and `j` scrolls `DiffCards`!
    harness.click(outer_x + 4, 2).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);
    harness.press(loom::crokey::key!(j)).force_draw();
    assert!(!harness.screen_line(5).contains("old_a_01"));

    // 2. Click inside Card 0 -> Card 0 lights up, outer border turns calm;
    //    then click `DiffHeader` (`y = 2`) -> focus returns to outer `DiffCards`!
    harness.click(card_x + 4, 5).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);

    harness.click(outer_x + 4, 2).force_draw();
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    assert_eq!(harness.style_at(card_x, 3).fg, unfocused_fg);

    // 3. Click non-focusable `RevisionHeader` (`y = 0`): focus stays on `DiffCards`, NOT Explorer!
    harness.click(60, 0).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);

    // 4. Click Explorer, then click outer right `<Border>` 1-cell top edge (`y = 1`):
    //    focuses `DiffCards`!
    harness.click(2, 2).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    harness.click(outer_x + 4, 1).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);

    // 5. Single-file mode: from Explorer focus, click `DiffHeader` (`y = 2`) -> focuses file viewer;
    //    also from Explorer focus, clicking `View ▾` pill opens menu AND focuses right pane so `Esc` closes it!
    harness.click(2, 4).force_draw();
    wait(&services, &mut harness);
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    harness.click(outer_x + 4, 2).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);
    harness.press(loom::crokey::key!(j)).force_draw();
    assert!(
        harness.screen_line(3).contains("old_a_02"),
        "{}",
        harness.screen().join("\n")
    );

    harness.click(2, 4).force_draw();
    assert_eq!(harness.style_at(0, 1).fg, focused_fg);
    let line2 = harness.screen_line(2);
    let view_byte = line2.find("View").expect("View pill");
    let view_x = line2[..view_byte].chars().count() as u16;
    harness.click(view_x + 1, 2).force_draw();
    assert!(harness.screen().iter().any(|l| l.contains("Side by side")));
    assert_eq!(harness.style_at(outer_x, 1).fg, focused_fg);

    harness.press(loom::crokey::key!(esc)).force_draw();
    assert!(!harness.screen().iter().any(|l| l.contains("Side by side")));
}

#[test]
fn scrolling_focused_diff_card_out_of_view_falls_back_to_diff_cards() {
    let lines = |marker: &str, count: usize| {
        (1..=count)
            .map(|line| format!("{marker}_{line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let first = file("src/alpha.rs").set_stats(Stats::new(8, 8));
    let second = file("src/beta.rs").set_stats(Stats::new(20, 20));
    let files = vec![first.clone(), second.clone()];
    let services = fake_services(
        vec![files],
        vec![
            make_diff(first, &lines("old_a", 8), &lines("new_a", 8)),
            make_diff(second, &lines("old_b", 20), &lines("new_b", 20)),
        ],
    );
    let mut config = config::Config::default();
    config.ui.explorer_width = 30;
    config.ui.theme = "catppuccin-mocha".to_owned();
    let mut harness = Harness::new::<ui::components::App>(
        ui::components::AppProps {
            repo_name: Some(Rc::from("repo")),
            revision_range: ui::RevisionRange::Worktree,
            config: Rc::new(config),
            keybindings: Rc::new(ui::KeyMap::default()),
            vcs: Rc::clone(&services.vcs),
            diff: Rc::clone(&services.diff),
            syntax: Rc::clone(&services.syntax),
            watcher: Rc::new(ui::services::WatcherService::fake()),
        },
        100,
        16,
    );
    wait(&services, &mut harness);

    let theme = Theme::named("catppuccin-mocha").unwrap();
    let focused_fg = theme.normal.patch(theme.border_focused).fg;
    let unfocused_fg = theme.normal.patch(theme.border).fg;
    let outer_x: u16 = 34;
    let card_x: u16 = 35;

    harness.press(loom::crokey::key!(j)).force_draw();
    wait(&services, &mut harness);

    // Click inside Card 0 -> Card 0 focused.
    harness.click(card_x + 4, 5).force_draw();
    assert_eq!(harness.style_at(card_x, 3).fg, focused_fg);
    assert_eq!(harness.style_at(outer_x, 1).fg, unfocused_fg);

    // Scroll Card 0 completely off-screen (Card 0 height = 11, wheel_step = 3 -> 4 wheel ticks = y 12).
    // First tick loads Card 1; subsequent ticks unmount Card 0.
    harness.wheel(outer_x + 4, 5, 1).force_draw();
    wait(&services, &mut harness);
    for _ in 0..4 {
        harness.wheel(outer_x + 4, 5, 1).force_draw();
    }
    assert!(!harness.screen().iter().any(|l| l.contains("src/alpha.rs")));

    // Focus stays in the right pane (NOT jumping to `Explorer`), and `j` still scrolls `DiffCards`!
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);
    let before_j = harness.screen().join("\n");
    harness.press(loom::crokey::key!(j)).force_draw();
    assert_ne!(harness.screen().join("\n"), before_j);
}
