//! One-line revision header for selecting mode, endpoints, merge-base, and swap.

use std::rc::Rc;

use crate::{RangeBase, RevisionRange};
use loom::{
    Basis, Gap, GapProps, Layout, Node, Row, RowProps, Scope, Text, TextProps, component, rsx,
    use_context, use_measure,
};
use ratatui::style::Color;

use super::{
    PickerTarget, enter_commit_mode, expand_commit_to_range, find_commit, head_commit, range_revs,
    swap_revision_range, toggle_range_base,
};
use crate::Commit;
use crate::components::context::Ui;
use crate::components::pill::{Pill, PillProps, PillSegment};
use crate::services::VcsService;
use crate::theme::Theme;

const ICON_BRANCH: &str = "\u{f418}";
const ICON_TAG: &str = "\u{f412}";
const ICON_COMMIT: &str = "\u{f417}";
const ICON_WORKTREE: &str = "\u{e5fe}";
const ICON_INDEX: &str = "\u{f046}";
const ICON_MERGE_BASE: &str = "\u{e725}";
const DEFAULT_SUBJECT_BUDGET: u16 = 60;
const MIN_SUBJECT_CELLS: u16 = 10;

#[derive(Clone, Copy)]
enum EndpointGlyph {
    Branch,
    Tag,
    Commit,
    Worktree,
    Index,
}

impl EndpointGlyph {
    fn glyph(self) -> &'static str {
        match self {
            Self::Branch => ICON_BRANCH,
            Self::Tag => ICON_TAG,
            Self::Commit => ICON_COMMIT,
            Self::Worktree => ICON_WORKTREE,
            Self::Index => ICON_INDEX,
        }
    }

    fn colour(self, theme: &Theme) -> Color {
        match self {
            Self::Branch => theme.tree.directory,
            Self::Tag | Self::Worktree => theme.change.modified,
            Self::Commit | Self::Index => theme.tree.previous,
        }
    }
}

struct EndpointLabel {
    glyph: EndpointGlyph,
    text: String,
}

fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

fn truncate_cells(text: &str, max_cells: u16) -> String {
    if cell_width(text) <= max_cells {
        return text.to_owned();
    }
    if max_cells <= 1 {
        return "…".chars().take(usize::from(max_cells)).collect();
    }
    let limit = max_cells - 1;
    let mut out = String::new();
    let mut used = 0u16;
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        let w = cell_width(ch.encode_utf8(&mut buf));
        if used.saturating_add(w) > limit {
            break;
        }
        out.push(ch);
        used = used.saturating_add(w);
    }
    out.push('…');
    out
}

fn format_commit(commit: &Commit) -> EndpointLabel {
    if let Some(branch) = commit.branches.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Branch,
            text: branch.clone(),
        };
    }
    if let Some(tag) = commit.tags.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Tag,
            text: tag.clone(),
        };
    }
    if let Some(remote) = commit.remotes.first() {
        return EndpointLabel {
            glyph: EndpointGlyph::Branch,
            text: remote.clone(),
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

fn meta_part(
    key: u32,
    show: bool,
    repo: Option<String>,
    repo_width: u16,
    branch_text: Option<String>,
    branch_width: u16,
    theme: &Theme,
) -> Node {
    if !show {
        return Node::Empty;
    }
    let repo_node = match repo {
        Some(repo_name) => rsx! {
            Text {
                key: 0u32,
                text: Rc::from(repo_name),
                style: theme.normal.fg(theme.tree.previous),
                layout: Layout {
                    basis: Basis::Length(repo_width),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
        },
        None => Node::Empty,
    };
    let branch_node = match branch_text {
        Some(branch_label) => rsx! {
            Text {
                key: 1u32,
                text: Rc::from(branch_label),
                style: theme.normal.fg(theme.tree.directory),
                layout: Layout {
                    basis: Basis::Length(branch_width),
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
                basis: Basis::Length(repo_width.saturating_add(branch_width)),
                shrink: 0,
                ..Default::default()
            },
            ..,
            { repo_node }
            { branch_node }
        }
    }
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
    let commits = &commits;

    let repo = ctx
        .repo_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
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
    let meta_width = repo_width.saturating_add(branch_width);
    let available = size.width;

    if let RevisionRange::Commit(rev) = &ctx.revision_range {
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
                    rev.clone()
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
                format!("  {}", truncate_cells(subj, budget)),
                theme.tree.name,
            ));
        }
        commit_segments.push(PillSegment::new(" ▾", theme.tree.previous));

        let set_picking_commit = ctx.set_picking;
        let commit_pill = rsx! {
            Pill {
                key: 3u32,
                segments: Rc::from(commit_segments),
                active: ctx.picking == Some(PickerTarget::Commit),
                    on_click: Some(Rc::new(move || {
                    if let Some(set_picking) = set_picking_commit {
                        set_picking.update(|target| {
                            *target = (*target != Some(PickerTarget::Commit))
                                .then_some(PickerTarget::Commit);
                        });
                    }
                })),
            }
        };

        let meta = meta_part(
            5,
            show_meta,
            repo,
            repo_width,
            branch_text,
            branch_width,
            theme,
        );

        return rsx! {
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
                { gap(0, 1) }
                { mode_pill }
                { gap(2, 1) }
                { commit_pill }
                Gap {
                    key: 4u32,
                    layout: Layout {
                        grow: 1,
                        shrink: 1,
                        ..Default::default()
                    },
                    ..
                }
                { meta }
                { gap(6, 1) }
            }
        };
    }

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
        RevisionRange::Commit(_) => unreachable!("handled above"),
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

    let set_picking_from = ctx.set_picking;
    let (left_pill, left_width) = endpoint_pill(
        3,
        &left,
        ctx.picking == Some(PickerTarget::From),
        theme,
        move || {
            if let Some(set_picking) = set_picking_from {
                set_picking.update(|target| {
                    *target = (*target != Some(PickerTarget::From)).then_some(PickerTarget::From);
                });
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

    let set_picking_to = ctx.set_picking;
    let (right_pill, right_width) = endpoint_pill(
        7,
        &right,
        ctx.picking == Some(PickerTarget::To),
        theme,
        move || {
            if let Some(set_picking) = set_picking_to {
                set_picking.update(|target| {
                    *target = (*target != Some(PickerTarget::To)).then_some(PickerTarget::To);
                });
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

    let meta = meta_part(
        10,
        show_meta,
        repo,
        repo_width,
        branch_text,
        branch_width,
        theme,
    );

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
            { gap(0, 1) }
            { mode_pill }
            { gap(2, 1) }
            { left_pill }
            { gap(4, 1) }
            { connector_pill }
            { gap(6, 1) }
            { right_pill }
            { swap_node }
            Gap {
                key: 9u32,
                layout: Layout {
                    grow: 1,
                    shrink: 1,
                    ..Default::default()
                },
                ..
            }
            { meta }
            { gap(11, 1) }
        }
    }
}
