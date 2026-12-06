//! Integration tests and topological continuity verification for `commit_graph`.

use std::collections::BTreeSet;

use file_types::CommitHash;
use ui::Commit;
use ui::components::revision::picker::commit_graph::{
    CommitGraph, DEFAULT_MAX_EDGE_SPAN, GraphCell, GraphColor, Spotlight, SpotlightTarget,
    SymbolSet, format_cells,
};

fn commit(hash: &str, parents: &[&str]) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().copied().map(CommitHash::new).collect(),
        current: false,
        origin_head: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: format!("commit {hash}"),
        author: "Test".to_owned(),
        date: "2026-09-10".to_owned(),
        timestamp: 0,
    }
}

fn has_top_port(sym: &str, symbol_set: SymbolSet) -> bool {
    let ch = sym.chars().next().unwrap_or(' ');
    match symbol_set {
        SymbolSet::BoxDrawing => matches!(ch, '│' | '┴' | '╯' | '╰' | '╵' | '├' | '┤' | '┼' | '┆'),
        SymbolSet::BranchDrawing => matches!(
            ch,
            '\u{f5d1}' | '\u{f5d4}' | '\u{f5d8}' | '\u{f5d9}' | '\u{f5da}' | '\u{f5db}'
                | '\u{f5dc}' | '\u{f5dd}' | '\u{f5de}' | '\u{f5df}' | '\u{f5e3}' | '\u{f5e4}'
                | '\u{f5e6}' | '\u{f5e8}' | '\u{f5e9}' | '\u{f5ec}' | '\u{f5ed}'
                | '\u{f5f8}'..='\u{f5fb}' | '\u{f600}'..='\u{f607}' | '\u{f60a}'..='\u{f60d}'
        ),
    }
}

fn has_bottom_port(sym: &str, symbol_set: SymbolSet) -> bool {
    let ch = sym.chars().next().unwrap_or(' ');
    match symbol_set {
        SymbolSet::BoxDrawing => matches!(ch, '│' | '┬' | '╮' | '╭' | '╷' | '├' | '┤' | '┼' | '┆'),
        SymbolSet::BranchDrawing => matches!(
            ch,
            '\u{f5d1}' | '\u{f5d5}' | '\u{f5d6}' | '\u{f5d7}' | '\u{f5da}' | '\u{f5db}'
                | '\u{f5dc}' | '\u{f5dd}' | '\u{f5de}' | '\u{f5df}' | '\u{f5e0}' | '\u{f5e1}'
                | '\u{f5e2}' | '\u{f5e6}' | '\u{f5e8}' | '\u{f5e9}' | '\u{f5ec}' | '\u{f5ed}'
                | '\u{f5f6}' | '\u{f5f7}' | '\u{f5fa}'..='\u{f5ff}' | '\u{f604}'..='\u{f609}'
                | '\u{f60c}' | '\u{f60d}'
        ),
    }
}

fn has_left_port(sym: &str, symbol_set: SymbolSet) -> bool {
    let ch = sym.chars().next().unwrap_or(' ');
    match symbol_set {
        SymbolSet::BoxDrawing => matches!(ch, '─' | '╯' | '╮' | '┴' | '┬' | '┤' | '┼'),
        SymbolSet::BranchDrawing => matches!(
            ch,
            '\u{f5d0}' | '\u{f5d7}' | '\u{f5d9}' | '\u{f5dd}' | '\u{f5de}' | '\u{f5df}'
                | '\u{f5e0}' | '\u{f5e1}' | '\u{f5e2}' | '\u{f5e3}' | '\u{f5e4}' | '\u{f5e6}'
                | '\u{f5e8}' | '\u{f5e9}' | '\u{f5ec}' | '\u{f5ed}'
                | '\u{f5f2}'..='\u{f5f5}' | '\u{f5fe}' | '\u{f5ff}' | '\u{f602}' | '\u{f603}'
                | '\u{f606}'..='\u{f60d}'
        ),
    }
}

/// Mathematically verifies ZERO broken or dangling vertical or horizontal pipes:
/// 1. `Bottom(row i, col) == Top(row i + 1, col)` across every consecutive commit pair
///    AND into `boundary_cells` at the bottom of the loaded window!
/// 2. Horizontal continuity `cell.link != " "` <=> next cell carries a left port or pass-through!
/// 3. Zero horizontal collisions on `FadeOut` (`\u{f5d4}` / `┆`) and `FadeIn` (`\u{f5d5}` / `┆`) stubs!
fn verify_graph_topology(built: &CommitGraph, commits: &[Commit]) {
    if commits.is_empty() {
        assert!(!built.has_continuation());
        return;
    }

    // Verify in BranchDrawing mode (where every commit/merge/fade glyph encodes exact ports!)
    // AND verify BoxDrawing horizontal/boundary invariants.
    for symbol_set in [SymbolSet::BranchDrawing, SymbolSet::BoxDrawing] {
        let rows: Vec<Vec<GraphCell>> = (0..commits.len())
            .map(|idx| {
                built
                    .cells(idx, commits, &Spotlight::NONE, symbol_set)
                    .to_vec()
            })
            .collect();

        for (r, row_cells) in rows.iter().enumerate() {
            for (x, cell) in row_cells.iter().enumerate() {
                if matches!(cell.node, "\u{f5d4}" | "\u{f5d5}" | "┆") {
                    assert_eq!(
                        cell.link, " ",
                        "symbol_set={symbol_set:?} row {r} col {x}: fade stub collided horizontally!"
                    );
                }
                if cell.link != " " {
                    let expected_h = if symbol_set == SymbolSet::BranchDrawing {
                        "\u{f5d0}"
                    } else {
                        "─"
                    };
                    assert_eq!(cell.link, expected_h, "row {r} col {x}");
                    assert!(
                        x + 1 < row_cells.len(),
                        "symbol_set={symbol_set:?} row {r} col {x}: dangling right horizontal at end of row!"
                    );
                    if symbol_set == SymbolSet::BranchDrawing {
                        let next_first = row_cells[x + 1].node;
                        assert!(
                            has_left_port(next_first, symbol_set) || next_first == "\u{f5d1}",
                            "row {r} col {x}->{}: second=─ but next={next_first:?}!",
                            x + 1
                        );
                    }
                }
                if symbol_set == SymbolSet::BranchDrawing && has_left_port(cell.node, symbol_set) {
                    assert!(
                        x > 0 && row_cells[x - 1].link != " ",
                        "row {r} col {x}: left-port glyph {:?} without preceding horizontal!",
                        cell.node
                    );
                }
            }

            if symbol_set == SymbolSet::BranchDrawing && r + 1 < rows.len() {
                let bottom_i: BTreeSet<usize> = row_cells
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| has_bottom_port(c.node, symbol_set))
                    .map(|(x, _)| x)
                    .collect();
                let top_next: BTreeSet<usize> = rows[r + 1]
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| has_top_port(c.node, symbol_set))
                    .map(|(x, _)| x)
                    .collect();
                assert_eq!(
                    bottom_i,
                    top_next,
                    "broken vertical pipe between row {r} ({}) and row {} ({})",
                    commits[r].hash.as_str(),
                    r + 1,
                    commits[r + 1].hash.as_str(),
                );
            }
        }

        if symbol_set == SymbolSet::BranchDrawing {
            let last_bottom: BTreeSet<usize> = rows
                .last()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, c)| has_bottom_port(c.node, symbol_set))
                .map(|(x, _)| x)
                .collect();
            let b_cells = built.continuation_cells(0, &Spotlight::NONE, symbol_set);
            let boundary_top: BTreeSet<usize> = b_cells
                .iter()
                .enumerate()
                .filter(|(_, c)| c.node != " ")
                .map(|(x, _)| x)
                .collect();
            assert_eq!(last_bottom, boundary_top, "boundary row mismatch");
        }
    }
}

