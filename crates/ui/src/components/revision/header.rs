//! One-line revision header for selecting mode, endpoints, merge-base, and swap.

use std::rc::Rc;

use crate::{RangeBase, RevisionRange};
use loom::{
    Basis, Gap, GapProps, Layout, Node, NodeHandle, Ref, Row, RowProps, Scope, SetState, Text,
    TextProps, component, rsx, use_context, use_measure,
};
use ratatui::style::Color;

use super::format::text::{cell_width, extract_pr_and_subject, truncate};
use super::{
    PickerTarget, enter_commit_mode, expand_commit_to_range, find_commit, head_commit, range_revs,
    swap_revision_range, toggle_range_base,
};
use crate::Commit;
use crate::components::context::{Context, Ui};
use crate::components::pill::{Pill, PillProps, PillSegment};
use crate::services::VcsService;
use crate::theme::Theme;

const ICON_BRANCH: &str = "\u{f418}";
const ICON_TAG: &str = "\u{f412}";
const ICON_COMMIT: &str = "\u{f417}";
const ICON_PR: &str = "\u{f407}";
const ICON_WORKTREE: &str = "\u{e5fe}";
const ICON_INDEX: &str = "\u{f046}";
const ICON_MERGE_BASE: &str = "\u{e725}";
const DEFAULT_SUBJECT_BUDGET: u16 = 60;
const MIN_SUBJECT_CELLS: u16 = 10;

#[derive(Clone, Copy)]
enum EndpointGlyph {
    Branch,
    Tag,
    Pr,
    Commit,
    Worktree,
    Index,
}

impl EndpointGlyph {
    fn glyph(self) -> &'static str {
        match self {
            Self::Branch => ICON_BRANCH,
            Self::Tag => ICON_TAG,
            Self::Pr => ICON_PR,
            Self::Commit => ICON_COMMIT,
            Self::Worktree => ICON_WORKTREE,
            Self::Index => ICON_INDEX,
        }
    }

    fn colour(self, theme: &Theme) -> Color {
        match self {
            Self::Branch => theme.tree.directory,
            Self::Tag | Self::Worktree => theme.change.modified,
            Self::Pr => theme.code.keyword,
            Self::Commit | Self::Index => theme.tree.previous,
        }
    }
}

struct EndpointLabel {
    glyph: EndpointGlyph,
    text: String,
}

fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

fn format_commit(commit: &Commit) -> EndpointLabel {
    if let Some(branch) = commit.branches.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Branch,
            text: branch.clone(),
        };
    }
    if let Some(remote) = commit.remotes.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Branch,
            text: remote.clone(),
        };
    }
    if let Some(tag) = commit.tags.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Tag,
            text: tag.clone(),
        };
    }
    if let (Some(pr), _) = extract_pr_and_subject(&commit.subject) {
        return EndpointLabel {
            glyph: EndpointGlyph::Pr,
            text: pr,
        };
    }
    EndpointLabel {
        glyph: EndpointGlyph::Commit,
        text: short_hash(commit.hash.as_str()).to_owned(),
    }
}

fn format_head(commits: &[Commit]) -> EndpointLabel {
    head_commit(commits)
        .map(format_commit)
        .unwrap_or_else(|| EndpointLabel {
            glyph: EndpointGlyph::Commit,
            text: "HEAD".to_owned(),
        })
}

fn format_rev(rev: &str, commits: &[Commit]) -> EndpointLabel {
    if rev == "HEAD" {
        return format_head(commits);
    }
    if let Some(commit) = find_commit(rev, commits) {
        if commit.branches.iter().any(|b| b == rev) || commit.remotes.iter().any(|r| r == rev) {
            return EndpointLabel {
                glyph: EndpointGlyph::Branch,
                text: rev.to_owned(),
            };
        }
        if commit.tags.iter().any(|t| t == rev) {
            return EndpointLabel {
                glyph: EndpointGlyph::Tag,
                text: rev.to_owned(),
            };
        }
        return format_commit(commit);
    }
    if rev.len() >= 12 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return EndpointLabel {
            glyph: EndpointGlyph::Commit,
            text: short_hash(rev).to_owned(),
        };
    }
    EndpointLabel {
        glyph: EndpointGlyph::Commit,
        text: rev.to_owned(),
    }
}

