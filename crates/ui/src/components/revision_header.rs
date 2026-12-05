//! One-line revision header for selecting left/right endpoints and swapping them.

use std::rc::Rc;

use crate::RevisionRange;
use loom::{
    Basis, Gap, GapProps, Layout, Node, Row, RowProps, Scope, Text, TextProps, component, rsx,
    use_context, use_measure,
};
use ratatui::style::Color;

use super::commit_format::text::{cell_width, extract_pr_and_subject};
use super::context::Ui;
use super::pill::{Pill, PillProps, PillSegment};
use super::revisions::{RevisionSide, find_commit, head_commit, range_revs, swap_revision_range};
use crate::Commit;
use crate::services::VcsService;
use crate::theme::Theme;

const ICON_BRANCH: &str = "\u{f418}";
const ICON_TAG: &str = "\u{f412}";
const ICON_PR: &str = "\u{f407}";
const ICON_COMMIT: &str = "\u{f417}";
const ICON_WORKTREE: &str = "\u{e5fe}";
const ICON_INDEX: &str = "\u{f046}";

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

fn swap_part(show: bool, width: u16, theme: &Theme, on_swap: impl Fn() + 'static) -> Node {
    if !show {
        return Node::Empty;
    }
    let total_width = 1u16.saturating_add(width);
    let segments: Rc<[PillSegment]> = Rc::from([PillSegment::new("⇄ ", theme.tree.name)]);
    rsx! {
        Row {
            key: 4u32,
            layout: Layout {
                basis: Basis::Length(total_width),
                shrink: 0,
                fill: Some(theme.normal),
                ..Default::default()
            },
            ..,
            Gap {
                key: 0u32,
                layout: Layout {
                    basis: Basis::Length(1),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
            Pill {
                key: 1u32,
                segments,
                active: false,
                on_click: Some(Rc::new(on_swap)),
        }
        }
    }
}

fn meta_part(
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
            key: 6u32,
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
    let (left, right, merge_base, can_swap) = match &ctx.revision_range {
        RevisionRange::Worktree => (
            format_head(commits),
            EndpointLabel {
                glyph: EndpointGlyph::Worktree,
                text: "Working tree".to_owned(),
            },
            false,
            false,
        ),
        RevisionRange::Staged(rev) => (
            format_rev(rev, commits),
            EndpointLabel {
                glyph: EndpointGlyph::Index,
                text: "Index".to_owned(),
            },
            false,
            false,
        ),
        RevisionRange::Against(rev) => (
            format_rev(rev, commits),
            EndpointLabel {
                glyph: EndpointGlyph::Worktree,
                text: "Working tree".to_owned(),
            },
            false,
            false,
        ),
        RevisionRange::Between(from, to) => (
            format_rev(from, commits),
            format_rev(to, commits),
            false,
            true,
        ),
        RevisionRange::MergeBase(base, head) => (
            format_rev(base, commits),
            format_rev(head, commits),
            true,
            true,
        ),
    };

    let from_text = " From ";
    let from_width = cell_width(from_text);
    let connector_text = if merge_base { " ... " } else { "  to  " };
    let connector_width = cell_width(connector_text);

    let set_picking_left = ctx.set_picking;
    let (left_pill, left_width) = endpoint_pill(
        1,
        &left,
        ctx.picking == Some(RevisionSide::Left),
        theme,
        move || {
            if let Some(set_picking) = set_picking_left {
                set_picking.update(|side| {
                    *side = (*side != Some(RevisionSide::Left)).then_some(RevisionSide::Left);
                });
            }
        },
    );

    let set_picking_right = ctx.set_picking;
    let (right_pill, right_width) = endpoint_pill(
        3,
        &right,
        ctx.picking == Some(RevisionSide::Right),
        theme,
        move || {
            if let Some(set_picking) = set_picking_right {
                set_picking.update(|side| {
                    *side = (*side != Some(RevisionSide::Right)).then_some(RevisionSide::Right);
                });
            }
        },
    );

    let swap_width = Pill::width(["⇄ "]);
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

    let core_width = from_width
        .saturating_add(left_width)
        .saturating_add(connector_width)
        .saturating_add(right_width)
        .saturating_add(1);

    let available = size.width;
    let show_swap = can_swap
        && (available == 0 || core_width.saturating_add(1).saturating_add(swap_width) <= available);
    let used_left = core_width.saturating_add(if show_swap {
        1u16.saturating_add(swap_width)
    } else {
        0
    });
    let show_meta = meta_width > 0
        && (available == 0 || used_left.saturating_add(2).saturating_add(meta_width) <= available);

    let set_range_for_swap = ctx.set_revision_range;
    let range_for_swap = ctx.revision_range.clone();
    let swap = swap_part(show_swap, swap_width, theme, move || {
        if let Some(swapped) = swap_revision_range(&range_for_swap)
            && let Some(set_range) = set_range_for_swap
        {
            set_range.set(swapped);
        }
    });
    let meta = meta_part(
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
            Text {
                key: 0u32,
                text: Rc::from(from_text),
                style: theme.normal.fg(theme.tree.previous),
                layout: Layout {
                    basis: Basis::Length(from_width),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
            { left_pill }
            Text {
                key: 2u32,
                text: Rc::from(connector_text),
                style: theme.normal.fg(theme.tree.previous),
                layout: Layout {
                    basis: Basis::Length(connector_width),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
            { right_pill }
            { swap }
            Gap {
                key: 5u32,
                layout: Layout {
                    grow: 1,
                    shrink: 1,
                    ..Default::default()
                },
                ..
            }
            { meta }
            Gap {
                key: 7u32,
                layout: Layout {
                    basis: Basis::Length(1),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
        }
    }
}
