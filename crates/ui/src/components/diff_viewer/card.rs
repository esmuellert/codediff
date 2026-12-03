//! A compact, horizontally scrollable diff card with a sticky file header.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::ViewerMode;
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Row, RowProps, Scope, Text,
    TextProps, component, rsx, use_context, use_measure, use_memo, use_scroll,
};

use super::container::{DiffGeometry, DiffVisibleRange, diff_geometry};
use super::inline::{Inline, InlineProps, inline_geometry};
use super::side_by_side::{SideBySide, SideBySideProps, side_by_side_geometry};
use super::single_file::{SingleFile, SingleFileProps, single_file_geometry};
use crate::components::border::{Border, BorderProps};
use crate::components::context::Ui;
use crate::keybindings::Action;
use crate::services::SyntaxService;

pub(super) fn card_height(
    content: &DiffContent,
    width: u16,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> u16 {
    let terminal_line_count = match content {
        DiffContent::Diff(diff) => match viewer_mode {
            ViewerMode::Inline => {
                inline_geometry(&diff.alignment, width, wrap, true).terminal_line_count
            }
            ViewerMode::SideBySide => {
                side_by_side_geometry(&diff.alignment, width, wrap, true).terminal_line_count
            }
            ViewerMode::Single => unreachable!("a diff has no single-file layout"),
        },
        DiffContent::SingleFile(single) => {
            single_file_geometry(single, width, wrap).terminal_line_count
        }
    };
    terminal_line_count
        .saturating_add(3)
        .min(u32::from(u16::MAX)) as u16
}

fn horizontal_listeners(scope: &mut Scope, scroll: loom::ScrollHandle) -> Listeners {
    let keybindings = use_context::<Ui>(scope).keybindings;
    Listeners::new()
        .on_key(move |key| match key {
            key if keybindings.matches(Action::MoveLeft, key) => {
                scroll.scroll_x_by(-1);
                Bubble::Stop
            }
            key if keybindings.matches(Action::MoveRight, key) => {
                scroll.scroll_x_by(1);
                Bubble::Stop
            }
            key if keybindings.matches(Action::Start, key) => {
                scroll.scroll_x_to_start();
                Bubble::Stop
            }
            key if keybindings.matches(Action::End, key) => {
                scroll.scroll_x_to_end();
                Bubble::Stop
            }
            key if keybindings.matches(Action::FocusNext, key) => {
                loom::focus_next();
                Bubble::Stop
            }
            key if keybindings.matches(Action::FocusPrevious, key) => {
                loom::focus_previous();
                Bubble::Stop
            }
            _ => Bubble::Continue,
        })
        .on_wheel(move |wheel| {
            if wheel.horizontal == 0 {
                Bubble::Continue
            } else {
                scroll.scroll_x_by(wheel.horizontal.saturating_mul(3));
                Bubble::Stop
            }
        })
}

#[component]
pub fn DiffCard(
    scope: &mut Scope,
    content: Arc<DiffContent>,
    viewer_mode: ViewerMode,
    wrap: bool,
    height: Option<u16>,
    auto_focus: bool,
) -> Node {
    let ctx = use_context::<Ui>(scope);
    let theme = *ctx.theme;
    let colours =
        SyntaxService::use_spans(scope, ctx.syntax.as_ref(), ctx.diff.as_ref(), Some(content));
    let viewer_mode = *viewer_mode;
    let wrap = *wrap;
    let (node_ref, size) = use_measure(scope);
    let content_id = Arc::as_ptr(content) as usize;
    let content_for_geometry = Arc::clone(content);
    let geometry = use_memo(
        scope,
        (content_id, viewer_mode, wrap, size.width),
        move || {
            diff_geometry(
                Some(content_for_geometry.as_ref()),
                size.width,
                viewer_mode,
                wrap,
                true,
            )
        },
    );

    let (scroll_view, scroll_handle) = use_scroll(scope, loom::ScrollOffset::default);
    let listeners = horizontal_listeners(scope, scroll_handle);
    let terminal_line_count = geometry.terminal_line_count() as usize;
    let visible_terminal_line_count = usize::from(size.height.saturating_sub(1));
    let visible_range = DiffVisibleRange {
        visible_terminal_lines: Range {
            start: 0,
            end: terminal_line_count.min(visible_terminal_line_count),
        },
        horizontal_view: scroll_view.axes(true, false),
        write_horizontal_metrics: true,
    };
    let view_node = match geometry.as_ref() {
        DiffGeometry::Inline(geometry) => rsx! {
            Inline {
                key: content_id,
                content: Arc::clone(content),
                colours: Rc::clone(&colours),
                geometry: Rc::clone(geometry),
                viewport: visible_range,
                auto_focus: *auto_focus,
            }
        },
        DiffGeometry::SideBySide(geometry) => rsx! {
            SideBySide {
                key: content_id,
                content: Arc::clone(content),
                colours: Rc::clone(&colours),
                geometry: Rc::clone(geometry),
                viewport: visible_range,
                auto_focus: *auto_focus,
            }
        },
        DiffGeometry::SingleFile(geometry) => rsx! {
            SingleFile {
                key: content_id,
                content: Arc::clone(content),
                colours: Rc::clone(&colours),
                geometry: Rc::clone(geometry),
                viewport: visible_range,
                auto_focus: *auto_focus,
            }
        },
        DiffGeometry::Empty => unreachable!("a diff card always has content"),
    };

    let file = content.file();
    let change = file.get_change_type();
    let path = file.path().as_str().to_owned();
    let status = crate::components::explorer::letter(change);
    let status_width = (status.chars().count() + 2) as u16;
    let stats = file.get_stats().filter(|stats| !stats.is_empty());
    let border_layout = match height {
        Some(height) => Layout {
            basis: Basis::Length(height.saturating_sub(4)),
            max_height: Some(*height),
            grow: 0,
            shrink: 0,
            sticky: true,
            ..Default::default()
        },
        None => Layout {
            grow: 1,
            sticky: true,
            ..Default::default()
        },
    };

    let mut header = vec![
        rsx! {
            Text {
                layout: Layout { basis: Basis::Length(status_width), shrink: 0, ..Default::default() },
                text: format!(" {status} ").into(),
                style: theme.normal.fg(theme.change.of(change)),
                ..
            }
        },
        rsx! {
            Text {
                layout: Layout { grow: 1, shrink: 1, clip: true, ..Default::default() },
                text: path.into(),
                style: theme.normal.fg(theme.tree.name),
                ..
            }
        },
    ];
    if let Some(stats) = stats {
        if stats.added > 0 {
            header.push(rsx! {
                Text {
                    layout: Layout { shrink: 0, ..Default::default() },
                    text: format!(" +{} ", stats.added).into(),
                    style: theme.normal.fg(theme.change.gained),
                    ..
                }
            });
        }
        if stats.removed > 0 {
            let prefix = if stats.added > 0 { "" } else { " " };
            header.push(rsx! {
                Text {
                    layout: Layout { shrink: 0, ..Default::default() },
                    text: format!("{prefix}-{} ", stats.removed).into(),
                    style: theme.normal.fg(theme.change.lost),
                    ..
                }
            });
        }
    }

    rsx! {
        Border {
            layout: border_layout,
            Column {
                ref: Some(node_ref),
                listeners,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                Row {
                    layout: Layout {
                        basis: Basis::Length(1),
                        shrink: 0,
                        sticky: true,
                        fill: Some(theme.normal),
                        ..Default::default()
                    },
                    ..,
                    { header }
                }
                { view_node }
            }
        }
    }
}
