use std::cell::RefCell;
use std::rc::Rc;

use loom::crokey::key;
use loom::testing::Harness;
use ui::RevisionRange;
use ui::components::PickerTarget;
use ui::services::{VcsService, WorkPool};
use ui::{Commit, Theme};

use crate::common::{
    PickerFixture, PickerHost, PickerHostProps, commit, harness, mount_picker,
    mount_picker_with_pool, press_text, selected_row_containing, wait_pool,
};

#[test]
fn start_and_end_keys_jump_across_eighty_virtualized_commits() {
    let commits: Vec<Commit> = (0..80)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            commit(&hash, &[&parent], &format!("subject-{index:02}"))
        })
        .collect();

    let mut h = harness(commits, Some("changed · 6 files"), true, 90, 10);
    assert!(h.screen().join("\n").contains("Working tree"));
    assert!(h.screen().join("\n").contains("subject-00"));
    assert!(!h.screen().join("\n").contains("subject-40"));

    h.press(key!(shift - g)).force_draw().force_draw();
    let bottom = h.screen().join("\n");
    assert!(bottom.contains("subject-79"), "{bottom}");
    assert!(!bottom.contains("subject-00"), "{bottom}");

    h.press(key!(g)).force_draw().force_draw();
    let top = h.screen().join("\n");
    assert!(top.contains("Working tree"), "{top}");
    assert!(top.contains("subject-00"), "{top}");
}

#[test]
fn lazy_loads_five_hundred_commit_batches_at_four_hundred_waterline_without_jumping_scroll_or_selection()
 {
    let all_commits: Vec<Commit> = (0..1200)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let parents: Vec<&str> = if index + 1 < 1200 {
                vec![parent.as_str()]
            } else {
                Vec::new()
            };
            let mut c = commit(&hash, &parents, &format!("subject-{index:04}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            c
        })
        .collect();

    let requested_limits = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let limits_for_vcs = std::sync::Arc::clone(&requested_limits);
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        move |_, limit| {
            if limit != usize::MAX {
                limits_for_vcs.lock().unwrap().push(limit);
            }
            Ok(all_commits.iter().take(limit).cloned().collect())
        },
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        100,
        21, // header = 1 row -> viewport_rows = 20 (PageDown steps by 19 rows)
    );
    wait_pool(&pool, &mut h);

    // Initial mount fetched exactly batch 1 (`skip=0, limit=501`).
    assert_eq!(*requested_limits.lock().unwrap(), vec![501]);
    assert!(selected_row_containing(&mut h, "subject-0000").is_some());

    // Step down 19 times with PageDown (19 * 20 = 380 -> selected = 380, viewport_bottom = 384 < 400):
    // still below the 400 waterline, so NO second batch has been requested yet!
    for _ in 0..19 {
        h.press(key!(pagedown)).force_draw();
    }
    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_limits.lock().unwrap(),
        vec![501],
        "must not prefetch before reaching row 400"
    );
    assert!(selected_row_containing(&mut h, "subject-0380").is_some());

    // One more PageDown brings selected = 400 and after layout clamping viewport_bottom = 404 >= 400!
    // Two draws settle `keep_y_visible` -> `view.clamped_offset()` -> `use_effect` waterline trigger,
    // while preserving the exact selected commit (`subject-0400`) and viewport lines without any jump!
    h.press(key!(pagedown)).force_draw().force_draw();
    let screen_before_append = h.screen();
    let row_before_append = selected_row_containing(&mut h, "subject-0400")
        .expect("subject-0399 selected at waterline");

    wait_pool(&pool, &mut h);
    assert_eq!(*requested_limits.lock().unwrap(), vec![501, 1001]);
    assert_eq!(
        selected_row_containing(&mut h, "subject-0400"),
        Some(row_before_append),
        "appending batch 2 must keep selection on subject-0399 at the exact same screen row"
    );
    assert_eq!(
        h.screen(),
        screen_before_append,
        "appending batch 2 must not jump scroll offset"
    );

    // Continue paging down past row 900 (27 * 20 = 540 -> 400 + 540 = 940 >= 900):
    // triggers batch 3 (`skip=1000, limit=501` -> fake closure receives `1501`), returning the remaining 200 commits (`1000..1200`) and setting `has_more = false`.
    for _ in 0..27 {
        h.press(key!(pagedown)).force_draw();
    }
    wait_pool(&pool, &mut h);
    assert_eq!(*requested_limits.lock().unwrap(), vec![501, 1001, 1501]);
    assert!(selected_row_containing(&mut h, "subject-0940").is_some());

    // Jump to the very end (`$`) -> reaches commit #1199 (`subject-1199`) and triggers NO further batch requests!
    h.press(key!(shift - g)).force_draw().force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_limits.lock().unwrap(),
        vec![501, 1001, 1501],
        "must stop requesting once returned batch <= 500"
    );
    assert!(selected_row_containing(&mut h, "subject-1199").is_some());
}

