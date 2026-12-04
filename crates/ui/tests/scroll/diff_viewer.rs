use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, mpsc};

use loom::testing::Harness;
use loom::{
    Bubble, Column, ColumnProps, Layout, Listeners, Node, Row, RowProps, Scope, component, rsx,
    use_state,
};
use ui::Theme;
use ui::components::diff_viewer::{DiffViewer, DiffViewerProps};
use ui::components::{Context, Explorer, Ui, UiProps};
use ui::services::WatcherService;
use ui::services::{DiffService, WorkPool};

use crate::fake_services::{fake_diff, wait_pool};

fn file(path: &str) -> file_types::File {
    file_types::File::unchanged_path(
        file_types::RepoPath::new(path, Path::new("/repo")),
        file_types::Revs::worktree_against(file_types::CommitHash::new("abc")),
    )
}

fn make_diff(file: file_types::File) -> diff::DiffContent {
    make_diff_with_lines(file, &["hello", "world"], &["hello", "world"])
}

fn make_diff_with_lines(
    file: file_types::File,
    original: &[&str],
    modified: &[&str],
) -> diff::DiffContent {
    let diff = diff::compute(original, modified, diff::Settings::default()).expect("a diff");
    let alignment = diff::align(diff, original, modified).expect("alignment");
    diff::DiffContent::Diff(diff::Diff { file, alignment })
}

fn make_single(file: file_types::File) -> diff::DiffContent {
    make_single_with_text(file, "untracked body")
}

fn make_single_with_text(file: file_types::File, text: &str) -> diff::DiffContent {
    diff::DiffContent::SingleFile(diff::SingleFile {
        file,
        lines: Arc::new(vec![text.to_owned()]),
    })
}

fn with_response(file: file_types::File, content: diff::DiffContent) -> Harness {
    with_response_at(file, content, 60, 10)
}

#[component]
fn TestDiffViewerHost(scope: &mut Scope, context: Context) -> Node {
    let (viewer_mode, set_viewer_mode) = use_state(scope, || match context.config.ui.viewer_mode {
        config::ViewerMode::SideBySide => file_types::ViewerMode::SideBySide,
        config::ViewerMode::Inline => file_types::ViewerMode::Inline,
    });
    let (wrap, set_wrap) = use_state(scope, || context.config.ui.wrap);
    let keys = Listeners::new().on_key(move |k| {
        if k == crokey::key!(t) {
            set_viewer_mode.update(|mode| *mode = mode.other());
            Bubble::Stop
        } else if k == crokey::key!(w) {
            set_wrap.update(|wrapped| *wrapped = !*wrapped);
            Bubble::Stop
        } else {
            Bubble::Continue
        }
    });
    rsx! {
        Ui {
            value: context.clone(),
            Column {
                listeners: keys,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
            }
        }
    }
}

fn with_response_at(
    file: file_types::File,
    content: diff::DiffContent,
    width: u16,
    height: u16,
) -> Harness {
    let (diff, pool) = fake_diff(vec![content]);
    let mut harness = Harness::new::<TestDiffViewerHost>(
        TestDiffViewerHostProps {
            context: Context {
                theme: Rc::new(Theme::DARK),
                file: Some(Rc::new(file)),
                diff: Some(diff.clone()),
                ..Context::default()
            },
        },
        width,
        height,
    );
    wait_pool(&pool, &mut harness);
    harness
}

#[component]
fn ViewerHost(
    scope: &mut Scope,
    file: Rc<file_types::File>,
    diff: Rc<DiffService>,
    watcher: Rc<WatcherService>,
) -> Node {
    let (viewer_mode, set_viewer_mode) = use_state(scope, || file_types::ViewerMode::SideBySide);
    let (wrap, set_wrap) = use_state(scope, || true);
    rsx! {
        Ui {
            value: Context {
                theme: Rc::new(Theme::DARK),
                file: Some(Rc::clone(file)),
                diff: Some(Rc::clone(diff)),
                watcher: Some(Rc::clone(watcher)),
                ..Context::default()
            },
            DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
        }
    }
}