fn current_branch(commits: &[Commit]) -> Option<String> {
    let head = head_commit(commits)?;
    if let Some(branch) = head.branches.first() {
        return Some(branch.clone());
    }
    Some(short_hash(head.hash.as_str()).to_owned())
}

fn endpoint_pill(
    key: u32,
    endpoint: &EndpointLabel,
    active: bool,
    theme: &Theme,
    on_pick: impl Fn() + 'static,
) -> (Node, u16) {
    let icon = format!("{} ", endpoint.glyph.glyph());
    let width = Pill::width([icon.as_str(), &endpoint.text, " ▾"]);
    let segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new(icon, endpoint.glyph.colour(theme)),
        PillSegment::new(endpoint.text.as_str(), theme.tree.name),
        PillSegment::new(" ▾", theme.tree.previous),
    ]);
    let node = rsx! {
        Pill {
            key,
            segments,
            active,
            on_click: Some(Rc::new(on_pick)),
        }
    };
    (node, width)
}

fn gap(key: u32, width: u16) -> Node {
    rsx! {
        Gap {
            key,
            layout: Layout {
                basis: Basis::Length(width),
                shrink: 0,
                ..Default::default()
            },
            ..
        }
    }
}

struct HeaderMeta {
    repo: Option<String>,
    repo_width: u16,
    branch_text: Option<String>,
    branch_width: u16,
}

impl HeaderMeta {
    fn from_context(repo_name: Option<&str>, commits: &[Commit]) -> Self {
        let repo = repo_name.filter(|name| !name.is_empty()).map(str::to_owned);
        let branch = current_branch(commits);
        let repo_width = repo.as_deref().map_or(0, cell_width);
        let branch_text = branch.as_deref().map(|b| {
            if repo.is_some() {
                format!("  {ICON_BRANCH} {b}")
            } else {
                format!("{ICON_BRANCH} {b}")
            }
        });
        let branch_width = branch_text.as_deref().map_or(0, cell_width);
        Self {
            repo,
            repo_width,
            branch_text,
            branch_width,
        }
    }

    fn total_width(&self) -> u16 {
        self.repo_width.saturating_add(self.branch_width)
    }

    fn render(self, key: u32, show: bool, theme: &Theme) -> Node {
        if !show {
            return Node::Empty;
        }
        let total_width = self.total_width();
        let repo_node = match self.repo {
            Some(repo_name) => rsx! {
                Text {
                    key: 0u32,
                    text: Rc::from(repo_name),
                    style: theme.normal.fg(theme.tree.previous),
                    layout: Layout {
                        basis: Basis::Length(self.repo_width),
                        shrink: 0,
                        ..Default::default()
                    },
                    ..
                }
            },
            None => Node::Empty,
        };
        let branch_node = match self.branch_text {
            Some(branch_label) => rsx! {
                Text {
                    key: 1u32,
                    text: Rc::from(branch_label),
                    style: theme.normal.fg(theme.tree.directory),
                    layout: Layout {
                        basis: Basis::Length(self.branch_width),
                        shrink: 0,
                        ..Default::default()
                    },
                    ..
                }
            },
            None => Node::Empty,
        };
        rsx! {
            Row {
                key,
                layout: Layout {
                    basis: Basis::Length(total_width),
                    shrink: 0,
                    ..Default::default()
                },
                ..,
                { repo_node }
                { branch_node }
            }
        }
    }
}