#[test]
fn page_and_half_page_keys_step_by_viewport_height_in_browse_and_search_modes() {
    let commits: Vec<Commit> = (0..60)
        .map(|index| {
            let hash = format!("{index:07x}");
            let parent = format!("{:07x}", index + 1);
            let mut c = commit(&hash, &[&parent], &format!("entry-{index:02}"));
            if index == 0 {
                c.current = true;
                c.branches = vec!["main".to_owned()];
            }
            c
        })
        .collect();

    // Height = 11 -> Browse header = 1 row -> viewport_rows = 10 -> full page = 9, half page = 5.
    let (mut h, pool) = mount_picker_with_pool(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: None,
            picking_log: None,
        },
        90,
        11,
    );

    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    // PageDown (+10) -> entry-10
    h.press(key!(pagedown)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "entry-10").is_some(),
        "screen:\n{}",
        h.screen().join("\n")
    );

    // Ctrl-d (+5) -> entry-15
    h.press(key!(ctrl - d)).force_draw().force_draw();
    assert!(
        selected_row_containing(&mut h, "entry-15").is_some(),
        "screen:\n{}",
        h.screen().join("\n")
    );

    // Ctrl-u (-5) -> entry-10
    h.press(key!(ctrl - u)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-10").is_some());

    // PageUp (-10) -> entry-00
    h.press(key!(pageup)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    // In `/` search mode: header = 2 rows -> viewport_rows = 9 -> full page = 9, half page = 4,
    // and Ctrl-d / PageDown / PageUp navigate without inserting into the search query, while
    // Ctrl-u clears the query in Editing mode and navigates in Locked mode!
    h.press(key!('/')).force_draw();
    press_text(&mut h, "entry-");
    h.force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} entry-▏"));
    assert!(h.screen_line(1).ends_with("↵ lock \u{e0b4}"));
    assert!(selected_row_containing(&mut h, "entry-00").is_some());

    h.press(key!(pagedown)).force_draw().force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} entry-▏"));
    assert!(selected_row_containing(&mut h, "entry-09").is_some());

    h.press(key!(ctrl - d)).force_draw().force_draw();
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} entry-▏"));
    assert!(selected_row_containing(&mut h, "entry-13").is_some());

    h.press(key!(enter)).force_draw();
    wait_pool(&pool, &mut h);
    assert!(h.screen_line(1).starts_with(" \u{e0b6} \u{f422} entry- "));
    assert!(h.screen_line(1).ends_with("/ edit \u{e0b4}"));

    h.press(key!(ctrl - u)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-09").is_some());

    h.press(key!(pageup)).force_draw().force_draw();
    assert!(selected_row_containing(&mut h, "entry-00").is_some());
}

#[test]
fn pagination_boundary_row_renders_trailing_fade_stub_without_becoming_selectable() {
    let commits = vec![
        {
            let mut c = commit("aaaaaaa", &["bbbbbbb", "ccccccc"], "top merge");
            c.current = true;
            c.branches = vec!["main".to_owned()];
            c
        },
        commit("ccccccc", &["unloaded_side"], "side tip"),
        commit("bbbbbbb", &["unloaded_trunk"], "trunk step"),
    ];
    let range_log = Rc::new(RefCell::new(RevisionRange::Worktree));
    let mut h = mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files: None,
            initial_range: RevisionRange::Worktree,
            initial_picking: Some(PickerTarget::From),
            theme: Theme::DARK,
            branch_drawing: true,
            range_log: Some(Rc::clone(&range_log)),
            picking_log: None,
        },
        90,
        8,
    );

    // Row 0 = header; rows 1..=3 = 3 commits; row 4 = non-selectable trailing fade row (\u{f5d4}).
    let boundary_line = h.screen_line(4);
    assert!(
        boundary_line.starts_with(" \u{f5d4} \u{f5d4}"),
        "expected trailing boundary fade stubs on row 4, got: {boundary_line:?}"
    );

    // `$` jumps to the last real commit (row 3), never to the boundary row (row 4).
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    h.press(key!(shift - g)).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    assert_ne!(h.style_at(0, 4).bg, cursor_bg);

    // Pressing `j` at the bottom and clicking the boundary row (y = 4) both keep row 3 selected!
    h.press(key!(j)).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
    h.click(2, 4).force_draw();
    assert_eq!(h.style_at(0, 3).bg, cursor_bg);
}

