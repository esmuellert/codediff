#[path = "support/fake_services.rs"]
mod fake_services;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{CommitHash, File, RepoPath, Revs, Stats, ViewerMode};
use loom::testing::Harness;
use loom::{Node, Scope, component, crokey, rsx};
use ui::Theme;
use ui::components::{Context, DiffCard, DiffCardProps, DiffCards, DiffCardsProps, Ui};

fn file_at(path: &str) -> File {
    File::unchanged_path(
        RepoPath::new(path, Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("card")),
    )
    .set_stats(Stats::new(4, 2))
}

fn diff_at(path: &str, original: &[&str], modified: &[&str]) -> DiffContent {
    let changes = diff::compute(original, modified, diff::Settings::default()).unwrap();
    let alignment = diff::align(changes, original, modified).unwrap();
    DiffContent::Diff(diff::Diff {
        file: file_at(path),
        alignment,
    })
}

fn diff(original: &[&str], modified: &[&str]) -> DiffContent {
    diff_at("src/card.rs", original, modified)
}

#[component]
fn CardHost(
    _scope: &mut Scope,
    content: Arc<DiffContent>,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> Node {
    rsx! {
        DiffCard {
            content: Arc::clone(content),
            viewer_mode: *viewer_mode,
            wrap: *wrap,
            height: None,
            scroll_x: 0,
        }
    }
}

fn harness(content: DiffContent, width: u16, height: u16) -> Harness {
    Harness::new::<CardHost>(
        CardHostProps {
            content: Arc::new(content),
            viewer_mode: ViewerMode::Inline,
            wrap: false,
        },
        width,
        height,
    )
    .provide::<Ui>(Context {
        theme: Rc::new(Theme::DARK),
        ..Context::default()
    })
}

#[component]
fn CardsHost(_scope: &mut Scope, files: Rc<Vec<File>>) -> Node {
    rsx! {
        DiffCards {
            files: Rc::clone(files),
            viewer_mode: ViewerMode::Inline,
            wrap: false,
        }
    }
}

fn cards_harness(
    contents: Vec<DiffContent>,
    width: u16,
    height: u16,
) -> (Harness, ui::services::WorkPool) {
    let files = Rc::new(contents.iter().map(|c| c.file().clone()).collect());
    let (diff, pool) = fake_services::fake_diff(contents);
    let mut harness = Harness::new::<CardsHost>(CardsHostProps { files }, width, height)
        .provide::<Ui>(Context {
            theme: Rc::new(Theme::DARK),
            diff: Some(diff),
            ..Context::default()
        });
    fake_services::wait_pool(&pool, &mut harness);
    (harness, pool)
}

#[test]
fn card_draws_its_header_and_compact_diff() {
    let mut harness = harness(diff(&["before"], &["after"]), 60, 8);
    harness.force_draw().force_draw();

    let screen = harness.screen().join(
        "
",
    );
    assert!(screen.contains("src/card.rs"), "{screen}");
    assert!(screen.contains("before"), "{screen}");
    assert!(screen.contains("after"), "{screen}");
    assert!(screen.contains('╭'), "{screen}");

    let header = harness.screen_line(1);
    let path_col = header.find("src/card.rs").expect("file path") as u16;
    let plus = header.find('+').expect("added count");
    let minus = header.find('-').expect("removed count");
    assert_eq!(harness.style_at(path_col, 1).bg, Theme::DARK.normal.bg);
    assert_eq!(
        harness.style_at(path_col, 1).fg,
        Some(Theme::DARK.tree.name)
    );
    assert_eq!(
        harness.style_at(plus as u16, 1).fg,
        Some(Theme::DARK.change.gained)
    );
    assert_eq!(
        harness.style_at(minus as u16, 1).fg,
        Some(Theme::DARK.change.lost)
    );
}

#[test]
fn card_scrolls_horizontally_without_vertical_scrolling() {
    let original = "CARD_ORIGINAL_".to_owned() + &"0123456789".repeat(12);
    let modified = "CARD_MODIFIED_".to_owned() + &"fedcba9876".repeat(12);
    let original = [original.as_str()];
    let modified = [modified.as_str()];
    let mut harness = harness(diff(&original, &modified), 40, 8);
    harness.force_draw().force_draw();
    let start = harness.screen().join(
        "
",
    );

    for _ in 0..7 {
        harness.wheel_horizontal(10, 4, 1);
    }
    harness.force_draw();
    let horizontal = harness.screen().join(
        "
",
    );
    assert_ne!(horizontal, start);
    assert!(horizontal.contains("fedcba"), "{horizontal}");

    harness.press(crokey::key!(j)).force_draw();
    assert_eq!(
        harness.screen().join(
            "
"
        ),
        horizontal
    );
}

#[test]
fn cards_scroll_vertically_with_sticky_header_and_smooth_push_off() {
    let first_original = [
        "first old one",
        "first old two",
        "first old three",
        "first old four",
        "first old five",
        "first old six",
    ];
    let first_modified = [
        "first new one",
        "first new two",
        "first new three",
        "first new four",
        "first new five",
        "first new six",
    ];
    let second_original = [
        "second old one",
        "second old two",
        "second old three",
        "second old four",
        "second old five",
        "second old six",
    ];
    let second_modified = [
        "second new one",
        "second new two",
        "second new three",
        "second new four",
        "second new five",
        "second new six",
    ];
    let contents = vec![
        diff_at("src/first.rs", &first_original, &first_modified),
        diff_at("src/second.rs", &second_original, &second_modified),
    ];
    let (mut harness, pool) = cards_harness(contents, 50, 8);
    let start = harness.screen().join(
        "
",
    );
    assert!(start.contains("first.rs"), "{start}");
    assert!(!start.contains("second.rs"), "{start}");

    // Mid-card wheel scroll (even directly over row 0!): 2-row sticky header (`╭───╮` + `│ M src/first.rs ... │`)
    // stays pinned at rows 0..2 with unfocused card border colour (focus stays on outer DiffCards)!
    let unfocused_fg = Theme::DARK.normal.patch(Theme::DARK.border).fg;
    harness.wheel(25, 0, 1).force_draw();
    let row0 = harness.screen_line(0);
    let row1 = harness.screen_line(1);
    assert!(row0.starts_with('╭') && row0.ends_with('╮'), "{row0:?}");
    assert!(
        row1.starts_with('│') && row1.ends_with('│') && row1.contains("src/first.rs"),
        "{row1:?}"
    );
    assert_eq!(harness.style_at(0, 0).fg, unfocused_fg);
    assert_eq!(harness.style_at(0, 1).fg, unfocused_fg);

    // Wheel back up to 0 restores exact start screen.
    harness.wheel(25, 0, -1).force_draw();
    assert_eq!(
        harness.screen().join(
            "
"
        ),
        start
    );

    // `first` has 12 inline diff lines -> height = 15 (`start_y = 0`, `bottom_y = 14`).
    // At `scroll_y = 13` (`scroll_y + 1 == bottom_y`): push-off tick!
    // Row 0 shows `│ M src/first.rs ... │` and Row 1 shows the in-flow `╰───╯` (preventing headless code flash!).
    for _ in 0..8 {
        harness.press(crokey::key!(j));
    }
    fake_services::wait_pool(&pool, &mut harness);
    for _ in 0..5 {
        harness.press(crokey::key!(j));
    }
    harness.force_draw();
    let push0 = harness.screen_line(0);
    let push1 = harness.screen_line(1);
    assert!(
        push0.starts_with('│') && push0.ends_with('│') && push0.contains("src/first.rs"),
        "{push0:?}"
    );
    assert!(push1.starts_with('╰') && push1.ends_with('╯'), "{push1:?}");
    assert!(harness.screen_line(2).starts_with('╭'));
    assert!(harness.screen_line(3).contains("src/second.rs"));

    // One more `j` (`scroll_y = 14 == bottom_y`): sticky overlay clears (`Node::Empty`),
    // so Row 0 is `╰───╯` of `first.rs` and Row 1 is immediately `╭───╮` of `second.rs`!
    harness.press(crokey::key!(j)).force_draw();
    assert!(harness.screen_line(0).starts_with('╰') && harness.screen_line(0).ends_with('╯'));
    assert!(harness.screen_line(1).starts_with('╭'));
}
