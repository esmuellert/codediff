use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use file_types::{CommitHash, File, RepoPath, Revs};
use loom::testing::Harness;
use loom::{Node, Scope, component, rsx, use_memo, use_state};
use ui::RevisionRange;
use ui::components::{Context, PickerTarget, RevisionPicker, RevisionPickerProps, Ui, UiProps};
use ui::services::VcsService;
use ui::services::WorkPool;
use ui::{Commit, Theme};

pub use crate::fake_services::wait_pool;

pub fn commit(hash: &str, parents: &[&str], subject: &str) -> Commit {
    Commit {
        hash: CommitHash::new(hash),
        parents: parents.iter().copied().map(CommitHash::new).collect(),
        current: false,
        origin_head: false,
        branches: Vec::new(),
        remotes: Vec::new(),
        tags: Vec::new(),
        subject: subject.to_owned(),
        author: "Alice Chen".to_owned(),
        date: "2026-09-10".to_owned(),
        timestamp: 0,
    }
}

pub fn decorated_commits() -> Vec<Commit> {
    let mut head = commit("fb0d76c", &["91dba92"], "release: v0.29.0 [skip ci]");
    head.current = true;
    head.branches = vec!["main".to_owned()];
    head.remotes = vec!["origin/main".to_owned()];
    head.tags = vec!["v0.29.0".to_owned()];
    head.author = "github-actions[bot]".to_owned();

    let merge = commit(
        "91dba92",
        &["3493f95", "f8b977f"],
        "refactor(ui): restore native scrollbind (#557)",
    );

    let mut topic = commit(
        "f8b977f",
        &["3493f95"],
        "feat: quick jump keys j k q in viewer",
    );
    topic.remotes = vec!["origin/feat/scrollbind".to_owned()];

    let mut tagged = commit("3493f95", &["89480e6"], "release: v0.28.4 [skip ci]");
    tagged.tags = vec!["v0.28.4".to_owned()];
    tagged.author = "github-actions[bot]".to_owned();

    let mut older_tag = commit("89480e6", &[], "release: v0.28.3 [skip ci]");
    older_tag.tags = vec!["v0.28.3".to_owned()];
    older_tag.author = "github-actions[bot]".to_owned();

    vec![head, merge, topic, tagged, older_tag]
}

pub fn fake_worktree_files(count: usize) -> Vec<File> {
    (1..=count)
        .map(|i| {
            File::unchanged_path(
                RepoPath::new(format!("src/file_{i}.rs"), Path::new("/repo")),
                Revs::worktree_against(CommitHash::new("base")),
            )
        })
        .collect()
}

#[component]
pub fn PickerHost(
    scope: &mut Scope,
    vcs: Rc<VcsService>,
    watcher: Rc<ui::services::WatcherService>,
    initial_range: RevisionRange,
    initial_picking: Option<PickerTarget>,
    theme: Theme,
    branch_drawing: bool,
    range_log: Option<Rc<RefCell<RevisionRange>>>,
    picking_log: Option<Rc<RefCell<Option<PickerTarget>>>>,
) -> Node {
    let init_range = initial_range.clone();
    let init_picking = *initial_picking;
    let (revision_range, set_revision_range) = use_state(scope, move || init_range);
    let (picking, set_picking) = use_state(scope, move || init_picking);
    if let Some(log) = range_log.as_ref() {
        *log.borrow_mut() = revision_range.clone();
    }
    if let Some(log) = picking_log.as_ref() {
        *log.borrow_mut() = picking;
    }
    let base = use_memo(scope, (), Context::default);
    let theme_val = *theme;
    let theme_rc = use_memo(scope, theme_val.name, move || theme_val);
    let mut ctx = (*base).clone();
    ctx.theme = theme_rc;
    ctx.branch_drawing = *branch_drawing;
    ctx.revision_range = revision_range;
    ctx.set_revision_range = Some(set_revision_range);
    ctx.picking = picking;
    ctx.set_picking = picking_log.is_some().then_some(set_picking);
    ctx.vcs = Some(Rc::clone(vcs));
    ctx.watcher = Some(Rc::clone(watcher));
    let exit = loom::use_exit(scope);
    let keybindings = Rc::clone(&ctx.keybindings);
    let can_close = picking.is_some() && picking_log.is_some();
    let listeners = loom::Listeners::new().on_key(move |k| {
        if keybindings.matches(ui::Action::Quit, k) {
            if can_close {
                set_picking.set(None);
            } else {
                exit();
            }
            loom::Bubble::Stop
        } else {
            loom::Bubble::Continue
        }
    });
    rsx! {
        Ui {
            value: ctx,
            loom::Column {
                listeners,
                layout: loom::Layout { grow: 1, ..Default::default() },
                ..,
                RevisionPicker { on_highlight: None }
            }
        }
    }
}