fn cell_styles(cells: &[GraphCell]) -> Vec<GraphColor> {
    let char_len = format_cells(cells).chars().count();
    let mut styles = Vec::with_capacity(cells.len() * 2);
    for cell in cells {
        styles.push(cell.node_color);
        styles.push(cell.link_color);
    }
    styles.truncate(char_len);
    styles
}

fn branch_look_alike(ch: char, is_merge: bool) -> char {
    match ch {
        '\u{f5d0}' => '─',
        '\u{f5d1}' => '│',
        '\u{f5d6}' => '╭',
        '\u{f5d7}' => '╮',
        '\u{f5d8}' => '╰',
        '\u{f5d9}' => '╯',
        '\u{f5db}' => '├',
        '\u{f5de}' | '\u{f5df}' => '┤',
        '\u{f5e0}' => '┬',
        '\u{f5e3}' => '┴',
        '\u{f5e6}' | '\u{f5e8}' => '┼',
        '\u{f5ee}'..='\u{f60d}' => {
            let is_odd = (ch as u32) % 2 == 1;
            assert_eq!(
                is_odd, is_merge,
                "expected outline parity {is_merge} on glyph {ch:?}"
            );
            if is_merge { '◎' } else { '○' }
        }
        other => other,
    }
}

fn assert_box_graph(
    name: &str,
    specs: &[(&str, &[&str])],
    _selected: Option<&str>,
    expected: &str,
) {
    let mut commits: Vec<Commit> = specs.iter().map(|(h, ps)| commit(h, ps)).collect();
    if let Some(first) = commits.first_mut() {
        first.current = true;
    }
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);
    let actual: Vec<String> = specs
        .iter()
        .enumerate()
        .map(|(idx, (h, _))| {
            let row = built.cells(idx, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
            format!("{h} {}", format_cells(&row)).trim().to_owned()
        })
        .collect();
    let exp: Vec<String> = expected
        .trim()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(actual, exp, "box-drawing case {name:?} mismatched");
}

fn assert_branch_graph(
    name: &str,
    specs: &[(&str, &[&str])],
    _selected: Option<&str>,
    expected: &str,
) {
    let mut commits: Vec<Commit> = specs.iter().map(|(h, ps)| commit(h, ps)).collect();
    if let Some(first) = commits.first_mut() {
        first.current = true;
    }
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);
    let actual: Vec<String> = specs
        .iter()
        .enumerate()
        .map(|(idx, (h, ps))| {
            let row = built.cells(idx, &commits, &Spotlight::NONE, SymbolSet::BranchDrawing);
            let mapped: String = format_cells(&row)
                .chars()
                .map(|ch| branch_look_alike(ch, ps.len() > 1))
                .collect();
            format!("{h} {mapped}").trim().to_owned()
        })
        .collect();
    let exp: Vec<String> = expected
        .trim()
        .lines()
        .map(|l| l.trim().to_owned())
        .collect();
    assert_eq!(actual, exp, "branch-drawing case {name:?} mismatched");
}

#[test]
fn empty_history_produces_zero_lanes_and_empty_cells() {
    assert_eq!(DEFAULT_MAX_EDGE_SPAN, 30);
    let built = CommitGraph::new(&[]);
    assert_eq!(built.lane_count(), 0);
    assert!(!built.has_continuation());
    assert!(
        built
            .cells(0, &[], &Spotlight::NONE, SymbolSet::BoxDrawing)
            .is_empty()
    );
    assert!(
        built
            .continuation_cells(0, &Spotlight::NONE, SymbolSet::BranchDrawing)
            .is_empty()
    );
}