fn toggle_target_callback(
    set_picking: Option<SetState<Option<PickerTarget>>>,
    desired: PickerTarget,
) -> Option<Rc<dyn Fn()>> {
    Some(Rc::new(move || {
        if let Some(set_picking) = set_picking {
            set_picking.update(|target| {
                *target = (*target != Some(desired)).then_some(desired);
            });
        }
    }))
}

fn header_row(
    node_ref: Ref<Option<NodeHandle>>,
    theme: &Theme,
    mut left: Vec<Node>,
    meta: Node,
) -> Node {
    let mut children = Vec::with_capacity(left.len() + 4);
    children.push(gap(0, 1));
    children.append(&mut left);
    children.push(rsx! {
        Gap {
            key: 90u32,
            layout: Layout {
                grow: 1,
                shrink: 1,
                ..Default::default()
            },
            ..
        }
    });
    children.push(meta);
    children.push(gap(92, 1));

    rsx! {
        Row {
            node_ref: Some(node_ref),
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                clip: true,
                fill: Some(theme.normal),
                ..Default::default()
            },
            ..,
            { children }
        }
    }
}

fn commit_mode_parts(
    ctx: &Context,
    rev: &str,
    commits: &[Commit],
    available: u16,
    meta_width: u16,
    theme: &Theme,
) -> (Vec<Node>, bool) {
    let mode_icon = format!("{ICON_COMMIT} ");
    let mode_width = Pill::width([mode_icon.as_str(), "Commit"]);
    let mode_segments: Rc<[PillSegment]> = Rc::from([
        PillSegment::new(mode_icon, theme.change.modified),
        PillSegment::new("Commit", theme.tree.name),
    ]);
    let set_range_for_mode = ctx.set_revision_range;
    let set_picking_for_mode = ctx.set_picking;
    let expanded = expand_commit_to_range(rev, commits);
    let mode_pill = rsx! {
        Pill {
            key: 1u32,
            segments: mode_segments,
            active: false,
            on_click: Some(Rc::new(move || {
                if let Some(set_range) = set_range_for_mode {
                    set_range.set(expanded.clone());
                }
                if let Some(set_picking) = set_picking_for_mode {
                    set_picking.set(None);
                }
            })),
        }
    };

    let commit = find_commit(rev, commits);
    let hash_text = commit
        .map(|c| short_hash(c.hash.as_str()).to_owned())
        .unwrap_or_else(|| {
            if rev.len() >= 12 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                short_hash(rev).to_owned()
            } else {
                rev.to_owned()
            }
        });
    let subject = commit.map(|c| c.subject.as_str()).filter(|s| !s.is_empty());

    let commit_icon = format!("{ICON_COMMIT} ");
    let base_commit_width = Pill::width([commit_icon.as_str(), &hash_text, " ▾"]);
    // Leading 1 + mode + gap 1 + base_commit_width + trailing 1.
    let fixed_width = 1u16
        .saturating_add(mode_width)
        .saturating_add(1)
        .saturating_add(base_commit_width)
        .saturating_add(1);
    let meta_reserved = if meta_width > 0 {
        2u16.saturating_add(meta_width)
    } else {
        0
    };

    let (show_meta, subject_budget) = if available == 0 {
        (meta_width > 0, Some(DEFAULT_SUBJECT_BUDGET))
    } else if available
        >= fixed_width
            .saturating_add(meta_reserved)
            .saturating_add(2 + MIN_SUBJECT_CELLS)
    {
        (
            meta_width > 0,
            Some(
                available
                    .saturating_sub(fixed_width)
                    .saturating_sub(meta_reserved)
                    .saturating_sub(2),
            ),
        )
    } else if available >= fixed_width.saturating_add(meta_reserved) {
        (meta_width > 0, None)
    } else {
        (
            false,
            (available >= fixed_width.saturating_add(2 + MIN_SUBJECT_CELLS))
                .then(|| available.saturating_sub(fixed_width).saturating_sub(2)),
        )
    };

    let mut commit_segments = vec![
        PillSegment::new(commit_icon, theme.tree.previous),
        PillSegment::new(hash_text, theme.change.modified),
    ];
    if let (Some(subj), Some(budget)) = (subject, subject_budget) {
        commit_segments.push(PillSegment::new(
            format!("  {}", truncate(subj, budget)),
            theme.tree.name,
        ));
    }
    commit_segments.push(PillSegment::new(" ▾", theme.tree.previous));

    let commit_pill = rsx! {
        Pill {
            key: 3u32,
            segments: Rc::from(commit_segments),
            active: ctx.picking == Some(PickerTarget::Commit),
            on_click: toggle_target_callback(ctx.set_picking, PickerTarget::Commit),
        }
    };

    (vec![mode_pill, gap(2, 1), commit_pill], show_meta)
}

