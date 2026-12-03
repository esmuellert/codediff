//! A vertically scrollable collection of compact diff cards.
//!
//! Cards are appended in file order as their diffs arrive. The line after
//! the last card asks for the next file when it comes into view.

use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{File, ViewerMode};
use loom::{
    Basis, Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, Scroll, ScrollOffset,
    ScrollProps, Text, TextProps, component, promise, rsx, use_context, use_effect, use_measure,
    use_scroll, use_state,
};

use super::card::{DiffCard, DiffCardProps, card_height};
use super::use_syntax_colours;
use crate::components::context::Ui;
use crate::keybindings::Action;

#[derive(Clone)]
struct CardsLoad {
    files: Rc<Vec<File>>,
    version: u64,
    entries: Rc<Vec<Result<Arc<DiffContent>, String>>>,
    in_flight: Option<usize>,
}

impl PartialEq for CardsLoad {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.in_flight == other.in_flight
            && self.files == other.files
    }
}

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
    files: Rc<Vec<File>>,
    viewer_mode: ViewerMode,
    wrap: bool,
) -> Node {
    let ctx = use_context::<Ui>(scope);
    let theme = *ctx.theme;
    let viewer_mode = *viewer_mode;
    let wrap = *wrap;
    let (node_ref, size) = use_measure(scope);
    let (view, scroll) = use_scroll(scope, || ScrollOffset::ZERO);
    let (state, set_state) = use_state(scope, || CardsLoad {
        files: Rc::clone(files),
        version: 0,
        entries: Rc::new(Vec::new()),
        in_flight: None,
    });

    let (entries, active_in_flight) = if state.files == *files {
        (Rc::clone(&state.entries), state.in_flight)
    } else {
        (Rc::new(Vec::new()), None)
    };

    let diff = ctx.diff.clone();
    let files_for_load = Rc::clone(files);
    use_effect(scope, (Rc::clone(files), active_in_flight), move || {
        let (Some(index), Some(diff)) = (active_in_flight, diff) else {
            return;
        };
        let Some(file) = files_for_load.get(index).cloned() else {
            return;
        };
        let (resolver, reply) = promise();
        reply.then(move |result| {
            set_state.update(|slot| {
                if slot.files != files_for_load || slot.in_flight != Some(index) {
                    return;
                }
                slot.in_flight = None;
                if slot.entries.len() == index {
                    Rc::make_mut(&mut slot.entries).push(result);
                    slot.version += 1;
                }
            });
        });
        diff.compute(file, resolver);
    });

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
    for (index, item) in entries.iter().enumerate() {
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
    let has_end_line = active_in_flight.is_some() || shown < files.len();
    let end_line_visible = if has_end_line {
        let end_line = content_height;
        content_height = end_line + 1;
        cards.push(line(usize::MAX, "Loading directory diffs…".to_owned()));
        size.height > 0 && end_line < view.clamped_offset().y + u32::from(size.height)
    } else {
        false
    };

    let files_for_open = Rc::clone(files);
    use_effect(scope, (end_line_visible, shown), move || {
        if end_line_visible {
            set_state.update(|slot| {
                if slot.files != files_for_open {
                    *slot = CardsLoad {
                        files: Rc::clone(&files_for_open),
                        version: slot.version + 1,
                        entries: Rc::new(Vec::new()),
                        in_flight: None,
                    };
                }
                if slot.in_flight.is_none() && slot.entries.len() < slot.files.len() {
                    slot.in_flight = Some(slot.entries.len());
                }
            });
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
