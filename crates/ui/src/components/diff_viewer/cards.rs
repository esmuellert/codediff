//! A vertically scrollable collection of compact diff cards.
//!
//! Cards are appended in file order as their diffs arrive. The line after
//! the last card asks for the next file when it comes into view.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use diff::DiffContent;
use file_types::ViewerMode;
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, Scroll, ScrollOffset,
    ScrollProps, Text, TextProps, component, rsx, use_context, use_effect, use_measure, use_ref,
    use_scroll,
};
use syntax::Span;

use super::card::{DiffCard, DiffCardProps, card_height};
use crate::components::context::Ui;
use crate::keybindings::Action;
use crate::services::Resource;

type CachedSpans = (usize, Arc<Mutex<[Vec<Vec<Span>>; 2]>>);

#[component]
pub fn DiffCards(
    scope: &mut Scope,
    files: Rc<Vec<Resource<Arc<DiffContent>>>>,
    more_files: bool,
    open_next: Rc<dyn Fn()>,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> Node {
    let ctx = use_context::<Ui>(scope);
    let theme = *ctx.theme;
    let syntax = ctx.syntax.clone();
    let viewer_mode = *viewer_mode;
    let wrap = *wrap;
    let (node_ref, size) = use_measure(scope);
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let card_colours = use_ref(scope, HashMap::<usize, CachedSpans>::new);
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
    let mut reading = false;
    for (index, resource) in files.iter().enumerate() {
        match resource.get() {
            Some(Ok(content)) => {
                let first_card = !has_focusable_card;
                has_focusable_card = true;
                let content_id = Arc::as_ptr(&content) as usize;
                let colours = {
                    let mut cached = card_colours.current();
                    match cached.get(&index) {
                        Some((cached_id, colours)) if *cached_id == content_id => {
                            Arc::clone(colours)
                        }
                        _ => {
                            let next_colours = match &syntax {
                                Some(syntax) => syntax.highlight(Arc::clone(&content)),
                                None => Arc::new(Mutex::new([Vec::new(), Vec::new()])),
                            };
                            cached.insert(index, (content_id, Arc::clone(&next_colours)));
                            next_colours
                        }
                    }
                };
                let height = card_height(&content, card_width, viewer_mode, wrap);
                heights.push(height);
                cards.push(rsx! {
                    DiffCard {
                        key: index,
                        content,
                        colours,
                        viewer_mode,
                        wrap,
                        height: Some(height),
                        auto_focus: first_card,
                    }
                });
            }
            Some(Err(error)) => {
                card_colours.current().remove(&index);
                heights.push(1);
                cards.push(line(index, error));
            }
            None => {
                // A later file waits until this one has been read.
                reading = true;
                break;
            }
        }
    }
    card_colours
        .current()
        .retain(|&index, _| index < files.len());

    let shown = cards.len();
    let mut content_height: u32 = heights.iter().map(|height| u32::from(*height)).sum();
    let has_end_line = reading || *more_files;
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