#[component]
fn ExplorerAndViewerHost(
    scope: &mut Scope,
    file: Rc<file_types::File>,
    diff: Rc<DiffService>,
    watcher: Rc<WatcherService>,
) -> Node {
    let (viewer_mode, set_viewer_mode) = use_state(scope, || file_types::ViewerMode::SideBySide);
    let (wrap, set_wrap) = use_state(scope, || true);
    rsx! {
        Ui {
            value: Context {
                theme: Rc::new(Theme::DARK),
                file: Some(Rc::clone(file)),
                diff: Some(Rc::clone(diff)),
                watcher: Some(Rc::clone(watcher)),
                ..Context::default()
            },
            Row {
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Explorer {}
                DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap }
            }
        }
    }
}

#[test]
fn no_file_shows_welcome() {
    let mut harness = Harness::new::<TestDiffViewerHost>(
        TestDiffViewerHostProps {
            context: Context {
                theme: Rc::new(Theme::DARK),
                ..Context::default()
            },
        },
        60,
        10,
    );
    let text = harness.screen().join("\n");

    assert!(text.contains("Select a file"), "got {text:?}");
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let selected = file("selected.rs");
    let (diff, pool) = fake_diff(Vec::new());
    let mut harness = Harness::new::<TestDiffViewerHost>(
        TestDiffViewerHostProps {
            context: Context {
                theme: Rc::new(Theme::DARK),
                file: Some(Rc::new(selected)),
                diff: Some(diff.clone()),
                ..Context::default()
            },
        },
        60,
        10,
    );
    wait_pool(&pool, &mut harness);

    assert!(
        harness.screen_line(1).contains("cannot read selected.rs"),
        "{:?}",
        harness.screen()
    );
}

#[test]
fn the_previous_file_is_hidden_while_the_next_one_loads() {
    let first = file("first.rs");
    let second = file("second.rs");
    let (release, released) = mpsc::channel::<()>();
    let released = std::sync::Mutex::new(released);
    let pool = WorkPool::new();
    let diff = Rc::new(DiffService::fake(pool.clone(), move |file| {
        if file.path().as_str() == "second.rs" {
            released.lock().unwrap().recv().unwrap();
        }
        let text = format!("{} body", file.path().as_str().trim_end_matches(".rs"));
        Ok(make_single_with_text(file.clone(), &text))
    }));
    let watcher = Rc::new(WatcherService::fake());
    let mut harness = Harness::new::<ViewerHost>(
        ViewerHostProps {
            file: Rc::new(first),
            diff: Rc::clone(&diff),
            watcher: Rc::clone(&watcher),
        },
        60,
        10,
    );
    wait_pool(&pool, &mut harness);
    assert!(harness.screen().join("\n").contains("first body"));

    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(second),
        diff: Rc::clone(&diff),
        watcher,
    });
    harness.force_draw();
    let text = harness.screen().join("\n");
    assert!(text.contains("Loading file…"), "got {text:?}");
    assert!(!text.contains("first body"), "got {text:?}");

    release.send(()).unwrap();
    wait_pool(&pool, &mut harness);
    let text = harness.screen().join("\n");
    assert!(text.contains("second body"), "got {text:?}");
    assert!(!text.contains("first body"), "got {text:?}");
}

#[test]
fn a_worktree_change_refreshes_the_selected_file() {
    let selected = file("selected.rs");
    let (diff, pool) = fake_diff(vec![
        make_single_with_text(selected.clone(), "before refresh"),
        make_single_with_text(selected.clone(), "after refresh"),
    ]);
    let watcher = Rc::new(WatcherService::fake());
    let mut harness = Harness::new::<ViewerHost>(
        ViewerHostProps {
            file: Rc::new(selected),
            diff: Rc::clone(&diff),
            watcher: Rc::clone(&watcher),
        },
        60,
        10,
    );
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen().join("\n").contains("before refresh"));

    watcher.notify(watcher::Refresh {
        worktree: true,
        ..watcher::Refresh::default()
    });
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();

    let screen = harness.screen().join("\n");
    assert!(screen.contains("after refresh"), "got {screen:?}");
    assert!(!screen.contains("before refresh"), "got {screen:?}");
}

#[test]
fn a_single_file_shows_its_content() {
    let file = file("untracked.rs");
    let mut harness = with_response(file.clone(), make_single(file));
    let text = harness.screen().join("\n");

    assert!(text.contains("untracked body"), "got {text:?}");
    assert!(!text.contains("Select a file"), "got {text:?}");
}

#[test]
fn a_diff_shows_file_content() {
    let file = file("test.rs");
    let mut harness = with_response(file.clone(), make_diff(file));
    let text = harness.screen().join("\n");

    assert!(text.contains("hello"), "got {text:?}");
    assert!(!text.contains("Select a file"), "got {text:?}");
}