fn range_mode_parts(
    ctx: &Context,
    commits: &[Commit],
    available: u16,
    meta_width: u16,
    theme: &Theme,
) -> (Vec<Node>, bool) {
    let (left, right, is_merge_base) = match &ctx.revision_range {
        RevisionRange::Worktree => (
            format_head(commits),
            EndpointLabel {
                glyph: EndpointGlyph::Worktree,
                text: "Working tree".to_owned(),
            },
            false,
        ),
        RevisionRange::Staged(rev) => (
            format_rev(rev, commits),
            EndpointLabel {
                glyph: EndpointGlyph::Index,
                text: "Index".to_owned(),
            },
            false,
        ),
        RevisionRange::WorkingTree { from, base } => (
            format_rev(from, commits),
            EndpointLabel {
                glyph: EndpointGlyph::Worktree,
                text: "Working tree".to_owned(),
            },
            *base == RangeBase::MergeBase,
        ),
        RevisionRange::Range { from, to, base } => (
            format_rev(from, commits),
            format_rev(to, commits),
            *base == RangeBase::MergeBase,
        ),
        RevisionRange::Commit(_) => unreachable!("commit mode handled separately"),
    };

    let mode_width = Pill::width(["From"]);
    let mode_segments: Rc<[PillSegment]> = Rc::from([PillSegment::new("From", theme.tree.name)]);
    let set_range_for_mode = ctx.set_revision_range;
    let set_picking_for_mode = ctx.set_picking;
    let entered = enter_commit_mode(&ctx.revision_range, commits);
    let mode_pill = rsx! {
        Pill {
            key: 1u32,
            segments: mode_segments,
            active: false,
            on_click: Some(Rc::new(move || {
                if let Some(next) = entered.clone() {
                    if let Some(set_range) = set_range_for_mode {
                        set_range.set(next);
                    }
                    if let Some(set_picking) = set_picking_for_mode {
                        set_picking.set(Some(PickerTarget::Commit));
                    }
                }
            })),
        }
    };

    let from_cb = toggle_target_callback(ctx.set_picking, PickerTarget::From);
    let (left_pill, left_width) = endpoint_pill(
        3,
        &left,
        ctx.picking == Some(PickerTarget::From),
        theme,
        move || {
            if let Some(cb) = &from_cb {
                cb();
            }
        },
    );

    let toggled_base = toggle_range_base(&ctx.revision_range, commits);
    let set_range_for_base = ctx.set_revision_range;
    let (connector_segments, connector_width) = if is_merge_base {
        let icon = format!("{ICON_MERGE_BASE} ");
        let w = Pill::width([icon.as_str(), "merge-base"]);
        let segs: Rc<[PillSegment]> = Rc::from([
            PillSegment::new(icon, theme.change.gained),
            PillSegment::new("merge-base", theme.tree.name),
        ]);
        (segs, w)
    } else {
        let fg = if toggled_base.is_some() {
            theme.tree.name
        } else {
            theme.tree.count
        };
        let w = Pill::width(["to"]);
        let segs: Rc<[PillSegment]> = Rc::from([PillSegment::new("to", fg)]);
        (segs, w)
    };
    let connector_click = toggled_base.map(|next| {
        Rc::new(move || {
            if let Some(set_range) = set_range_for_base {
                set_range.set(next.clone());
            }
        }) as Rc<dyn Fn()>
    });
    let connector_pill = rsx! {
        Pill {
            key: 5u32,
            segments: connector_segments,
            active: false,
            on_click: connector_click,
        }
    };

    let to_cb = toggle_target_callback(ctx.set_picking, PickerTarget::To);
    let (right_pill, right_width) = endpoint_pill(
        7,
        &right,
        ctx.picking == Some(PickerTarget::To),
        theme,
        move || {
            if let Some(cb) = &to_cb {
                cb();
            }
        },
    );

    let swapped = swap_revision_range(&ctx.revision_range);
    let swap_width = Pill::width(["⇄ "]);
    let swap_fg = if swapped.is_some() {
        theme.tree.name
    } else {
        theme.tree.count
    };
    let set_range_for_swap = ctx.set_revision_range;
    let swap_click = swapped.map(|next| {
        Rc::new(move || {
            if let Some(set_range) = set_range_for_swap {
                set_range.set(next.clone());
            }
        }) as Rc<dyn Fn()>
    });

    // Leading 1 + mode + gap 1 + left + gap 1 + connector + gap 1 + right + trailing 1.
    let core_width = 1u16
        .saturating_add(mode_width)
        .saturating_add(1)
        .saturating_add(left_width)
        .saturating_add(1)
        .saturating_add(connector_width)
        .saturating_add(1)
        .saturating_add(right_width)
        .saturating_add(1);

    let show_swap =
        available == 0 || core_width.saturating_add(1).saturating_add(swap_width) <= available;
    let used_left = core_width.saturating_add(if show_swap {
        1u16.saturating_add(swap_width)
    } else {
        0
    });
    let show_meta = meta_width > 0
        && (available == 0 || used_left.saturating_add(2).saturating_add(meta_width) <= available);

    let swap_node = if show_swap {
        let swap_segments: Rc<[PillSegment]> = Rc::from([PillSegment::new("⇄ ", swap_fg)]);
        rsx! {
            Row {
                key: 8u32,
                layout: Layout {
                    basis: Basis::Length(1u16.saturating_add(swap_width)),
                    shrink: 0,
                    fill: Some(theme.normal),
                    ..Default::default()
                },
                ..,
                { gap(0, 1) }
                Pill {
                    key: 1u32,
                    segments: swap_segments,
                    active: false,
                    on_click: swap_click,
                }
            }
        }
    } else {
        Node::Empty
    };

    (
        vec![
            mode_pill,
            gap(2, 1),
            left_pill,
            gap(4, 1),
            connector_pill,
            gap(6, 1),
            right_pill,
            swap_node,
        ],
        show_meta,
    )
}

#[component]
pub fn RevisionHeader(scope: &mut Scope) -> Node {
    let ctx = use_context::<Ui>(scope);
    let theme = &ctx.theme;
    let (node_ref, size) = use_measure(scope);

    let commits = VcsService::use_resolved_commits(
        scope,
        ctx.vcs.as_ref(),
        ctx.watcher.as_ref(),
        range_revs(&ctx.revision_range),
    );
    let meta = HeaderMeta::from_context(ctx.repo_name.as_deref(), &commits);
    let meta_width = meta.total_width();

    let (left, show_meta) = match &ctx.revision_range {
        RevisionRange::Commit(rev) => {
            commit_mode_parts(&ctx, rev, &commits, size.width, meta_width, theme)
        }
        _ => range_mode_parts(&ctx, &commits, size.width, meta_width, theme),
    };

    header_row(node_ref, theme, left, meta.render(91, show_meta, theme))
}