#[test]
fn trunk_pinning_and_foxtrot_guard_keep_true_mainline_on_lane_zero() {
    let mut m1 = commit("m1", &["topic1", "main1"]);
    m1.current = true;
    m1.branches = vec!["main".to_owned()];
    let topic1 = commit("topic1", &["topic0"]);
    let topic0 = commit("topic0", &["main1"]);
    let mut main1 = commit("main1", &["main0"]);
    main1.tags = vec!["v1.0.0".to_owned()];
    let main0 = commit("main0", &[]);

    let commits = vec![m1, topic1, topic0, main1, main0];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);

    assert_eq!(built.commit_lane(0), Some(0));
    assert_eq!(built.commit_lane(1), Some(1));
    assert_eq!(built.commit_lane(2), Some(1));
    assert_eq!(built.commit_lane(3), Some(0));
    assert_eq!(built.commit_lane(4), Some(0));
    assert!(!built.has_continuation());

    // Release-tagged `parents[0]` must NOT be treated as a disposable foxtrot topic!
    let mut head = commit("head", &["rel_branch", "older"]);
    head.current = true;
    let mut rel_branch = commit("rel_branch", &["older"]);
    rel_branch.tags = vec!["v2.0.0".to_owned()];
    let older = commit("older", &[]);
    let tagged = vec![head, rel_branch, older];
    let tagged_built = CommitGraph::new(&tagged);
    verify_graph_topology(&tagged_built, &tagged);
    assert_eq!(tagged_built.commit_lane(1), Some(0));
}

#[test]
fn reserves_lane_zero_above_head_when_ahead_branches_precede_head() {
    let ahead_tip = commit("ahead2", &["ahead1"]);
    let ahead_mid = commit("ahead1", &["head"]);
    let mut head = commit("head", &["base"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    let base = commit("base", &[]);

    let commits = vec![ahead_tip, ahead_mid, head, base];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);

    assert_eq!(built.commit_lane(0), Some(1));
    assert_eq!(built.commit_lane(1), Some(1));
    assert_eq!(built.commit_lane(2), Some(0));
    assert_eq!(built.commit_lane(3), Some(0));
}

#[test]
fn checked_out_feature_branch_ahead_of_main_runs_on_lane_one_and_curves_into_main_on_lane_zero() {
    // 1) `HEAD -> feat` is 3 commits ahead of `main` (`current: true` at row 0, `main` at row 3):
    //    `main` wins trunk over `current`, lane 0 stays empty on rows 0..3, and `feat` curves left `╭─╯` into `main`!
    let mut feat3 = commit("feat3", &["feat2"]);
    feat3.current = true;
    feat3.branches = vec!["feat/ahead".to_owned()];
    let feat2 = commit("feat2", &["feat1"]);
    let feat1 = commit("feat1", &["main_tip"]);
    let mut main_tip = commit("main_tip", &["main_prev"]);
    main_tip.branches = vec!["main".to_owned()];
    main_tip.remotes = vec!["origin/main".to_owned()];
    let main_prev = commit("main_prev", &[]);

    let commits = vec![feat3, feat2, feat1, main_tip, main_prev];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);

    assert_eq!(built.commit_lane(0), Some(1));
    assert_eq!(built.commit_lane(1), Some(1));
    assert_eq!(built.commit_lane(2), Some(1));
    assert_eq!(built.commit_lane(3), Some(0));
    assert_eq!(built.commit_lane(4), Some(0));

    let row0_box = built.cells(0, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!((row0_box[0].node, row0_box[1].node), (" ", "○"));
    let row3_box = built.cells(3, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&row3_box), "○─╯");
}

#[test]
fn slice_without_default_branch_or_head_leaves_trunk_unpinned_without_anointing_row_zero() {
    // 2) Simulates `All` scope top page where `master`/`HEAD` sits below the loaded window:
    //    `trunk_root == None`, so side branches are NOT pinned as fake trunk (long edges on lane 0 still elide!).
    let mut commits = Vec::new();
    let mut next_tip = commit("next_tip", &["next_1", "ancient_base"]);
    next_tip.remotes = vec!["origin/next".to_owned()];
    commits.push(next_tip);
    for i in 1..24 {
        commits.push(commit(&format!("next_{i}"), &[&format!("next_{}", i + 1)]));
    }
    commits.push(commit("next_24", &["ancient_base"]));
    commits.push(commit("ancient_base", &["unloaded_master"]));

    // Also verify a commit on lane 0 whose first parent is distant elides when `trunk_root == None`!
    let mut topic_first = Vec::new();
    let mut seen_tip = commit("seen_tip", &["distant_parent"]);
    seen_tip.remotes = vec!["origin/seen".to_owned()];
    topic_first.push(seen_tip);
    for i in 0..22 {
        let mut side = commit(&format!("pu_{i}"), &[&format!("pu_{}", i + 1)]);
        if i == 0 {
            side.remotes = vec!["origin/pu".to_owned()];
        }
        topic_first.push(side);
    }
    topic_first.push(commit("pu_22", &["distant_parent"]));
    topic_first.push(commit("distant_parent", &[]));

    let built = CommitGraph::with_max_edge_span(&commits, 18);
    verify_graph_topology(&built, &commits);
    assert_eq!(built.commit_lane(0), Some(0));

    let topic_built = CommitGraph::with_max_edge_span(&topic_first, 18);
    verify_graph_topology(&topic_built, &topic_first);
    // Because row 0 (`seen_tip`) is NOT falsely treated as trunk, its 24-row edge elides via `┆`/`\u{f5d4}`!
    let row1_branch =
        topic_built.cells(1, &topic_first, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert!(
        row1_branch.iter().any(|c| c.node == "\u{f5d4}"),
        "non-trunk row 0 must be eligible for long-edge elision when trunk_root is None: {row1_branch:?}"
    );
}

#[test]
fn distant_default_branch_beyond_horizon_uses_lane_zero_at_top_and_smoothly_claims_lane_zero_below()
{
    // 3) `main` is at row 26 while `threshold = 18` (`trunk_row > threshold`):
    //    Upper ahead commits use lane 0 without wasting left-column space for 26 rows,
    //    and `main` still smoothly claims lane 0 when reached while displacing continuing side pipes to >= 1!
    let mut commits = Vec::new();
    let mut feat_head = commit("feat_0", &["feat_1", "long_side"]);
    feat_head.current = true;
    feat_head.branches = vec!["feat/deep".to_owned()];
    commits.push(feat_head);
    commits.push(commit("long_side", &["below_main"]));
    for i in 1..25 {
        commits.push(commit(&format!("feat_{i}"), &[&format!("feat_{}", i + 1)]));
    }
    commits.push(commit("feat_25", &["main_root"]));
    let mut main_root = commit("main_root", &["below_main"]);
    main_root.branches = vec!["main".to_owned()];
    let main_idx = commits.len();
    commits.push(main_root);
    commits.push(commit("below_main", &[]));

    let built = CommitGraph::with_max_edge_span(&commits, 18);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);

    // Top rows (`row < main_idx - 18`) use lane 0 instead of wasting empty column 0!
    assert_eq!(built.commit_lane(0), Some(0));
    assert_eq!(built.commit_lane(2), Some(0));

    // Within the horizon (`main_idx - 18 .. main_idx`), ahead commits step aside to lane >= 1,
    // and `main_root` + `below_main` claim lane 0 cleanly!
    assert!(built.commit_lane(main_idx - 1).unwrap() >= 1);
    assert_eq!(built.commit_lane(main_idx), Some(0));
    assert_eq!(built.commit_lane(main_idx + 1), Some(0));
}