#[test]
fn t_switches_a_focused_diff_layout() {
    let file = file("test.rs");
    let mut harness = with_response(file.clone(), make_diff(file));

    assert_eq!(harness.focused_name(), Some("SideBySide"));
    assert!(harness.screen().iter().any(|line| line.contains('│')));

    harness.press(crokey::key!(t)).force_draw();

    assert_eq!(harness.focused_name(), Some("Inline"));
    assert!(!harness.screen().iter().any(|line| line.contains('│')));

    harness.press(crokey::key!(t)).force_draw();

    assert_eq!(harness.focused_name(), Some("SideBySide"));
    assert!(harness.screen().iter().any(|line| line.contains('│')));
}

#[test]
fn w_toggles_wrapping_for_the_active_diff() {
    let file = file("test.rs");
    let line = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let content = make_diff_with_lines(file.clone(), &[line], &[line]);
    let mut harness = with_response_at(file, content, 30, 4);

    let wrapped = harness.screen();
    harness.press(crokey::key!(l)).force_draw();
    assert_eq!(harness.screen(), wrapped);

    harness.press(crokey::key!(w)).force_draw();
    let unwrapped = harness.screen();
    harness.press(crokey::key!(l)).force_draw();
    assert_ne!(harness.screen(), unwrapped);
}

#[test]
fn t_does_not_change_a_single_file() {
    let file = file("untracked.rs");
    let mut harness = with_response(file.clone(), make_single(file));
    harness.click(20, 1).force_draw();
    let before = harness.screen();

    assert_eq!(harness.focused_name(), Some("SingleFile"));
    harness.press(crokey::key!(t)).force_draw();

    assert_eq!(harness.focused_name(), Some("SingleFile"));
    assert_eq!(harness.screen(), before);
}

#[test]
fn a_diff_scroll_position_survives_a_viewer_mode_switch() {
    let file = file("test.rs");
    let original: Vec<String> = (1..=20)
        .map(|line| format!("line {line:02} 01234567890123456789012345678901234567890123456789"))
        .collect();
    let original: Vec<&str> = original.iter().map(String::as_str).collect();
    let content = make_diff_with_lines(file.clone(), &original, &original);
    let mut harness = with_response(file, content);

    for _ in 0..4 {
        harness.press(crokey::key!(j)).force_draw();
    }
    for _ in 0..3 {
        harness.press(crokey::key!(l)).force_draw();
    }
    let side_by_side = harness.screen();

    harness.press(crokey::key!(t)).force_draw();
    assert!(
        !harness.screen_line(1).contains("line 01"),
        "layout switch reset the terminal position: {:?}",
        harness.screen_line(1)
    );
    assert!(!harness.screen().iter().any(|line| line.contains('│')));

    harness.press(crokey::key!(t)).force_draw();

    assert_eq!(harness.screen(), side_by_side);
}

#[test]
fn the_first_screen_view_line_is_preserved_without_an_offset() {
    let file = file("test.rs");
    let original = ["shared 01", "old 02", "old 03", "shared 04"];
    let modified = ["shared 01", "new 02", "shared 04"];
    let mut harness = with_response_at(
        file.clone(),
        make_diff_with_lines(file, &original, &modified),
        60,
        3,
    );

    harness
        .press(crokey::key!(j))
        .press(crokey::key!(j))
        .press(crokey::key!(j))
        .force_draw();
    let side_by_side = harness.screen();
    assert!(side_by_side[1].contains("old 03"), "got {side_by_side:?}");

    harness.press(crokey::key!(t)).force_draw();

    assert!(harness.screen_line(1).contains("old 03"));
    assert!(!harness.screen().iter().any(|line| line.contains('│')));
}

