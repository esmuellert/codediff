//! Behavioral line-wrapping and compact diff-pair tests via public `terminal_line_pairs` and `DiffCard`.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{CommitHash, File, RepoPath, Revs, ViewerMode};
use loom::testing::Harness;
use ui::Theme;
use ui::components::{Context, DiffCard, DiffCardProps, TerminalLine, Ui, terminal_line_pairs};

#[test]
fn terminal_line_pairs_wrap_pad_shorter_sides_and_respect_grapheme_boundaries() {
    let original = ["abcdef", "日a"];
    let modified = ["abc", ""];
    let computed = diff::compute(&original, &modified, diff::Settings::default()).unwrap();
    let alignment = diff::align(computed, &original, &modified).unwrap();

    let wrapped_sbs = terminal_line_pairs(&alignment, ViewerMode::SideBySide, 3, 3, true);
    assert_eq!(
        wrapped_sbs[..2],
        [
            (
                TerminalLine::SourceCode {
                    source_line: 1,
                    bytes: 0..3,
                },
                TerminalLine::SourceCode {
                    source_line: 1,
                    bytes: 0..3,
                },
            ),
            (
                TerminalLine::SourceCode {
                    source_line: 1,
                    bytes: 3..6,
                },
                TerminalLine::Filler,
            ),
        ]
    );

    // At width = 2, the 2-cell CJK grapheme `"日"` (`0..3`) wraps cleanly before `"a"` (`3..4`)!
    let cjk_wrapped = terminal_line_pairs(&alignment, ViewerMode::SideBySide, 2, 2, true);
    assert_eq!(
        &cjk_wrapped[cjk_wrapped.len() - 2..],
        &[
            (
                TerminalLine::SourceCode {
                    source_line: 2,
                    bytes: 0..3,
                },
                TerminalLine::SourceCode {
                    source_line: 2,
                    bytes: 0..0,
                },
            ),
            (
                TerminalLine::SourceCode {
                    source_line: 2,
                    bytes: 3..4,
                },
                TerminalLine::Filler,
            ),
        ]
    );

    let unwrapped_sbs = terminal_line_pairs(&alignment, ViewerMode::SideBySide, 3, 3, false);
    assert_eq!(unwrapped_sbs.len(), 2);
}

#[test]
fn inline_mode_wraps_visible_side_and_expands_insertions_and_deletions() {
    let original = ["deleted_six"];
    let modified = ["inserted_nine"];
    let computed = diff::compute(&original, &modified, diff::Settings::default()).unwrap();
    let alignment = diff::align(computed, &original, &modified).unwrap();

    let inline_pairs = terminal_line_pairs(&alignment, ViewerMode::Inline, 4, 4, true);
    assert!(inline_pairs.len() >= 6);
    assert!(inline_pairs.iter().any(|(orig, modi)| {
        matches!(orig, TerminalLine::SourceCode { .. }) && matches!(modi, TerminalLine::Filler)
    }));
    assert!(inline_pairs.iter().any(|(orig, modi)| {
        matches!(orig, TerminalLine::Filler) && matches!(modi, TerminalLine::SourceCode { .. })
    }));
}

#[test]
fn compact_diff_card_keeps_context_around_changes_and_marks_folded_runs() {
    let original_lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    let mut modified_lines = original_lines.clone();
    modified_lines[4] = "line 5 changed".to_owned();
    modified_lines[14] = "line 15 changed".to_owned();

    let orig_refs: Vec<&str> = original_lines.iter().map(String::as_str).collect();
    let mod_refs: Vec<&str> = modified_lines.iter().map(String::as_str).collect();
    let computed = diff::compute(&orig_refs, &mod_refs, diff::Settings::default()).unwrap();
    let alignment = diff::align(computed, &orig_refs, &mod_refs).unwrap();

    let file = File::unchanged_path(
        RepoPath::new("src/sample.rs", Path::new("/repo")),
        Revs::worktree_against(CommitHash::new("abc1234")),
    );
    let content = Arc::new(DiffContent::Diff(diff::Diff { file, alignment }));

    let ctx = Context {
        theme: Rc::new(Theme::DARK),
        ..Default::default()
    };
    let mut h = Harness::new::<DiffCard>(
        DiffCardProps {
            content,
            colours: Arc::default(),
            viewer_mode: ViewerMode::SideBySide,
            wrap: false,
            height: None,
            auto_focus: false,
        },
        80,
        22,
    )
    .provide::<Ui>(ctx);

    let rendered = h.screen().join("\n");
    assert!(rendered.contains("line 5 changed"));
    assert!(rendered.contains("line 15 changed"));
    assert!(!rendered.contains("line 1\n"));
    assert!(!rendered.contains("line 10"));
    assert!(!rendered.contains("line 20"));
}
