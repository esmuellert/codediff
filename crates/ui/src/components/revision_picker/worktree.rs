//! Pinned `Working tree` entry for [`super::RevisionPicker`].

use std::rc::Rc;

use loom::{
    Basis, Gap, GapProps, Layout, Node as LoomNode, Row, RowProps, Scope, Text, TextProps,
    component, rsx, use_context,
};

use crate::components::context::Ui;

const LABEL: &str = "Working tree";
const MARKER_WIDTH: u16 = 2;

#[component]
pub(super) fn WorktreeEntry(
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
