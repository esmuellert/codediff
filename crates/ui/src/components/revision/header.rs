//! One-line revision header for selecting mode, endpoints, merge-base, and swap.

use std::rc::Rc;

use loom::{
    Basis, Element, Gap, GapProps, Layout, Node, Row, RowProps, Scope, SetState, Text, TextProps,
    component, rsx, use_context, use_measure,
};
use ratatui::style::Color;

use super::PickerTarget;
use super::format::capsule::{ICON_BRANCH, RevBadge, current_branch};
use super::format::text::{cell_width, display_rev, short_hash, truncate};
use crate::components::context::{Context, Ui};
use crate::components::pill::{Pill, PillProps, PillSegment};
use crate::services::VcsService;
use crate::theme::Theme;
use crate::{Commit, RevisionRange, find_commit};

fn pill(
    key: u32,
    parts: &[(&str, Color)],
    active: bool,
    on_click: Option<Rc<dyn Fn()>>,
) -> (Node, u16) {
    let segs: Rc<[PillSegment]> = parts
        .iter()
        .map(|&(t, fg)| PillSegment::new(t, fg))
        .collect();
    let width = Pill::width(segs.iter().map(|s| s.text.as_ref()));
    let props = PillProps {
        segments: segs,
        active,
        on_click,
    };
    (<Pill as Element>::build(props, Some(key.into())), width)
}

fn slot(key: u32, badge: RevBadge, ctx: &Context, target: PickerTarget) -> (Node, u16) {
    let parts = [
        (badge.icon, badge.color),
        (badge.text.as_str(), ctx.theme.tree.name),
        (" ▾", ctx.theme.tree.previous),
    ];
    let set = ctx.set_picking;
    let click: Option<Rc<dyn Fn()>> = Some(Rc::new(move || {
        if let Some(set) = set {
            set.update(|cur| *cur = (*cur != Some(target)).then_some(target));
        }
    }));
    pill(key, &parts, ctx.picking == Some(target), click)
}

fn apply(
    set_r: Option<SetState<RevisionRange>>,
    set_p: Option<SetState<Option<PickerTarget>>>,
    range: Option<RevisionRange>,
    pick: Option<PickerTarget>,
) -> Option<Rc<dyn Fn()>> {
    range.map(|next| {
        Rc::new(move || {
            if let Some(set) = set_r {
                set.set(next.clone());
            }
            if let Some(set) = set_p {
                set.set(pick);
            }
        }) as Rc<dyn Fn()>
    })
}

fn meta_items(
    repo_name: Option<&str>,
    commits: &[Commit],
    theme: &Theme,
) -> (Vec<(String, Color)>, u16) {
    let repo = repo_name.filter(|n| !n.is_empty()).map(str::to_owned);
    let branch = current_branch(commits).map(|b| {
        format!(
            "{}{ICON_BRANCH} {b}",
            if repo.is_some() { "  " } else { "" }
        )
    });
    let mut out = Vec::new();
    let mut width = 0u16;
    for (text, fg) in [(repo, theme.tree.previous), (branch, theme.tree.directory)] {
        if let Some(text) = text {
            width += cell_width(&text);
            out.push((text, fg));
        }
    }
    (out, width)
}