#[test]
fn same_parent_coalescing_curves_downward_without_plugging_into_sibling_commit_dots() {
    // Leftward downward join (`\u{f5db}` / `├`) into an established pass-through pipe
    let mut m1 = commit("m1", &["m2", "pr1"]);
    m1.current = true;
    m1.branches = vec!["main".to_owned()];
    let commits = vec![
        m1,
        commit("pr1", &["base"]),
        commit("m2", &["base", "pr2"]),
        commit("pr2", &["base"]),
        commit("base", &[]),
    ];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);

    let r3_branch = built.cells(3, &commits, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(
        (r3_branch[1].node, r3_branch[1].link),
        ("\u{f5db}", "\u{f5d0}")
    );
    let r3_box = built.cells(3, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!((r3_box[1].node, r3_box[1].link), ("├", "─"));

    // Sibling branches `b_right` (lane 2) and `b_left` (lane 1) sharing `shared` must NOT connect
    // at `b_left`'s commit dot (`○─╯`); both continue straight and join at `shared` (`◎─┴─╯`).
    let mut top2 = commit("top2", &["trunk_mid", "b_left", "b_right"]);
    top2.current = true;
    top2.branches = vec!["main".to_owned()];
    let rl_commits = vec![
        top2,
        commit("b_right", &["shared"]),
        commit("b_left", &["shared"]),
        commit("trunk_mid", &["shared"]),
        commit("shared", &[]),
    ];
    let rl_built = CommitGraph::new(&rl_commits);
    verify_graph_topology(&rl_built, &rl_commits);

    let r2_box = rl_built.cells(2, &rl_commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&r2_box), "│ ○ │");
    let r2_branch = rl_built.cells(2, &rl_commits, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(r2_branch[1].link, " ");
    let r3_rl = rl_built.cells(3, &rl_commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&r3_rl), "○ │ │");
    let r4_box = rl_built.cells(4, &rl_commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&r4_box), "○─┴─╯");

    // Spotlighting `b_right` leaves `b_left` dimmed with zero horizontal arm and keeps `shared`'s
    // crossing over lane 1 unbroken and bright (`─` / `\u{f5d0}`, undimmed).
    let spot = rl_built.spotlight(
        &rl_commits,
        SpotlightTarget {
            commit_index: 1,
            lane: None,
        },
    );
    let spot_b_left_box = rl_built.cells(2, &rl_commits, &spot, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&spot_b_left_box), "│ ○ │");
    assert!(spot_b_left_box[1].node_dimmed);
    assert_eq!(spot_b_left_box[1].link, " ");
    assert!(!spot_b_left_box[2].node_dimmed);

    let spot_shared_box = rl_built.cells(4, &rl_commits, &spot, SymbolSet::BoxDrawing);
    assert_eq!(
        (
            spot_shared_box[0].link,
            spot_shared_box[1].node,
            spot_shared_box[1].link,
            spot_shared_box[2].node
        ),
        ("─", "─", "─", "╯")
    );
    assert!(!spot_shared_box[0].node_dimmed);
    assert!(!spot_shared_box[0].link_dimmed);
    assert!(!spot_shared_box[1].node_dimmed);
    assert!(!spot_shared_box[1].link_dimmed);
    assert!(!spot_shared_box[2].node_dimmed);

    let spot_shared_branch = rl_built.cells(4, &rl_commits, &spot, SymbolSet::BranchDrawing);
    assert_eq!(
        (
            spot_shared_branch[0].link,
            spot_shared_branch[1].node,
            spot_shared_branch[1].link,
            spot_shared_branch[2].node
        ),
        ("\u{f5d0}", "\u{f5d0}", "\u{f5d0}", "\u{f5d9}")
    );
    assert!(!spot_shared_branch[0].link_dimmed);
    assert!(!spot_shared_branch[1].node_dimmed);
    assert!(!spot_shared_branch[1].link_dimmed);
    assert!(!spot_shared_branch[2].node_dimmed);

    // Left-to-right downward join (`\u{f5de}` / `┤`)
    let mut head_c = commit("head_c", &["base_c", "m_side", "existing_right"]);
    head_c.current = true;
    head_c.branches = vec!["main".to_owned()];
    let lr_commits = vec![
        head_c,
        commit("existing_right", &["target_c"]),
        commit("m_side", &["base_c", "target_c"]),
        commit("base_c", &["target_c"]),
        commit("target_c", &[]),
    ];
    let lr_built = CommitGraph::new(&lr_commits);
    verify_graph_topology(&lr_built, &lr_commits);
    assert_eq!(
        lr_built.cells(2, &lr_commits, &Spotlight::NONE, SymbolSet::BranchDrawing)[2].node,
        "\u{f5de}"
    );
    assert_eq!(
        lr_built.cells(2, &lr_commits, &Spotlight::NONE, SymbolSet::BoxDrawing)[2].node,
        "┤"
    );
}

