//! Pinned `Working tree` entry and lazy summary hook for [`super::super::RevisionPicker`].

use std::rc::Rc;

use std::collections::HashSet;

use loom::{
    Basis, Gap, GapProps, Layout, Node as LoomNode, Row, RowProps, Scope, Text, TextProps,
    component, rsx, use_context, use_memo,
};

use crate::components::context::Ui;
use crate::services::{VcsService, WatcherService};

const LABEL: &str = "Working tree";
const MARKER_WIDTH: u16 = 2;

#[component]
pub(in crate::components::revision::picker) fn WorktreeEntry(
    scope: &mut Scope,
    summary: Rc<str>,
    filtering: bool,
    selected: bool,
) -> LoomNode {
    let ctx = use_context::<Ui>(scope);
    let theme = &ctx.theme;
    let selected = *selected;
    let filtering = *filtering;
    let base = if selected {
        theme.normal.patch(theme.cursor_line)
    } else {
        theme.normal
    };

    let mut children = Vec::with_capacity(5);
    children.push(rsx! {
        Gap {
            key: 0u32,
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                ..Default::default()
            },
            ..
        }
    });

    if !filtering {
        let marker = if ctx.branch_drawing {
            "\u{f5ee} "
        } else {
            "◌ "
        };
        children.push(rsx! {
            Text {
                key: 1u32,
                text: Rc::from(marker),
                style: base.fg(theme.change.untracked),
                layout: Layout {
                    basis: Basis::Length(MARKER_WIDTH),
                    shrink: 0,
                    clip: true,
                    ..Default::default()
                },
                ..
            }
        });
    }

    children.push(rsx! {
        Text {
            key: 2u32,
            text: Rc::from(LABEL),
            style: base.fg(theme.tree.name),
            layout: Layout {
                basis: Basis::Length(LABEL.len() as u16),
                shrink: 0,
                clip: true,
                ..Default::default()
            },
            ..
        }
    });

    if !summary.is_empty() {
        children.push(rsx! {
            Gap {
                key: 3u32,
                layout: Layout {
                    basis: Basis::Length(2),
                    shrink: 0,
                    ..Default::default()
                },
                ..
            }
        });
        children.push(rsx! {
            Text {
                key: 4u32,
                text: Rc::clone(summary),
                style: base.fg(theme.tree.previous),
                layout: Layout {
                    grow: 1,
                    shrink: 1,
                    clip: true,
                    ..Default::default()
                },
                ..
            }
        });
    }

    rsx! {
        Row {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                clip: true,
                fill: Some(base),
                ..Default::default()
            },
            ..,
            { children }
        }
    }
}

fn format_worktree_summary(count: usize) -> String {
    match count {
        0 => "clean".to_owned(),
        1 => "changed · 1 file".to_owned(),
        n => format!("changed · {n} files"),
    }
}

pub(in crate::components::revision::picker) fn use_worktree_summary(
    scope: &mut Scope,
    enabled: bool,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
) -> Option<Rc<str>> {
    let files = VcsService::use_worktree_files(scope, vcs, watcher, enabled);
    let summary = use_memo(scope, files.clone(), move || {
        let listed = files.as_ref()?;
        let unique: HashSet<&str> = listed.iter().map(|file| file.path().as_str()).collect();
        Some(Rc::<str>::from(format_worktree_summary(unique.len())))
    });
    enabled.then(|| summary.as_ref().clone()).flatten()
}