fn fit_commit_badge(
    rev: &str,
    commits: &[Commit],
    avail: u16,
    mode_w: u16,
    meta_w: u16,
) -> (String, Option<String>, bool) {
    let commit = find_commit(rev, commits);
    let hash = commit
        .map_or_else(|| display_rev(rev), |c| short_hash(c.hash.as_str()))
        .to_owned();
    let fixed_w = 1 + mode_w + 1 + Pill::width([concat!("\u{f417}", " "), &hash, " ▾"]) + 1;
    let fit = |res: u16| (avail >= fixed_w + res + 12).then(|| avail - fixed_w - res - 2);
    let (show_meta, budget) = if avail == 0 {
        (meta_w > 0, Some(60))
    } else if meta_w > 0 && avail >= fixed_w + 2 + meta_w {
        (true, fit(2 + meta_w))
    } else {
        (false, fit(0))
    };
    let subject = commit
        .map(|c| c.subject.as_str())
        .filter(|s| !s.is_empty())
        .zip(budget)
        .map(|(s, b)| format!("  {}", truncate(s, b)));
    (hash, subject, show_meta)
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
        ctx.revision_range.revs(),
    );
    let (meta, meta_w) = meta_items(ctx.repo_name.as_deref(), &commits, theme);
    let (set_r, set_p) = (ctx.set_revision_range, ctx.set_picking);

    let (pills, show_meta) = if let RevisionRange::Commit(rev) = &ctx.revision_range {
        let icon = concat!("\u{f417}", " ");
        let expanded = Some(RevisionRange::expand_commit(rev, &commits));
        let (mode, mode_w) = pill(
            1,
            &[(icon, theme.change.modified), ("Commit", theme.tree.name)],
            false,
            apply(set_r, set_p, expanded, None),
        );
        let (hash, subj, show_meta) = fit_commit_badge(rev, &commits, size.width, mode_w, meta_w);
        let mut parts = vec![
            (icon, theme.tree.previous),
            (hash.as_str(), theme.change.modified),
        ];
        if let Some(subj) = subj.as_deref() {
            parts.push((subj, theme.tree.name));
        }
        parts.push((" ▾", theme.tree.previous));
        let pick: Option<Rc<dyn Fn()>> = Some(Rc::new(move || {
            if let Some(set) = set_p {
                set.update(|cur| {
                    *cur = (*cur != Some(PickerTarget::Commit)).then_some(PickerTarget::Commit)
                });
            }
        }));
        let (commit_pill, _) = pill(3, &parts, ctx.picking == Some(PickerTarget::Commit), pick);
        (vec![mode, commit_pill], show_meta)
    } else {
        let (left, right, is_mb) = RevBadge::range_pair(&ctx.revision_range, &commits, theme);
        let (toggled, swapped) = (
            ctx.revision_range.toggle_base(&commits),
            ctx.revision_range.swap(),
        );
        let conn = if is_mb {
            vec![
                ("\u{e725} ", theme.change.gained),
                ("merge-base", theme.tree.name),
            ]
        } else {
            vec![(
                "to",
                if toggled.is_some() {
                    theme.tree.name
                } else {
                    theme.tree.count
                },
            )]
        };
        let swap_fg = if swapped.is_some() {
            theme.tree.name
        } else {
            theme.tree.count
        };
        let [(m, mw), (l, lw), (c, cw), (r, rw), (s, sw)] = [
            pill(
                1,
                &[("From", theme.tree.name)],
                false,
                apply(
                    set_r,
                    set_p,
                    ctx.revision_range.to_commit(&commits),
                    Some(PickerTarget::Commit),
                ),
            ),
            slot(3, left, &ctx, PickerTarget::From),
            pill(5, &conn, false, apply(set_r, None, toggled, None)),
            slot(7, right, &ctx, PickerTarget::To),
            pill(
                9,
                &[("\u{ebcb} ", swap_fg)],
                false,
                apply(set_r, None, swapped, None),
            ),
        ];
        let core_w = 1 + mw + 1 + lw + 1 + cw + 1 + rw + 1;
        let show_swap = size.width == 0 || core_w + 1 + sw <= size.width;
        let show_meta = meta_w > 0
            && (size.width == 0
                || core_w + if show_swap { 1 + sw } else { 0 } + 2 + meta_w <= size.width);
        let mut pills = vec![m, l, c, r];
        if show_swap {
            pills.push(s);
        }
        (pills, show_meta)
    };

    let gap = |key: u32, w: u16, grow: u16| -> Node {
        let layout = Layout {
            basis: if grow > 0 {
                Basis::Auto
            } else {
                Basis::Length(w)
            },
            grow,
            shrink: grow,
            ..Default::default()
        };
        <Gap as Element>::build(
            GapProps {
                layout,
                ..Default::default()
            },
            Some(key.into()),
        )
    };
    let mut children = Vec::with_capacity(pills.len() * 2 + meta.len() + 2);
    for (i, item) in pills.into_iter().enumerate() {
        children.push(gap(200 + i as u32, 1, 0));
        children.push(item);
    }
    children.push(gap(90, 0, 1));
    if show_meta {
        for (i, (text, fg)) in meta.into_iter().enumerate() {
            let layout = Layout {
                basis: Basis::Length(cell_width(&text)),
                shrink: 0,
                ..Default::default()
            };
            let props = TextProps {
                text: Rc::from(text),
                style: theme.normal.fg(fg),
                layout,
                ..Default::default()
            };
            children.push(<Text as Element>::build(
                props,
                Some((91 + i as u32).into()),
            ));
        }
    }
    children.push(gap(93, 1, 0));

    let layout = Layout {
        basis: Basis::Length(1),
        shrink: 0,
        clip: true,
        fill: Some(theme.normal),
        ..Default::default()
    };
    rsx! {
        Row {
            node_ref: Some(node_ref),
            layout,
            ..,
            { children }
        }
    }
}