#[test]
fn long_edge_elision_delays_past_horizontal_crossings_and_coalesces_reentries() {
    let mut commits = Vec::new();
    let mut c0 = commit("c0", &["c1", "b1"]);
    c0.current = true;
    c0.branches = vec!["main".to_owned()];
    commits.push(c0);
    commits.push(commit("b1", &["ancient"]));
    commits.push(commit("c1", &["c2", "b2"]));
    commits.push(commit("b2", &["ancient"]));
    for i in 2..26 {
        commits.push(commit(&format!("c{i}"), &[&format!("c{}", i + 1)]));
    }
    commits.push(commit("c26", &["ancient"]));
    commits.push(commit("ancient", &[]));

    let built = CommitGraph::with_max_edge_span(&commits, 18);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);
    verify_graph_topology(&built, &commits);

    // Intermediate trunk row 12 freed all elided side lanes -> only trunk pipe remains!
    assert_eq!(
        format_cells(&built.cells(12, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing)),
        "○"
    );

    // One row above `ancient`, both elided pipes coalesce into a SINGLE `\u{f5d5}` / `┆` stub!
    let reentry_row = commits.len() - 2;
    let re_branch = built.cells(
        reentry_row,
        &commits,
        &Spotlight::NONE,
        SymbolSet::BranchDrawing,
    );
    assert_eq!(re_branch.iter().filter(|c| c.node == "\u{f5d5}").count(), 1);
    let re_box = built.cells(
        reentry_row,
        &commits,
        &Spotlight::NONE,
        SymbolSet::BoxDrawing,
    );
    assert_eq!(re_box.iter().filter(|c| c.node == "┆").count(), 1);

    // With a taller viewport threshold (50 >= 28), neither branch elides!
    let tall_built = CommitGraph::with_max_edge_span(&commits, 50);
    verify_graph_topology(&tall_built, &commits);
    let tall_row12 = tall_built.cells(12, &commits, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!(format_cells(&tall_row12), "○ │");
}

