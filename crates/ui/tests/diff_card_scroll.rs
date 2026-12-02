#[path = "support/fake_services.rs"]
mod fake_services;

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{CommitHash, File, RepoPath, Revs, ViewerMode};
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx};
use ui::Theme;
use ui::components::{Context, DiffCards, DiffCardsProps, Ui};
use ui::services::Resource;

#[component]
fn Cards(
    _scope: &mut Scope,
    files: Rc<Vec<Resource<Arc<DiffContent>>>>,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> Node {
    rsx! {
        DiffCards {
            files: Rc::clone(files),
            more_files: false,
            open_next: Rc::new(|| {}) as Rc<dyn Fn()>,
            viewer_mode: *viewer_mode,
            wrap: *wrap,
        }
    }
}

fn files() -> Rc<Vec<Resource<Arc<DiffContent>>>> {
    Rc::new(fake_services::loaded(
        (0..3)
            .map(|file| {
                let original: Vec<_> = (1..=36)
                    .map(|line| {
                        format!("OLD_{file}_{line:03} a_long_identifier_with_a_wrapped_tail")
                    })
                    .collect();
                let modified: Vec<_> = (1..=36)
                    .map(|line| {
                        format!("NEW_{file}_{line:03} another_identifier_with_a_wrapped_tail")
                    })
                    .collect();
                let original: Vec<_> = original.iter().map(String::as_str).collect();
                let modified: Vec<_> = modified.iter().map(String::as_str).collect();
                let changes =
                    diff::compute(&original, &modified, diff::Settings::default()).unwrap();
                let alignment = diff::align(changes, &original, &modified).unwrap();
                DiffContent::Diff(diff::Diff {
                    file: File::unchanged_path(
                        RepoPath::new(format!("src/card_{file}.rs"), Path::new("/repo")),
                        Revs::worktree_against(CommitHash::new("base")),
                    ),
                    alignment,
                })
            })
            .chain([
                DiffContent::SingleFile(diff::SingleFile {
                    file: File::added(
                        RepoPath::new("src/empty.rs", Path::new("/repo")),
                        Revs::worktree_against(CommitHash::new("base")),
                    ),
                    lines: Arc::new(Vec::new()),
                }),
                DiffContent::SingleFile(diff::SingleFile {
                    file: File::added(
                        RepoPath::new("src/added.rs", Path::new("/repo")),
                        Revs::worktree_against(CommitHash::new("base")),
                    ),
                    lines: Arc::new(
                        (1..=12)
                            .map(|line| {
                                format!(
                                    "ADDED_{line:03} single_file_identifier_with_a_wrapped_tail"
                                )
                            })
                            .collect(),
                    ),
                }),
            ])
            .collect(),
    ))
}

fn harness(
    files: &Rc<Vec<Resource<Arc<DiffContent>>>>,
    layout: ViewerMode,
    wrap: bool,
    height: u16,
) -> Harness {
    Harness::new::<Cards>(
        CardsProps {
            files: Rc::clone(files),
            viewer_mode: layout,
            wrap,
        },
        72,
        height,
    )
    .provide::<Ui>(Context {
        theme: Rc::new(Theme::DARK),
        ..Context::default()
    })
}

fn settle(h: &mut Harness) {
    h.force_draw();
    for _ in 0..8 {
        if !h.needs_draw() {
            return;
        }
        h.force_draw();
    }
    assert!(!h.needs_draw(), "cards did not settle");
}

#[test]
fn every_three_line_scroll_matches_the_complete_card_content() {
    let files = files();
    for layout in [ViewerMode::Inline, ViewerMode::SideBySide] {
        for wrap in [false, true] {
            let mut full = harness(&files, layout, wrap, 2000);
            settle(&mut full);
            let reference = full.screen();
            let content_height = reference
                .iter()
                .rposition(|row| !row.trim().is_empty())
                .unwrap()
                + 1;
            let expected_cells = full.cells().clone();
            let card_tops: Vec<usize> = reference
                .iter()
                .enumerate()
                .filter_map(|(idx, row)| row.starts_with('╭').then_some(idx))
                .collect();
            let card_bottoms: Vec<usize> = reference
                .iter()
                .enumerate()
                .filter_map(|(idx, row)| row.starts_with('╰').then_some(idx))
                .collect();
            assert_eq!(card_tops.len(), card_bottoms.len());
            let expected_slice = |top: usize, rows: usize| -> (Vec<String>, Vec<u16>) {
                let idx = card_tops.partition_point(|&t| t <= top) - 1;
                let c_top = card_tops[idx];
                let c_bot = card_bottoms[idx];
                let c_height = c_bot - c_top + 1;
                let mut cell_ys: Vec<u16> = (top..top + rows).map(|r| r as u16).collect();
                if c_height >= 4 && c_top < top {
                    if top + 2 <= c_bot {
                        cell_ys[0] = c_top as u16;
                        cell_ys[1] = (c_top + 1) as u16;
                    } else if top + 1 == c_bot {
                        cell_ys[0] = (c_top + 1) as u16;
                    }
                }
                let lines = cell_ys
                    .iter()
                    .map(|&ry| reference[ry as usize].clone())
                    .collect();
                (lines, cell_ys)
            };
            let mut h = harness(&files, layout, wrap, 12);
            settle(&mut h);
            let max_top = content_height - 12;
            let mut top = 0;
            for direction in [1, -1] {
                loop {
                    if top == 15 {
                        h.resize(72, 18);
                        settle(&mut h);
                        let (expected_18, _) = expected_slice(top, 18);
                        assert_eq!(
                            h.screen(),
                            expected_18,
                            "resized while scrolling: layout={layout:?} wrap={wrap}"
                        );
                        h.resize(72, 12);
                        settle(&mut h);
                    }
                    let (expected_12, cell_ys) = expected_slice(top, 12);
                    let actual = h.screen();
                    assert_eq!(
                        actual, expected_12,
                        "layout={layout:?} wrap={wrap} top={top} direction={direction}"
                    );
                    for (y, ref_y) in cell_ys.into_iter().enumerate() {
                        for x in 0..72 {
                            assert_eq!(
                                h.cells().cell((x, y as u16)),
                                expected_cells.cell((x, ref_y)),
                                "style at {x},{y}: layout={layout:?} wrap={wrap} top={top}"
                            );
                        }
                    }
                    if (direction > 0 && top == max_top) || (direction < 0 && top == 0) {
                        break;
                    }
                    top = if direction > 0 {
                        (top + 3).min(max_top)
                    } else {
                        top.saturating_sub(3)
                    };
                    h.wheel(50, 6, direction);
                    settle(&mut h);
                }
            }
        }
    }
}