#[test]
fn a_diff_scroll_position_survives_switching_files() {
    let first = file("first.rs");
    let second = file("second.rs");
    let first_lines: Vec<String> = (1..=20).map(|line| format!("first {line:02}")).collect();
    let second_lines: Vec<String> = (1..=20).map(|line| format!("second {line:02}")).collect();
    let first_lines: Vec<&str> = first_lines.iter().map(String::as_str).collect();
    let second_lines: Vec<&str> = second_lines.iter().map(String::as_str).collect();
    let (diff, pool) = fake_diff(vec![
        make_diff_with_lines(first.clone(), &first_lines, &first_lines),
        make_diff_with_lines(second.clone(), &second_lines, &second_lines),
        make_diff_with_lines(first.clone(), &first_lines, &first_lines),
    ]);
    let watcher = Rc::new(WatcherService::fake());
    let mut harness = Harness::new::<ViewerHost>(
        ViewerHostProps {
            file: Rc::new(first),
            diff: Rc::clone(&diff),
            watcher: Rc::clone(&watcher),
        },
        60,
        10,
    );
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    for _ in 0..3 {
        harness.press(crokey::key!(j)).force_draw();
    }
    assert!(harness.screen_line(1).contains("first 04"));

    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(second),
        diff: Rc::clone(&diff),
        watcher: Rc::clone(&watcher),
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen_line(1).contains("second 01"));

    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(file("first.rs")),
        diff: Rc::clone(&diff),
        watcher: Rc::clone(&watcher),
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen_line(1).contains("first 04"));
}

#[test]
fn t_does_not_bubble_from_the_explorer_to_the_diff_viewer() {
    let file = file("test.rs");
    let content = make_diff(file.clone());
    let (diff, pool) = fake_diff(vec![content]);
    let watcher = Rc::new(WatcherService::fake());
    let mut harness = Harness::new::<ExplorerAndViewerHost>(
        ExplorerAndViewerHostProps {
            file: Rc::new(file),
            diff: Rc::clone(&diff),
            watcher,
        },
        100,
        10,
    )
    .provide::<Ui>(Context {
        theme: Rc::new(Theme::DARK),
        ..Context::default()
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();

    assert_eq!(harness.focused_name(), Some("Explorer"));
    let before = harness.screen();
    harness.press(crokey::key!(t)).force_draw();

    assert_eq!(harness.focused_name(), Some("Explorer"));
    assert_eq!(harness.screen(), before);
}

#[test]
fn switching_to_a_single_file_resets_scroll_and_keeps_diff_history() {
    let first = file("first.rs");
    let single = file_types::File::added(
        file_types::RepoPath::new("added.rs", Path::new("/repo")),
        file_types::Revs::worktree_against(file_types::CommitHash::new("abc")),
    );
    let first_lines: Vec<String> = (1..=20).map(|line| format!("first {line:02}")).collect();
    let single_lines: Vec<String> = (1..=20).map(|line| format!("added {line:02}")).collect();
    let first_refs: Vec<&str> = first_lines.iter().map(String::as_str).collect();
    let single_content = diff::DiffContent::SingleFile(diff::SingleFile {
        file: single.clone(),
        lines: Arc::new(single_lines),
    });
    let (diff, pool) = fake_diff(vec![
        make_diff_with_lines(first.clone(), &first_refs, &first_refs),
        single_content.clone(),
        make_diff_with_lines(first.clone(), &first_refs, &first_refs),
        single_content,
    ]);
    let watcher = Rc::new(WatcherService::fake());
    let mut harness = Harness::new::<ViewerHost>(
        ViewerHostProps {
            file: Rc::new(first.clone()),
            diff: Rc::clone(&diff),
            watcher: Rc::clone(&watcher),
        },
        60,
        6,
    );
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    for _ in 0..4 {
        harness.press(crokey::key!(j)).force_draw();
    }
    assert!(harness.screen_line(1).contains("first 05"));

    // Switch to SingleFile: starts at line 01, scroll down to line 04.
    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(single.clone()),
        diff: Rc::clone(&diff),
        watcher: Rc::clone(&watcher),
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen_line(1).contains("added 01"));
    for _ in 0..3 {
        harness.press(crokey::key!(j)).force_draw();
    }
    assert!(harness.screen_line(1).contains("added 04"));

    // Switch back to first.rs: restores line 05.
    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(first),
        diff: Rc::clone(&diff),
        watcher: Rc::clone(&watcher),
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen_line(1).contains("first 05"));

    // Switch back to added.rs: SingleFile resets to line 01 instead of saving into diff history.
    harness.set_props::<ViewerHost>(ViewerHostProps {
        file: Rc::new(single),
        diff: Rc::clone(&diff),
        watcher,
    });
    harness.force_draw();
    wait_pool(&pool, &mut harness);
    harness.force_draw().force_draw();
    assert!(harness.screen_line(1).contains("added 01"));
}
