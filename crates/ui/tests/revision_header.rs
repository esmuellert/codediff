use std::rc::Rc;

use file_types::CommitHash;
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx, use_state};
use ui::RevisionRange;
use ui::components::{Context, RevisionHeader, RevisionSide, Ui, UiProps};
use ui::ratatui::style::Modifier;
use ui::{Commit, Theme};

fn byte_to_col(line: &str, byte_offset: usize) -> u16 {
    line_index::LineIndex::new(&line[..byte_offset], 1)
        .width()
        .0 as u16
}

fn col_of(line: &str, label: &str) -> u16 {
    let byte_offset = line
        .find(label)
        .unwrap_or_else(|| panic!("{label:?} missing from {line:?}"));
    byte_to_col(line, byte_offset)
}

fn sample_commits() -> Rc<Vec<Commit>> {
    Rc::new(vec![
        Commit {
            hash: CommitHash::new("6152138abcdef0123456789"),
            parents: vec![CommitHash::new("fb0d76c1111111111111111")],
            current: true,
            origin_head: false,
            branches: vec!["main".to_owned()],
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "feat: revision header".to_owned(),
            author: "Alex".to_owned(),
            date: "2h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("fb0d76c1111111111111111"),
            parents: vec![CommitHash::new("deadbee2222222222222222")],
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: vec!["v0.29.0".to_owned()],
            subject: "release: v0.29.0".to_owned(),
            author: "Alex".to_owned(),
            date: "1d ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("deadbee2222222222222222"),
            parents: Vec::new(),
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "chore: initial".to_owned(),
            author: "Alex".to_owned(),
            date: "2d ago".to_owned(),
            timestamp: 0,
        },
    ])
}

mod support {
    pub mod fake_services;
}

#[component]
fn HeaderHost(
    scope: &mut Scope,
    initial_range: RevisionRange,
    initial_picking: Option<RevisionSide>,
    vcs: Rc<ui::services::VcsService>,
) -> Node {
    let init_range = initial_range.clone();
    let init_picking = *initial_picking;
    let (revision_range, set_revision_range) = use_state(scope, move || init_range);
    let (picking, set_picking) = use_state(scope, move || init_picking);
    let context = Context {
        theme: Rc::new(Theme::DARK),
        repo_name: Some(Rc::from("codediff")),
        revision_range: revision_range.clone(),
        set_revision_range: Some(set_revision_range),
        picking,
        set_picking: Some(set_picking),
        vcs: Some(Rc::clone(vcs)),
        ..Context::default()
    };
    rsx! {
        Ui {
            value: context,
            RevisionHeader {}
        }
    }
}

fn mount_with_commits(
    initial_range: RevisionRange,
    initial_picking: Option<RevisionSide>,
    commits: Vec<Commit>,
    width: u16,
) -> (Harness, ui::services::WorkPool) {
    let pool = ui::services::WorkPool::new();
    let vcs = Rc::new(ui::services::VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, limit| Ok(commits.iter().take(limit).cloned().collect()),
    ));
    let mut harness = Harness::new::<HeaderHost>(
        HeaderHostProps {
            initial_range,
            initial_picking,
            vcs,
        },
        width,
        1,
    );
    support::fake_services::wait_pool(&pool, &mut harness);
    (harness, pool)
}

fn mount(
    initial_range: RevisionRange,
    initial_picking: Option<RevisionSide>,
    width: u16,
) -> Harness {
    let (harness, _pool) = mount_with_commits(
        initial_range,
        initial_picking,
        (*sample_commits()).clone(),
        width,
    );
    harness
}

