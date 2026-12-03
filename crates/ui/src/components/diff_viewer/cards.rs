//! A vertically scrollable collection of compact diff cards.
//!
//! Cards are appended in file order as their diffs arrive. The line after
//! the last card asks for the next file when it comes into view.

use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::ViewerMode;
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, Scroll, ScrollOffset,
    ScrollProps, Text, TextProps, component, rsx, use_context, use_effect, use_measure, use_scroll,
};

use super::card::{DiffCard, DiffCardProps, card_height};
use super::use_syntax_colours;
use crate::components::context::Ui;
use crate::keybindings::Action;

#[component]
fn HighlightedDiffCard(
    scope: &mut Scope,
    content: Arc<DiffContent>,
    viewer_mode: ViewerMode,
    wrap: bool,
    height: u16,
    auto_focus: bool,
) -> Node {
    let syntax = use_context::<Ui>(scope).syntax;
    let colours = use_syntax_colours(scope, syntax.as_ref(), Some(content));
    rsx! {
        DiffCard {
            content: Arc::clone(content),
            colours,
            viewer_mode: *viewer_mode,
            wrap: *wrap,
            height: Some(*height),
            auto_focus: *auto_focus,
        }
    }
}

#[component]
pub fn DiffCards(
    scope: &mut Scope,
    files: Rc<Vec<Result<Arc<DiffContent>, String>>>,
    more_files: bool,
    open_next: Rc<dyn Fn()>,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> Node {
    let ctx = use_context::<Ui>(scope);
    let theme = *ctx.theme;
    let viewer_mode = *viewer_mode;
    let wrap = *wrap;
    let (node_ref, size) = use_measure(scope);
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let card_width = size.width.saturating_sub(2);
    let line = |key: usize, text: String| {
        rsx! {
            Text {
                key,
                text: text.into(),
                layout: Layout { basis: Basis::Length(1), shrink: 0, ..Default::default() },
                style: theme.normal,
                ..
            }
        }
    };

    let mut cards = Vec::new();
    let mut heights = Vec::new();
    let mut has_focusable_card = false;
    for (index, item) in files.iter().enumerate() {
        match item {
            Ok(content) => {
                let first_card = !has_focusable_card;
                has_focusable_card = true;
                let height = card_height(content, card_width, viewer_mode, wrap);
                heights.push(height);
                cards.push(rsx! {
                    HighlightedDiffCard {
                        key: index,
                        content: Arc::clone(content),
                        viewer_mode,
                        wrap,
                        height,
                        auto_focus: first_card,
                    }
                });
            }
            Err(error) => {
                heights.push(1);
                cards.push(line(index, error.clone()));
            }
        }
    }

    let shown = cards.len();
    let mut content_height: u32 = heights.iter().map(|height| u32::from(*height)).sum();
    let has_end_line = *more_files;
    let end_line_visible = if has_end_line {
        let end_line = content_height;
        content_height = end_line + 1;
        cards.push(line(usize::MAX, "Loading directory diffs…".to_owned()));
        size.height > 0 && end_line < view.clamped_offset().y + u32::from(size.height)
    } else {
        false
    };
    let open_next = Rc::clone(open_next);
    use_effect(scope, (end_line_visible, shown), move || {
        if end_line_visible {
            open_next();
        }
    });

    let keybindings = ctx.keybindings;
    let listeners = Listeners::new().on_key(move |key| {
        if key == loom::crokey::key!(esc)
            && node_ref
                .current()
                .as_ref()
                .is_some_and(|outer| !outer.has_focus())
        {
            if let Some(outer) = node_ref.current().as_ref() {
                outer.focus();
            }
            Bubble::Stop
        } else if keybindings.matches(Action::MoveDown, key) {
            scroll.scroll_y_by(1);
            Bubble::Stop
        } else if keybindings.matches(Action::MoveUp, key) {
            scroll.scroll_y_by(-1);
            Bubble::Stop
        } else if keybindings.matches(Action::Start, key) {
            scroll.scroll_to_start();
            Bubble::Stop
        } else if keybindings.matches(Action::End, key) {
            scroll.scroll_to_end();
            Bubble::Stop
        } else if keybindings.matches(Action::FocusNext, key) {
            loom::focus_next();
            Bubble::Stop
        } else if keybindings.matches(Action::FocusPrevious, key) {
            loom::focus_previous();
            Bubble::Stop
        } else {
            Bubble::Continue
        }
    });

    rsx! {
        Column {
            ref: Some(node_ref),
            focusable: true,
            auto_focus: false,
            listeners,
            layout: Layout { grow: 1, fill: Some(theme.normal), ..Default::default() },
            ..,
            Scroll {
                view: view.axes(false, true),
                handle: Some(scroll),
                horizontal: false,
                vertical: true,
                wheel_step: 3,
                content_height: Some(content_height),
                content_area_width: Some(u32::from(size.width)),
                layout: Layout { grow: 1, fill: Some(theme.normal), ..Default::default() },
                ..,
                Column {
                    layout: Layout { gap: 0, fill: Some(theme.normal), ..Default::default() },
                    ..,
                    { cards }
                }
            }
        }
    }
}