#[test]
fn search_lazy_loads_pages_at_waterline_without_jumping_scroll_or_selection() {
    let all_commits: Vec<Commit> = (0..550)
        .map(|index| {
            let mut c = commit(&format!("f{index:06x}"), &[], &format!("item-{index:04}"));
            c.author = "Target Author".to_owned();
            c.timestamp = 1_700_000_000 - index as i64;
            c
        })
        .collect();

    let requested_pages = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(bool, usize)>::new()));
    let pages_for_search = std::sync::Arc::clone(&requested_pages);
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        |_| Ok(Vec::new()),
        |_, _| Ok(Vec::new()),
    ));
    let fake_repo = vcs::Repository::fake(
        |_| Ok(Vec::new()),
        move |_, limit| Ok(all_commits.iter().take(limit).cloned().collect()),
    );
    let search = Rc::new(ui::services::CommitSearchService::fake_pages(
        pool.clone(),
        move |query, cursor, limit, cancel, on_batch| {
            let mut count = 0usize;
            let next = fake_repo
                .search_commits_page(query, cursor, limit, cancel, |batch| {
                    count += batch.len();
                    on_batch(batch);
                })
                .map_err(|e| format!("{e:#}"))?;
            pages_for_search
                .lock()
                .unwrap()
                .push((cursor.is_some(), count));
            Ok(next)
        },
    ));

    #[loom::component]
    fn SearchPaginateHost(
        scope: &mut loom::Scope,
        vcs: Rc<VcsService>,
        search: Rc<ui::services::CommitSearchService>,
    ) -> loom::Node {
        let _ = scope;
        loom::rsx! {
            ui::components::Ui {
                value: ui::components::Context {
                    theme: Rc::new(Theme::DARK),
                    picking: Some(PickerTarget::From),
                    vcs: Some(Rc::clone(vcs)),
                    commit_search: Some(Rc::clone(search)),
                    ..ui::components::Context::default()
                },
                ui::components::RevisionPicker { on_highlight: None }
            }
        }
    }

    // Height = 22 -> search header = 2 rows -> viewport_rows = 20 (PageDown steps by 20 rows).
    let mut h = Harness::new::<SearchPaginateHost>(
        SearchPaginateHostProps {
            vcs: Rc::clone(&vcs),
            search: Rc::clone(&search),
        },
        100,
        22,
    );
    wait_pool(&pool, &mut h);

    h.press(key!('/')).force_draw();
    h.paste("Target Author").force_draw();
    wait_pool(&pool, &mut h);
    h.press(key!(enter)).force_draw();

    // Page 1 fetched strictly 200 commits (`cursor = None`), NOT all 550!
    assert_eq!(*requested_pages.lock().unwrap(), vec![(false, 200)]);
    assert!(selected_row_containing(&mut h, "item-0000").is_some());

    // 4 PageDowns -> selected = 80, viewport_bottom = 84 < 100 (`200 - 100` waterline): no Page 2 yet!
    for _ in 0..4 {
        h.press(key!(pagedown)).force_draw();
    }
    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_pages.lock().unwrap(),
        vec![(false, 200)],
        "must not prefetch Page 2 before reaching row 100"
    );
    assert!(selected_row_containing(&mut h, "item-0080").is_some());

    // One more PageDown brings selected = 100 -> crosses waterline (`>= 100`)!
    // Capture screen & selected row before Page 2 arrives to verify zero scroll/selection jump.
    h.press(key!(pagedown)).force_draw().force_draw();
    // 1. Page 2 checks:
    let (screen_before_append, row_before_append) = (
        h.screen()[2..].to_vec(),
        selected_row_containing(&mut h, "item-0100")
            .expect("item-0100 selected at search waterline"),
    );

    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_pages.lock().unwrap(),
        vec![(false, 200), (true, 200)]
    );
    assert_eq!(
        selected_row_containing(&mut h, "item-0100"),
        Some(row_before_append),
        "appending search Page 2 must keep selection on item-0100 at the exact same screen row"
    );
    assert_eq!(
        h.screen()[2..],
        screen_before_append,
        "appending search Page 2 must not jump scroll offset"
    );

    // Continue paging down past row 300 (`400 - 100`) to trigger Page 3 (`150` remaining commits):
    for _ in 0..10 {
        h.press(key!(pagedown)).force_draw();
    }
    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_pages.lock().unwrap(),
        vec![(false, 200), (true, 200), (true, 150)]
    );
    assert!(selected_row_containing(&mut h, "item-0300").is_some());

    // Jump to bottom (`G`): reaches item-0549 and triggers NO further page requests!
    h.press(key!(shift - g)).force_draw().force_draw();
    wait_pool(&pool, &mut h);
    assert_eq!(
        *requested_pages.lock().unwrap(),
        vec![(false, 200), (true, 200), (true, 150)]
    );
    assert!(selected_row_containing(&mut h, "item-0549").is_some());
}