#[test]
fn worktree_renders_from_to_semantic_icons_repo_branch_and_hides_swap() {
    let mut harness = mount(RevisionRange::Worktree, None, 110);
    let line = harness.screen_line(0);
    assert!(line.contains(" From "), "{line:?}");
    assert!(line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"), "{line:?}");
    assert!(
        !line.contains("6152138"),
        "named branch should not append commit hash: {line:?}"
    );
    assert!(line.contains("  to  "), "{line:?}");
    assert!(
        line.contains("\u{e0b6}\u{e5fe} Working tree ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(!line.contains("⇄"), "worktree must hide swap: {line:?}");
    assert!(line.contains("codediff  \u{f418} main"), "{line:?}");
    assert!(
        col_of(&line, "codediff") > col_of(&line, "Working tree") + 10,
        "repo/branch should be right-aligned: {line:?}"
    );

    let pill_bg = Theme::DARK.normal.patch(Theme::DARK.surface).bg;
    let icon_style = harness.style_at(col_of(&line, "\u{f418}"), 0);
    let label_style = harness.style_at(col_of(&line, "main"), 0);
    assert_eq!(harness.style_at(0, 0).bg, Theme::DARK.normal.bg);
    assert_eq!(icon_style.bg, pill_bg);
    assert_eq!(icon_style.fg, Some(Theme::DARK.tree.directory));
    assert_eq!(label_style.bg, pill_bg);
    assert_eq!(label_style.fg, Some(Theme::DARK.tree.name));
}

#[test]
fn between_and_merge_base_render_tag_and_commit_icons_and_swap() {
    let (mut harness, pool) = mount_with_commits(
        RevisionRange::Between("fb0d76c".to_owned(), "deadbee".to_owned()),
        None,
        (*sample_commits()).clone(),
        110,
    );
    let before = harness.screen_line(0);
    assert!(
        before.contains("\u{e0b6}\u{f412} v0.29.0 ▾\u{e0b4}"),
        "{before:?}"
    );
    assert!(before.contains("  to  "), "{before:?}");
    assert!(
        before.contains("\u{e0b6}\u{f417} deadbee ▾\u{e0b4}"),
        "{before:?}"
    );
    assert!(before.contains(" \u{e0b6}⇄ \u{e0b4}"), "{before:?}");
    harness.click(col_of(&before, "⇄"), 0);
    support::fake_services::wait_pool(&pool, &mut harness);
    let after = harness.screen_line(0);
    assert!(
        col_of(&after, "\u{f417} deadbee") < col_of(&after, "\u{f412} v0.29.0"),
        "clicking swap should swap endpoints: {after:?}"
    );

    let mut merge_base = mount(
        RevisionRange::MergeBase("fb0d76c".to_owned(), "6152138".to_owned()),
        None,
        110,
    );
    let mb_line = merge_base.screen_line(0);
    assert!(mb_line.contains(" ... "), "{mb_line:?}");
    assert!(
        mb_line.contains("\u{e0b6}\u{f412} v0.29.0 ▾\u{e0b4}"),
        "{mb_line:?}"
    );
    assert!(
        mb_line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"),
        "{mb_line:?}"
    );
    assert!(mb_line.contains(" \u{e0b6}⇄ \u{e0b4}"), "{mb_line:?}");
}

#[test]
fn clicking_pills_toggles_active_highlight() {
    let mut harness = mount(RevisionRange::Worktree, None, 100);
    let line = harness.screen_line(0);
    let left_col = col_of(&line, "main");
    let right_col = col_of(&line, "Working tree");
    let accent = Theme::DARK
        .border_focused
        .fg
        .unwrap_or(Theme::DARK.tree.name);

    harness.click(left_col, 0);
    assert!(
        !harness
            .style_at(left_col, 0)
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        !harness
            .style_at(left_col, 0)
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert_eq!(harness.style_at(left_col, 0).fg, Some(accent));
    assert!(
        !harness
            .style_at(right_col, 0)
            .add_modifier
            .contains(Modifier::BOLD)
    );

    harness.click(right_col, 0);
    assert!(
        !harness
            .style_at(left_col, 0)
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        !harness
            .style_at(right_col, 0)
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        !harness
            .style_at(right_col, 0)
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert_eq!(harness.style_at(right_col, 0).fg, Some(accent));
}

#[test]
fn narrow_width_hides_repo_and_branch_cleanly_without_clipping_endpoints() {
    let mut harness = mount(RevisionRange::Worktree, None, 48);
    let line = harness.screen_line(0);
    assert!(line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"), "{line:?}");
    assert!(
        line.contains("\u{e0b6}\u{e5fe} Working tree ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(!line.contains("codediff"), "{line:?}");
}

#[test]
fn resolves_old_tag_and_branch_beyond_first_five_hundred_commits() {
    let mut commits: Vec<Commit> = (0..650)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parents = if index + 1 < 650 {
                vec![CommitHash::new(format!("{:07x}", index + 1))]
            } else {
                Vec::new()
            };
            Commit {
                hash: CommitHash::new(hash),
                parents,
                current: index == 0,
                origin_head: false,
                branches: if index == 0 {
                    vec!["main".to_owned()]
                } else if index == 580 {
                    vec!["release/legacy".to_owned()]
                } else {
                    Vec::new()
                },
                remotes: Vec::new(),
                tags: if index == 620 {
                    vec!["v0.1.0".to_owned()]
                } else {
                    Vec::new()
                },
                subject: format!("commit-{index:04}"),
                author: "Alex".to_owned(),
                date: "2026-09-01".to_owned(),
                timestamp: 0,
            }
        })
        .collect();
    assert_eq!(commits.len(), 650);
    // Ensure old commits sit well past index 500.
    assert_eq!(commits[580].branches, vec!["release/legacy"]);
    assert_eq!(commits[620].tags, vec!["v0.1.0"]);
    commits.shrink_to_fit();

    let (mut harness, _pool) = mount_with_commits(
        RevisionRange::Between("v0.1.0".to_owned(), "release/legacy".to_owned()),
        None,
        commits,
        120,
    );
    let line = harness.screen_line(0);
    assert!(
        line.contains("\u{e0b6}\u{f412} v0.1.0 ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(
        line.contains("\u{e0b6}\u{f418} release/legacy ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(line.contains("codediff  \u{f418} main"), "{line:?}");
}

#[test]
fn pr_number_in_subject_renders_when_commit_has_no_refs_and_loses_to_branch_or_tag() {
    let commits = vec![
        Commit {
            hash: CommitHash::new("aaa11110000000000000000"),
            parents: vec![CommitHash::new("bbb22220000000000000000")],
            current: true,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "Merge pull request #42 from user/topic".to_owned(),
            author: "Alex".to_owned(),
            date: "1h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("bbb22220000000000000000"),
            parents: vec![CommitHash::new("ccc33330000000000000000")],
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "fix: handle edge case (#42)".to_owned(),
            author: "Alex".to_owned(),
            date: "2h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("ccc33330000000000000000"),
            parents: vec![CommitHash::new("ddd44440000000000000000")],
            current: false,
            origin_head: false,
            branches: vec!["feat/topic".to_owned()],
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "fix: handle edge case (#42)".to_owned(),
            author: "Alex".to_owned(),
            date: "3h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("ddd44440000000000000000"),
            parents: vec![CommitHash::new("eee55550000000000000000")],
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: vec!["v1.0.0".to_owned()],
            subject: "Merge pull request #42 from user/topic".to_owned(),
            author: "Alex".to_owned(),
            date: "4h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("eee55550000000000000000"),
            parents: Vec::new(),
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "chore: plain commit".to_owned(),
            author: "Alex".to_owned(),
            date: "5h ago".to_owned(),
            timestamp: 0,
        },
    ];

    let (mut merge_harness, _pool) = mount_with_commits(
        RevisionRange::Between("bbb2222".to_owned(), "aaa1111".to_owned()),
        None,
        commits.clone(),
        110,
    );
    let merge_line = merge_harness.screen_line(0);
    assert_eq!(
        merge_line.matches("\u{e0b6}\u{f407} #42 ▾\u{e0b4}").count(),
        2,
        "{merge_line:?}"
    );
    assert_eq!(
        merge_harness
            .style_at(col_of(&merge_line, "\u{f407}"), 0)
            .fg,
        Some(Theme::DARK.code.keyword)
    );

    let (mut ref_priority, _pool) = mount_with_commits(
        RevisionRange::Between("ddd4444".to_owned(), "ccc3333".to_owned()),
        None,
        commits.clone(),
        110,
    );
    let ref_line = ref_priority.screen_line(0);
    assert!(
        ref_line.contains("\u{e0b6}\u{f412} v1.0.0 ▾\u{e0b4}"),
        "{ref_line:?}"
    );
    assert!(
        ref_line.contains("\u{e0b6}\u{f418} feat/topic ▾\u{e0b4}"),
        "{ref_line:?}"
    );
    assert!(!ref_line.contains("#42"), "{ref_line:?}");

    let (mut plain, _pool) = mount_with_commits(
        RevisionRange::Between("eee5555".to_owned(), "aaa1111".to_owned()),
        None,
        commits,
        110,
    );
    let plain_line = plain.screen_line(0);
    assert!(
        plain_line.contains("\u{e0b6}\u{f417} eee5555 ▾\u{e0b4}"),
        "{plain_line:?}"
    );
    assert!(
        plain_line.contains("\u{e0b6}\u{f407} #42 ▾\u{e0b4}"),
        "{plain_line:?}"
    );
}

#[test]
fn remote_branch_takes_priority_over_tag_when_formatting_commit() {
    let commits = vec![Commit {
        hash: CommitHash::new("fff66660000000000000000"),
        parents: Vec::new(),
        current: true,
        origin_head: false,
        branches: Vec::new(),
        remotes: vec!["origin/main".to_owned()],
        tags: vec!["v0.48.0".to_owned()],
        subject: "release: v0.48.0 (#42)".to_owned(),
        author: "Alex".to_owned(),
        date: "1h ago".to_owned(),
        timestamp: 0,
    }];

    let (mut harness, _pool) = mount_with_commits(RevisionRange::Worktree, None, commits, 110);
    let line = harness.screen_line(0);
    assert!(
        line.contains("\u{e0b6}\u{f418} origin/main ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(!line.contains("v0.48.0"), "{line:?}");
    assert!(!line.contains("#42"), "{line:?}");
}
