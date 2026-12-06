use std::rc::Rc;

use file_types::CommitHash;
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx, use_state};
use ui::components::{Context, PickerTarget, RevisionHeader, Ui, UiProps};
use ui::ratatui::style::Modifier;
use ui::{Commit, RangeBase, RevisionRange, Theme};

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
    initial_picking: Option<PickerTarget>,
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
    initial_picking: Option<PickerTarget>,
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
    initial_picking: Option<PickerTarget>,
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
fn worktree_renders_from_to_semantic_icons_repo_branch_and_muted_swap() {
    let mut harness = mount(RevisionRange::Worktree, None, 110);
    let line = harness.screen_line(0);
    assert!(line.contains("\u{e0b6}From\u{e0b4}"), "{line:?}");
    assert!(line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"), "{line:?}");
    assert!(
        !line.contains("6152138"),
        "named branch should not append commit hash: {line:?}"
    );
    assert!(line.contains("\u{e0b6}to\u{e0b4}"), "{line:?}");
    assert!(
        line.contains("\u{e0b6}\u{e5fe} Working tree ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(line.contains("\u{e0b6}\u{ebcb} \u{e0b4}"), "{line:?}");
    assert!(line.contains("codediff  \u{f418} main"), "{line:?}");
    assert!(
        col_of(&line, "codediff") > col_of(&line, "Working tree") + 10,
        "repo/branch should be right-aligned: {line:?}"
    );

    let pill_bg = Theme::DARK.normal.patch(Theme::DARK.surface).bg;
    let icon_style = harness.style_at(col_of(&line, "\u{f418}"), 0);
    let label_style = harness.style_at(col_of(&line, "main"), 0);
    let swap_style = harness.style_at(col_of(&line, "\u{ebcb}"), 0);
    let to_style = harness.style_at(col_of(&line, "\u{e0b6}to\u{e0b4}") + 1, 0);
    assert_eq!(harness.style_at(0, 0).bg, Theme::DARK.normal.bg);
    assert_eq!(icon_style.bg, pill_bg);
    assert_eq!(icon_style.fg, Some(Theme::DARK.tree.directory));
    assert_eq!(label_style.bg, pill_bg);
    assert_eq!(label_style.fg, Some(Theme::DARK.tree.name));
    assert_eq!(swap_style.fg, Some(Theme::DARK.tree.count));
    assert_eq!(to_style.fg, Some(Theme::DARK.tree.count));
}

#[test]
fn between_and_merge_base_render_tag_and_commit_icons_and_swap() {
    let (mut harness, pool) = mount_with_commits(
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "deadbee".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        (*sample_commits()).clone(),
        110,
    );
    let before = harness.screen_line(0);
    assert!(
        before.contains("\u{e0b6}\u{f412} v0.29.0 ▾\u{e0b4}"),
        "{before:?}"
    );
    assert!(before.contains("\u{e0b6}to\u{e0b4}"), "{before:?}");
    assert!(
        before.contains("\u{e0b6}\u{f417} deadbee ▾\u{e0b4}"),
        "{before:?}"
    );
    assert!(before.contains(" \u{e0b6}\u{ebcb} \u{e0b4}"), "{before:?}");
    harness.click(col_of(&before, "\u{ebcb}"), 0);
    support::fake_services::wait_pool(&pool, &mut harness);
    let after = harness.screen_line(0);
    assert!(
        col_of(&after, "\u{f417} deadbee") < col_of(&after, "\u{f412} v0.29.0"),
        "clicking swap should swap endpoints: {after:?}"
    );

    let (mut merge_base, mb_pool) = mount_with_commits(
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "6152138".to_owned(),
            base: RangeBase::MergeBase,
        },
        None,
        (*sample_commits()).clone(),
        110,
    );
    let mb_line = merge_base.screen_line(0);
    assert!(
        mb_line.contains("\u{e0b6}\u{e725} merge-base\u{e0b4}"),
        "{mb_line:?}"
    );
    assert!(
        mb_line.contains("\u{e0b6}\u{f412} v0.29.0 ▾\u{e0b4}"),
        "{mb_line:?}"
    );
    assert!(
        mb_line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"),
        "{mb_line:?}"
    );
    assert!(
        mb_line.contains(" \u{e0b6}\u{ebcb} \u{e0b4}"),
        "{mb_line:?}"
    );

    // Clicking swap preserves MergeBase.
    merge_base.click(col_of(&mb_line, "\u{ebcb}"), 0);
    support::fake_services::wait_pool(&mb_pool, &mut merge_base);
    let mb_swapped = merge_base.screen_line(0);
    assert!(
        mb_swapped.contains("\u{e0b6}\u{e725} merge-base\u{e0b4}"),
        "swap should preserve merge-base: {mb_swapped:?}"
    );
    assert!(
        col_of(&mb_swapped, "\u{f418} main") < col_of(&mb_swapped, "\u{f412} v0.29.0"),
        "endpoints should be swapped: {mb_swapped:?}"
    );
}

#[test]
fn clicking_to_toggles_direct_and_merge_base_and_is_disabled_on_worktree() {
    // 1. Range: Direct <-> MergeBase
    let (mut range_h, range_pool) = mount_with_commits(
        RevisionRange::Range {
            from: "fb0d76c".to_owned(),
            to: "6152138".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        (*sample_commits()).clone(),
        110,
    );
    let line = range_h.screen_line(0);
    range_h.click(col_of(&line, "\u{e0b6}to\u{e0b4}") + 1, 0);
    support::fake_services::wait_pool(&range_pool, &mut range_h);
    let mb_line = range_h.screen_line(0);
    assert!(
        mb_line.contains("\u{e0b6}\u{e725} merge-base\u{e0b4}"),
        "{mb_line:?}"
    );
    range_h.click(col_of(&mb_line, "merge-base"), 0);
    support::fake_services::wait_pool(&range_pool, &mut range_h);
    assert!(
        range_h.screen_line(0).contains("\u{e0b6}to\u{e0b4}"),
        "{:?}",
        range_h.screen_line(0)
    );

    // 2. WorkingTree (non-HEAD): Direct <-> MergeBase, and muted swap is a no-op
    let (mut wt_h, wt_pool) = mount_with_commits(
        RevisionRange::WorkingTree {
            from: "fb0d76c".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        (*sample_commits()).clone(),
        110,
    );
    let wt_line = wt_h.screen_line(0);
    wt_h.click(col_of(&wt_line, "\u{e0b6}to\u{e0b4}") + 1, 0);
    support::fake_services::wait_pool(&wt_pool, &mut wt_h);
    let wt_mb = wt_h.screen_line(0);
    assert!(
        wt_mb.contains("\u{e0b6}\u{e725} merge-base\u{e0b4}"),
        "{wt_mb:?}"
    );
    // Muted swap does nothing on WorkingTree.
    wt_h.click(col_of(&wt_mb, "\u{ebcb}"), 0);
    support::fake_services::wait_pool(&wt_pool, &mut wt_h);
    assert!(
        wt_h.screen_line(0).contains("Working tree"),
        "{:?}",
        wt_h.screen_line(0)
    );

    // 3. Worktree (HEAD -> Working tree): clicking `to` is disabled
    let mut worktree_h = mount(RevisionRange::Worktree, None, 110);
    let w_line = worktree_h.screen_line(0);
    worktree_h.click(col_of(&w_line, "\u{e0b6}to\u{e0b4}") + 1, 0);
    assert!(
        worktree_h.screen_line(0).contains("\u{e0b6}to\u{e0b4}"),
        "Worktree should not toggle to merge-base: {:?}",
        worktree_h.screen_line(0)
    );
}

#[test]
fn from_commit_mode_toggle_is_stateless_and_expands_commit_to_parent_range() {
    let accent = Theme::DARK
        .border_focused
        .fg
        .unwrap_or(Theme::DARK.tree.name);
    let (mut harness, pool) = mount_with_commits(
        RevisionRange::Worktree,
        None,
        (*sample_commits()).clone(),
        110,
    );
    let line = harness.screen_line(0);
    assert!(line.contains("\u{e0b6}From\u{e0b4}"), "{line:?}");

    // Click From -> enters Commit mode at HEAD (6152138) AND opens the Commit picker.
    harness.click(col_of(&line, "From"), 0);
    support::fake_services::wait_pool(&pool, &mut harness);
    let commit_line = harness.screen_line(0);
    assert!(
        commit_line.contains("\u{e0b6}\u{f417} Commit\u{e0b4}"),
        "{commit_line:?}"
    );
    assert!(
        commit_line.contains("\u{e0b6}\u{f417} 6152138  feat: revision header ▾\u{e0b4}"),
        "{commit_line:?}"
    );
    assert!(!commit_line.contains("\u{ebcb}"), "{commit_line:?}");
    assert_eq!(
        harness.style_at(col_of(&commit_line, "6152138"), 0).fg,
        Some(accent),
        "entering Commit mode should open and highlight the Commit selector pill"
    );

    // Click Commit -> expands 6152138 into parent..commit (v0.29.0 to main) and closes picker.
    harness.click(col_of(&commit_line, "Commit"), 0);
    support::fake_services::wait_pool(&pool, &mut harness);
    let expanded = harness.screen_line(0);
    assert!(expanded.contains("\u{e0b6}From\u{e0b4}"), "{expanded:?}");
    assert!(expanded.contains("\u{e0b6}to\u{e0b4}"), "{expanded:?}");
    assert!(
        expanded.contains("\u{e0b6}\u{f412} v0.29.0 ▾\u{e0b4}"),
        "{expanded:?}"
    );
    assert!(
        expanded.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"),
        "{expanded:?}"
    );
    assert_ne!(
        harness.style_at(col_of(&expanded, "main"), 0).fg,
        Some(accent),
        "expanding Commit to From should close the picker"
    );

    // Root commit (0 parents) falls back cleanly to Worktree when clicking Commit.
    let (mut root_h, root_pool) = mount_with_commits(
        RevisionRange::Commit("deadbee".to_owned()),
        Some(PickerTarget::Commit),
        (*sample_commits()).clone(),
        110,
    );
    let root_line = root_h.screen_line(0);
    root_h.click(col_of(&root_line, "Commit"), 0);
    support::fake_services::wait_pool(&root_pool, &mut root_h);
    let fallback = root_h.screen_line(0);
    assert!(
        fallback.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}")
            && fallback.contains("\u{e0b6}\u{e5fe} Working tree ▾\u{e0b4}"),
        "root commit should fall back to Worktree: {fallback:?}"
    );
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
    let mut harness = mount(RevisionRange::Worktree, None, 54);
    let line = harness.screen_line(0);
    assert!(line.contains("\u{e0b6}\u{f418} main ▾\u{e0b4}"), "{line:?}");
    assert!(
        line.contains("\u{e0b6}\u{e5fe} Working tree ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(!line.contains("codediff"), "{line:?}");

    let mut narrow_commit = mount(RevisionRange::Commit("6152138".to_owned()), None, 32);
    let commit_line = narrow_commit.screen_line(0);
    assert!(
        commit_line.contains("\u{e0b6}\u{f417} Commit\u{e0b4}"),
        "{commit_line:?}"
    );
    assert!(
        commit_line.contains("\u{e0b6}\u{f417} 6152138 ▾\u{e0b4}"),
        "narrow Commit mode should degrade cleanly to hash only: {commit_line:?}"
    );

    let mut cjk_commits = (*sample_commits()).clone();
    cjk_commits[0].subject = "修复中文标题在窄屏下的截断宽度边界处理🚀".to_owned();
    let (mut cjk_commit, _pool) = mount_with_commits(
        RevisionRange::Commit("6152138".to_owned()),
        None,
        cjk_commits,
        58,
    );
    let cjk_line = cjk_commit.screen_line(0);
    assert!(
        cjk_line.contains("\u{e0b6}\u{f417} 6152138  ") && cjk_line.contains("… ▾\u{e0b4}"),
        "Commit mode should truncate wide-grapheme subject cleanly with ellipsis: {cjk_line:?}"
    );
}

#[test]
fn pr_number_in_subject_renders_when_commit_has_no_refs_and_loses_to_branch_or_tag() {
    let make = |hash: &str, branches: &[&str], tags: &[&str], subject: &str| Commit {
        hash: CommitHash::new(hash),
        parents: Vec::new(),
        current: false,
        origin_head: false,
        branches: branches.iter().copied().map(str::to_owned).collect(),
        remotes: Vec::new(),
        tags: tags.iter().copied().map(str::to_owned).collect(),
        subject: subject.to_owned(),
        author: "Alex".to_owned(),
        date: "1d ago".to_owned(),
        timestamp: 0,
    };

    let (mut pr_h, _pool) = mount_with_commits(
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "bbbb222".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        vec![
            make(
                "aaaa111",
                &[],
                &[],
                "Merge pull request #42 from user/feat/topic",
            ),
            make("bbbb222", &[], &[], "fix: handle edge case (#42)"),
        ],
        110,
    );
    let pr_line = pr_h.screen_line(0);
    assert!(
        pr_line.contains("\u{e0b6}\u{f407} #42 ▾\u{e0b4}"),
        "{pr_line:?}"
    );
    assert_eq!(
        pr_h.style_at(col_of(&pr_line, "\u{f407}"), 0).fg,
        Some(Theme::DARK.code.keyword)
    );

    let (mut ref_override, _pool) = mount_with_commits(
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "bbbb222".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        vec![
            make("aaaa111", &["feat/topic"], &[], "feat: topic (#42)"),
            make("bbbb222", &[], &["v0.48.0"], "release: v0.48.0 (#42)"),
        ],
        110,
    );
    let override_line = ref_override.screen_line(0);
    assert!(
        override_line.contains("\u{e0b6}\u{f418} feat/topic ▾\u{e0b4}"),
        "{override_line:?}"
    );
    assert!(
        override_line.contains("\u{e0b6}\u{f412} v0.48.0 ▾\u{e0b4}"),
        "{override_line:?}"
    );
    assert!(
        !override_line.contains("#42"),
        "branch and tag should take priority over PR number: {override_line:?}"
    );

    let (mut plain_h, _pool) = mount_with_commits(
        RevisionRange::Range {
            from: "aaaa111".to_owned(),
            to: "bbbb222".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        vec![
            make("aaaa111", &[], &[], "chore: plain first"),
            make("bbbb222", &[], &[], "chore: plain second"),
        ],
        110,
    );
    let plain_line = plain_h.screen_line(0);
    assert!(
        plain_line.contains("\u{e0b6}\u{f417} aaaa111 ▾\u{e0b4}")
            && plain_line.contains("\u{e0b6}\u{f417} bbbb222 ▾\u{e0b4}"),
        "{plain_line:?}"
    );
}

#[test]
fn remote_branch_takes_priority_over_tag_when_formatting_commit() {
    let commits = vec![
        Commit {
            hash: CommitHash::new("aaaa111"),
            parents: Vec::new(),
            current: true,
            origin_head: false,
            branches: vec!["main".to_owned()],
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "feat: head".to_owned(),
            author: "Alex".to_owned(),
            date: "1h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("bbbb222"),
            parents: vec![CommitHash::new("aaaa111")],
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: vec!["origin/main".to_owned()],
            tags: vec!["v0.48.0".to_owned()],
            subject: "release: v0.48.0 (#42)".to_owned(),
            author: "Alex".to_owned(),
            date: "1d ago".to_owned(),
            timestamp: 0,
        },
    ];
    let (mut harness, _pool) = mount_with_commits(
        RevisionRange::Range {
            from: "bbbb222".to_owned(),
            to: "aaaa111".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        commits,
        110,
    );
    let line = harness.screen_line(0);
    assert!(
        line.contains("\u{e0b6}\u{f418} origin/main ▾\u{e0b4}"),
        "{line:?}"
    );
    assert!(
        !line.contains("v0.48.0") && !line.contains("#42"),
        "remote branch should take priority over tag and PR number: {line:?}"
    );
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
        RevisionRange::Range {
            from: "v0.1.0".to_owned(),
            to: "release/legacy".to_owned(),
            base: RangeBase::Direct,
        },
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
fn multiple_tags_pick_semver_via_shared_tag_priority() {
    let commits = vec![
        Commit {
            hash: CommitHash::new("aaaa111"),
            parents: Vec::new(),
            current: true,
            origin_head: false,
            branches: vec!["main".to_owned()],
            remotes: Vec::new(),
            tags: Vec::new(),
            subject: "feat: head".to_owned(),
            author: "Alex".to_owned(),
            date: "1h ago".to_owned(),
            timestamp: 0,
        },
        Commit {
            hash: CommitHash::new("bbbb222"),
            parents: vec![CommitHash::new("aaaa111")],
            current: false,
            origin_head: false,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: vec!["ci/build-1".to_owned(), "v1.2.0".to_owned()],
            subject: "release: v1.2.0".to_owned(),
            author: "Alex".to_owned(),
            date: "1d ago".to_owned(),
            timestamp: 0,
        },
    ];
    let (mut harness, _pool) = mount_with_commits(
        RevisionRange::Range {
            from: "bbbb222".to_owned(),
            to: "aaaa111".to_owned(),
            base: RangeBase::Direct,
        },
        None,
        commits,
        110,
    );
    let line = harness.screen_line(0);
    assert!(
        line.contains("\u{e0b6}\u{f412} v1.2.0 ▾\u{e0b4}"),
        "semver tag should win over ci/build-1: {line:?}"
    );
    assert!(
        !line.contains("ci/build-1"),
        "lower-priority tag should not be shown: {line:?}"
    );
}