#[test]
fn pagination_boundary_emits_trailing_fade_stubs_only_when_parents_remain_unloaded() {
    let mut c0 = commit("c0", &["c1", "side"]);
    c0.current = true;
    let partial = vec![
        c0,
        commit("side", &["unloaded_s"]),
        commit("c1", &["unloaded_t"]),
    ];
    let built = CommitGraph::new(&partial);
    verify_graph_topology(&built, &partial);
    assert!(built.has_continuation());

    let b_branch = built.continuation_cells(0, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(
        (b_branch[0].node, b_branch[1].node),
        ("\u{f5d4}", "\u{f5d4}")
    );
    let b_box = built.continuation_cells(0, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!((b_box[0].node, b_box[1].node), ("┆", "┆"));
}

#[test]
fn complex_octopus_foxtrot_crossing_and_elision_dag_preserves_topological_continuity() {
    let mut dag = Vec::new();
    dag.push(commit("ahead_a", &["head"]));
    let mut head = commit("head", &["octo", "fox_side"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    dag.push(head);
    dag.push(commit("fox_side", &["octo"]));
    dag.push(commit("octo", &["m_foxtrot", "oct1", "oct2", "oct3"]));
    dag.push(commit("oct1", &["deep_shared"]));
    dag.push(commit("oct2", &["deep_shared"]));
    dag.push(commit("oct3", &["mid_target"]));
    dag.push(commit("m_foxtrot", &["short_topic", "spine_0"]));
    dag.push(commit("short_topic", &["spine_0"]));

    for i in 0..24 {
        let cur = format!("spine_{i}");
        let next = format!("spine_{}", i + 1);
        if i == 8 {
            dag.push(commit(&cur, &[&next, "mid_target"]));
            dag.push(commit("mid_target", &[&next]));
        } else {
            dag.push(commit(&cur, &[&next]));
        }
    }
    dag.push(commit("spine_24", &["deep_shared"]));
    dag.push(commit("deep_shared", &["beyond_window"]));

    for threshold in [18, 30, 80] {
        let built = CommitGraph::with_max_edge_span(&dag, threshold);
        verify_graph_topology(&built, &dag);
        verify_graph_topology(&built, &dag);
        verify_graph_topology(&built, &dag);
    }
}

#[test]
fn compact_baseline_box_and_branch_cases_and_lane_styles() {
    assert_box_graph(
        "merges and same-parent coalescing",
        &[
            ("1", &["2"]),
            ("2", &["3", "4"]),
            ("3", &["5", "4"]),
            ("5", &["7", "8"]),
            ("4", &["7"]),
            ("7", &["11"]),
        ],
        Some("blah"),
        "
        1 ○
        2 ◎─╮
        3 ◎─┤
        5 ◎─│─╮
        4 │ ○ │
        7 ○─╯ │
        ",
    );

    assert_box_graph(
        "octopus merge fills gap",
        &[
            ("1", &["2", "3", "4", "5"]),
            ("4", &["2"]),
            ("2", &["A"]),
            ("A", &["6", "B"]),
            ("B", &["C"]),
        ],
        Some("blah"),
        "
        1 ◎─┬─┬─╮
        4 │ │ ○ │
        2 ○─│─╯ │
        A ◎─│─╮ │
        B │ │ ○ │
        ",
    );

    assert_branch_graph(
        "merge crossing straight vertical pipe",
        &[
            ("1", &["2", "3"]),
            ("3", &["5"]),
            ("2", &["5", "4"]),
            ("4", &["5"]),
            ("5", &["6", "7"]),
            ("7", &["6"]),
            ("6", &["8"]),
        ],
        Some("2"),
        "
        1 ◎─╮
        3 │ ○
        2 ◎─│─╮
        4 │ ├─○
        5 ◎─┤
        7 │ ○
        6 ○─╯
        ",
    );

    let mut top = commit("head", &["merge"]);
    top.current = true;
    let commits = vec![
        top,
        commit("merge", &["base", "topic"]),
        commit("topic", &["base"]),
        commit("base", &[]),
    ];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);
    let styles =
        |i| cell_styles(&built.cells(i, &commits, &Spotlight::NONE, SymbolSet::BranchDrawing));
    assert_eq!(built.lane_count(), 2);
    let test_author =
        built.cells(0, &commits, &Spotlight::NONE, SymbolSet::BranchDrawing)[0].node_color;
    assert!(matches!(test_author, GraphColor::Author(_)));
    assert_eq!(styles(0), vec![test_author]);
    assert_eq!(styles(1), vec![test_author, test_author, test_author]);
    assert_eq!(
        styles(2),
        vec![test_author, GraphColor::Default, test_author]
    );
    assert_eq!(styles(3), vec![test_author, test_author, test_author]);
}

#[test]
fn clipped_cells_trims_trailing_blanks_caps_at_one_third_and_rescues_clipped_commit_dots() {
    let mut top = commit("top", &["octo"]);
    top.current = true;
    top.branches = vec!["main".to_owned()];
    let octo = commit("octo", &["base", "b1", "b2", "b3", "b4", "b5", "b6"]);
    let b6_merge = commit("b6", &["base", "b5"]);
    let b5_single = commit("b5", &["base"]);
    let b4 = commit("b4", &["base"]);
    let b3 = commit("b3", &["base"]);
    let b2 = commit("b2", &["base"]);
    let b1 = commit("b1", &["base"]);
    let base = commit("base", &[]);
    let commits = vec![top, octo, b6_merge, b5_single, b4, b3, b2, b1, base];
    let built = CommitGraph::new(&commits);
    verify_graph_topology(&built, &commits);

    // Row 0 (`top`) is a 1-lane linear commit above an 8-lane octopus merge -> tight length is 1!
    let tight0 = built.clipped_cells(0, &commits, 120, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(tight0.len(), 1);
    assert_eq!(tight0[0].node, "\u{f5f6}");

    // Narrow 30-col pane (`30 / 3 = 10` cols -> `max_cells = 5`, `pipe_limit = 4`):
    // - Row 1 (`octo`, commit at lane 0, pipes to lane 6): shows `\u{f5d2}` / `┈` fade in final cell
    let r1_br = built.clipped_cells(1, &commits, 30, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(r1_br.len(), 5);
    assert_eq!(r1_br[0].node, "\u{f605}"); // outline merge ring (up + down + right)
    assert_eq!((r1_br[4].node, r1_br[4].link), ("\u{f5d2}", " "));

    // - Row 2 (`b6` merge at lane 6 >= 4): rescues outline merge ring `\u{f5d2}\u{f5f3}` / `┈◎`!
    let r2_br = built.clipped_cells(2, &commits, 30, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(r2_br.len(), 5);
    assert_eq!((r2_br[4].node, r2_br[4].link), ("\u{f5d2}", "\u{f5f3}"));
    let r2_bx = built.clipped_cells(2, &commits, 30, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!((r2_bx[4].node, r2_bx[4].link), ("┈", "◎"));

    // - Row 3 (`b5` single commit at lane >= 4): rescues filled commit dot `\u{f5d2}\u{f5f2}` / `┈○`!
    let r3_br = built.clipped_cells(3, &commits, 30, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!((r3_br[4].node, r3_br[4].link), ("\u{f5d2}", "\u{f5f2}"));
    let r3_bx = built.clipped_cells(3, &commits, 30, &Spotlight::NONE, SymbolSet::BoxDrawing);
    assert_eq!((r3_bx[4].node, r3_bx[4].link), ("┈", "○"));
}

#[test]
fn jump_target_resolves_fork_base_on_merges_and_side_branches_including_foxtrot_and_out_of_slice() {
    // 1. Standard trunk merge + multi-commit side branch + root commit
    let mut head = commit("head", &["m1"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    let m1 = commit("m1", &["t2", "s2"]);
    let s2 = commit("s2", &["s1"]);
    let s1 = commit("s1", &["fork_base"]);
    let t2 = commit("t2", &["t1"]);
    let t1 = commit("t1", &["fork_base"]);
    let fork_base = commit("fork_base", &["root"]);
    let root = commit("root", &[]);

    let commits = vec![head, m1, s2, s1, t2, t1, fork_base, root];
    let graph = CommitGraph::new(&commits);

    // Regular trunk commit -> immediate parent
    assert_eq!(graph.jump_target(0, &commits), Some(CommitHash::new("m1")));
    // Trunk merge commit -> fork_base where s2..s1 diverged from trunk!
    assert_eq!(
        graph.jump_target(1, &commits),
        Some(CommitHash::new("fork_base"))
    );
    // Top of contiguous side branch `s2` (parent `s1` is adjacent at index 3) -> teleports to `fork_base`!
    assert_eq!(
        graph.jump_target(2, &commits),
        Some(CommitHash::new("fork_base"))
    );
    // `s1` (parent `fork_base` is non-adjacent at index 6) -> jumps directly to `fork_base`!
    assert_eq!(
        graph.jump_target(3, &commits),
        Some(CommitHash::new("fork_base"))
    );
    // `fork_base` -> `root`; `root` -> None
    assert_eq!(
        graph.jump_target(6, &commits),
        Some(CommitHash::new("root"))
    );
    assert_eq!(graph.jump_target(7, &commits), None);

    // 2. Foxtrot merge on trunk (`parents[0]` is topic, `parents[1]` is mainline trunk):
    //    `jump_target` traces the non-trunk topic parent (`topic1`) to its fork base (`main1`)!
    let mut fox_merge = commit("fox_merge", &["topic1", "main1"]);
    fox_merge.current = true;
    fox_merge.branches = vec!["main".to_owned()];
    let topic1 = commit("topic1", &["topic0"]);
    let topic0 = commit("topic0", &["main1"]);
    let mut main1 = commit("main1", &["main0"]);
    main1.tags = vec!["v1.0.0".to_owned()];
    let main0 = commit("main0", &[]);
    let fox_commits = vec![fox_merge, topic1, topic0, main1, main0];
    let fox_graph = CommitGraph::new(&fox_commits);
    assert_eq!(
        fox_graph.jump_target(0, &fox_commits),
        Some(CommitHash::new("main1"))
    );

    // 3. Out-of-slice parent hash returned when side branch exits loaded window
    let mut slice_merge = commit("slice_merge", &["trunk_1", "side_top"]);
    slice_merge.current = true;
    slice_merge.branches = vec!["main".to_owned()];
    let side_top = commit("side_top", &["unloaded_fork_base"]);
    let trunk_1 = commit("trunk_1", &["unloaded_trunk"]);
    let slice = vec![slice_merge, side_top, trunk_1];
    let slice_graph = CommitGraph::new(&slice);
    assert_eq!(
        slice_graph.jump_target(0, &slice),
        Some(CommitHash::new("unloaded_fork_base"))
    );
    assert_eq!(
        slice_graph.jump_target(1, &slice),
        Some(CommitHash::new("unloaded_fork_base"))
    );
}

#[test]
fn spotlight_lights_side_branch_merges_fork_base_and_both_elided_fade_stubs_while_dimming_unrelated()
 {
    // Build a graph with:
    // - `head` (0, trunk) -> `m_side` (1, trunk merge of `side_2` -> `side_1` -> `fork_base`)
    // - `m_other` (4, trunk merge of unrelated `other_1` -> `t_mid`)
    // - 35 trunk commits so `side_1 -> fork_base` elides with `FadeOut` (`\u{f5d4}`) and `FadeIn` (`\u{f5d5}`)!
    let mut commits = Vec::new();
    let mut head = commit("head", &["m_side"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    commits.push(head); // 0
    commits.push(commit("m_side", &["m_other", "side_2"])); // 1
    commits.push(commit("side_2", &["side_1"])); // 2
    commits.push(commit("side_1", &["fork_base"])); // 3 (long edge > 30!)
    commits.push(commit("m_other", &["t_01", "other_1"])); // 4
    commits.push(commit("other_1", &["t_02"])); // 5

    for idx in 1..=35 {
        let cur = format!("t_{idx:02}");
        let next = if idx < 35 {
            format!("t_{:02}", idx + 1)
        } else {
            "fork_base".to_owned()
        };
        commits.push(commit(&cur, &[&next]));
    }
    let fork_base_idx = commits.len();
    commits.push(commit("fork_base", &["root"]));
    let root_idx = commits.len();
    commits.push(commit("root", &[]));

    let graph = CommitGraph::with_max_edge_span(&commits, 20);
    let spot = graph.spotlight(
        &commits,
        SpotlightTarget {
            commit_index: 2, // `side_2`
            lane: None,
        },
    );
    assert!(spot.is_active());

    // Side branch (`side_2`, `side_1`), trunk merge (`m_side`), and trunk fork base (`fork_base`) are ALL lit!
    assert!(spot.contains_commit(1), "trunk merge m_side must be lit");
    assert!(spot.contains_commit(2), "side_2 must be lit");
    assert!(spot.contains_commit(3), "side_1 must be lit");
    assert!(spot.contains_commit(fork_base_idx), "fork_base must be lit");

    // Unrelated commits (`head`, `m_other`, `other_1`, intermediate trunk, `root`) are dimmed!
    assert!(!spot.contains_commit(0));
    assert!(!spot.contains_commit(4));
    assert!(!spot.contains_commit(5));
    assert!(!spot.contains_commit(10));
    assert!(!spot.contains_commit(root_idx));

    // Verify `FadeOut` (`\u{f5d4}`) and `FadeIn` (`\u{f5d5}`) stubs of `side_1 -> fork_base` are NOT dimmed,
    // while trunk pass-through pipes on intermediate commits ARE dimmed!
    let mut saw_lit_fade_out = false;
    let mut saw_lit_fade_in = false;
    for idx in 0..commits.len() {
        let cells = graph.cells(idx, &commits, &spot, SymbolSet::BranchDrawing);
        for cell in cells.iter() {
            if cell.node == "\u{f5d4}" {
                assert!(
                    !cell.node_dimmed,
                    "FadeOut stub at index {idx} must stay bright"
                );
                saw_lit_fade_out = true;
            }
            if cell.node == "\u{f5d5}" {
                assert!(
                    !cell.node_dimmed,
                    "FadeIn stub at index {idx} must stay bright"
                );
                saw_lit_fade_in = true;
            }
        }
    }
    assert!(saw_lit_fade_out, "expected elided FadeOut stub");
    assert!(saw_lit_fade_in, "expected elided FadeIn stub");

    // Also verify hovering the pass-through pipe of `side_1` at commit 4 (`m_other`, lane 1)
    // spotlights the exact same side branch (`side_2`, `side_1`, `m_side`, `fork_base`)!
    let lane_spot = graph.spotlight(
        &commits,
        SpotlightTarget {
            commit_index: 4,
            lane: Some(1),
        },
    );
    assert!(lane_spot.contains_commit(1));
    assert!(lane_spot.contains_commit(2));
    assert!(lane_spot.contains_commit(3));
    assert!(lane_spot.contains_commit(fork_base_idx));
    assert!(!lane_spot.contains_commit(5));
}

#[test]
fn coalesced_shared_pipe_and_crossing_z_order_stay_bright_for_participating_branch() {
    // Two side branches `branch_a` (lane 1) and `branch_b` (lane 2 -> coalesces into lane 1!)
    // both fork from `fork_base` (index 8), while `branch_c` (lane 2/3) merges at `m_c` (index 3)
    // and forks from `t_mid` (index 7), crossing horizontally over lane 1!
    let mut head = commit("head", &["m_a"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    let m_a = commit("m_a", &["m_b", "branch_a"]); // 1: lane 0 -> starts pipe to branch_a on lane 1
    let m_b = commit("m_b", &["m_c", "branch_b"]); // 2: lane 0 -> starts pipe to branch_b on lane 2
    let m_c = commit("m_c", &["t_mid", "branch_c"]); // 3: lane 0 -> starts pipe to branch_c on lane 3
    let branch_a = commit("branch_a", &["fork_base"]); // 4: lane 1 -> starts pipe to fork_base on lane 1
    let branch_b = commit("branch_b", &["fork_base"]); // 5: lane 2 -> coalesces into lane 1 pipe!
    let branch_c = commit("branch_c", &["t_mid"]); // 6: lane >= 2 -> crosses lane 1 pipe!
    let mut t_mid = commit("t_mid", &["fork_base"]); // 7: lane 0
    t_mid.tags = vec!["v1.0.0".to_owned()];
    let fork_base = commit("fork_base", &[]); // 8: lane 0

    let commits = vec![
        head, m_a, m_b, m_c, branch_a, branch_b, branch_c, t_mid, fork_base,
    ];
    let graph = CommitGraph::new(&commits);
    assert_eq!(graph.commit_lane(4), Some(1));
    assert_eq!(graph.commit_lane(5), Some(2));
    assert_eq!(graph.commit_lane(7), Some(0));

    // 1. Spotlighting `branch_b` (index 5, which coalesced into `branch_a`'s lane 1 pipe!)
    //    must keep the shared segment on lane 1 at indices 5, 6, 7 down to `fork_base` (8) BRIGHT!
    let spot_b = graph.spotlight(
        &commits,
        SpotlightTarget {
            commit_index: 5,
            lane: None,
        },
    );
    assert!(spot_b.contains_commit(2)); // m_b
    assert!(spot_b.contains_commit(5)); // branch_b
    assert!(spot_b.contains_commit(8)); // fork_base
    assert!(!spot_b.contains_commit(4)); // branch_a is NOT lit

    for idx in [5usize, 6, 7, 8] {
        let cells = graph.cells(idx, &commits, &spot_b, SymbolSet::BranchDrawing);
        assert!(
            !cells[1].node_dimmed,
            "shared coalesced pipe at index {idx} lane 1 must stay lit for branch_b: {cells:?}"
        );
    }

    // 2. Spotlighting `branch_a` (index 4) ALSO keeps the shared pipe at indices 4..=8 BRIGHT!
    let spot_a = graph.spotlight(
        &commits,
        SpotlightTarget {
            commit_index: 4,
            lane: None,
        },
    );
    for idx in [4usize, 5, 6, 7, 8] {
        let cells = graph.cells(idx, &commits, &spot_a, SymbolSet::BranchDrawing);
        assert!(
            !cells[1].node_dimmed,
            "shared coalesced pipe at index {idx} lane 1 must stay lit for branch_a: {cells:?}"
        );
    }

    // 3. Crossing Z-order: spotlighting `branch_c` (index 6) makes its horizontal merge/fork
    //    pipes at `m_c` (index 3) and `t_mid` (index 7) cross lane 1 (`branch_a`/`branch_b` dimmed vertical pipe)
    //    and paint `PassOver` (`\u{f5d0}` in BranchDrawing, `─` in BoxDrawing) UNDIMMED on top!
    let spot_c = graph.spotlight(
        &commits,
        SpotlightTarget {
            commit_index: 6,
            lane: None,
        },
    );
    for cross_idx in [3usize, 7] {
        let br = graph.cells(cross_idx, &commits, &spot_c, SymbolSet::BranchDrawing);
        assert_eq!(br[1].node, "\u{f5d0}", "index {cross_idx}");
        assert!(!br[1].node_dimmed, "index {cross_idx}");
        assert!(!br[1].link_dimmed, "index {cross_idx}");

        let bx = graph.cells(cross_idx, &commits, &spot_c, SymbolSet::BoxDrawing);
        assert_eq!(bx[1].node, "─", "index {cross_idx}");
        assert!(!bx[1].node_dimmed, "index {cross_idx}");
        assert!(!bx[1].link_dimmed, "index {cross_idx}");
    }
}

#[test]
fn pass_through_cells_match_parent_commit_author_color_on_trunk() {
    let mut head = commit("head", &["parent"]);
    head.current = true;
    head.branches = vec!["main".to_owned()];
    head.author = "Alice".to_owned();

    let mut parent = commit("parent", &[]);
    parent.author = "Bob".to_owned();

    let commits = vec![head, parent];
    let graph = CommitGraph::with_author_colors(&commits, DEFAULT_MAX_EDGE_SPAN, |author| {
        if author == "Alice" {
            GraphColor::Author(11)
        } else {
            GraphColor::Author(22)
        }
    });

    let head_cells = graph.cells(0, &commits, &Spotlight::NONE, SymbolSet::BranchDrawing);
    let drawer_cells = graph.pass_through_cells(0, 100, &Spotlight::NONE, SymbolSet::BranchDrawing);
    assert_eq!(head_cells[0].node_color, GraphColor::Author(11));
    assert_eq!(drawer_cells[0].node_color, head_cells[0].node_color);
}

#[test]
fn origin_head_pins_non_main_default_branch_to_lane_zero() {
    let mut feat = commit("feat_tip", &["dev_base"]);
    feat.current = true;
    feat.branches = vec!["feat/work".to_owned()];

    let mut origin_dev = commit("origin_dev", &["dev_base"]);
    origin_dev.origin_head = true;
    origin_dev.branches = vec!["dev".to_owned()];
    origin_dev.remotes = vec!["origin/dev".to_owned()];

    let dev_base = commit("dev_base", &[]);

    let commits = vec![feat, origin_dev, dev_base];
    let graph = CommitGraph::new(&commits);
    verify_graph_topology(&graph, &commits);

    assert_eq!(graph.commit_lane(0), Some(1));
    assert_eq!(graph.commit_lane(1), Some(0));
    assert_eq!(graph.commit_lane(2), Some(0));
}