pub struct PickerFixture {
    pub commits: Rc<Vec<Commit>>,
    pub worktree_files: Option<usize>,
    pub initial_range: RevisionRange,
    pub initial_picking: Option<PickerTarget>,
    pub theme: Theme,
    pub branch_drawing: bool,
    pub range_log: Option<Rc<RefCell<RevisionRange>>>,
    pub picking_log: Option<Rc<RefCell<Option<PickerTarget>>>>,
}

pub fn mount_picker_with_pool(
    props: PickerFixture,
    width: u16,
    height: u16,
) -> (Harness, WorkPool) {
    let commits_vec = (*props.commits).clone();
    let files = props
        .worktree_files
        .map(fake_worktree_files)
        .unwrap_or_default();
    let pool = WorkPool::new();
    let vcs = Rc::new(VcsService::fake(
        pool.clone(),
        move |_| Ok(files.clone()),
        move |_, limit| Ok(commits_vec.iter().take(limit).cloned().collect()),
    ));
    let watcher = Rc::new(ui::services::WatcherService::fake());
    let mut h = Harness::new::<PickerHost>(
        PickerHostProps {
            vcs: Rc::clone(&vcs),
            watcher,
            initial_range: props.initial_range,
            initial_picking: props.initial_picking,
            theme: props.theme,
            branch_drawing: props.branch_drawing,
            range_log: props.range_log,
            picking_log: props.picking_log,
        },
        width,
        height,
    );
    wait_pool(&pool, &mut h);
    (h, pool)
}

pub fn mount_picker(props: PickerFixture, width: u16, height: u16) -> Harness {
    mount_picker_with_pool(props, width, height).0
}

pub fn harness(
    commits: Vec<Commit>,
    worktree_summary: Option<&str>,
    branch_drawing: bool,
    width: u16,
    height: u16,
) -> Harness {
    let (worktree_files, initial_picking) = match worktree_summary {
        Some("changed · 6 files") => (Some(6), None),
        Some("changed · 1 file") => (Some(1), None),
        Some(_) => (Some(0), None),
        None => (None, Some(PickerTarget::From)),
    };
    mount_picker(
        PickerFixture {
            commits: Rc::new(commits),
            worktree_files,
            initial_range: RevisionRange::Worktree,
            initial_picking,
            theme: Theme::DARK,
            branch_drawing,
            range_log: None,
            picking_log: None,
        },
        width,
        height,
    )
}

pub fn press_text(h: &mut Harness, text: &str) {
    for ch in text.chars() {
        let combo =
            loom::crokey::KeyCombination::from(loom::crokey::crossterm::event::KeyCode::Char(ch));
        h.press(combo).force_draw();
    }
}

pub fn selected_row_containing(h: &mut Harness, needle: &str) -> Option<u16> {
    let cursor_bg = Theme::DARK.normal.patch(Theme::DARK.cursor_line).bg;
    let lines = h.screen();
    (0..lines.len() as u16)
        .find(|&y| lines[y as usize].contains(needle) && h.style_at(0, y).bg == cursor_bg)
}
