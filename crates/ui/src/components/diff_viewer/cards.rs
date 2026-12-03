//! A vertically scrollable collection of compact diff cards.
//!
//! Cards are appended in file order as their diffs arrive. The line after
//! the last card asks for the next batch of files when it comes into view.

use std::cell::RefCell;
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
use crate::components::context::Ui;
use crate::keybindings::Action;

/// Maximum uncached cards loaded concurrently across the `WorkPool` workers.
const CARD_BATCH_SIZE: usize = 4;

type BatchSlot = Option<Result<Arc<DiffContent>, String>>;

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
    let (loaded, set_loaded) = use_state(scope, || {
        (
            Rc::clone(files),
            Rc::new(Vec::<Result<Arc<DiffContent>, String>>::new()),
        )
    });
    let (in_flight, set_in_flight) = use_state(scope, || None::<(Rc<Vec<File>>, usize, usize)>);

    let mut entries = if loaded.0 == *files {
        Rc::clone(&loaded.1)
    } else {
        Rc::new(Vec::new())
    };

    // Drain any consecutive already-cached files synchronously on Frame 0.
    if let Some(diff) = ctx.diff.as_deref()
        && entries.len() < files.len()
    {
        let start = entries.len();
        let mut drained = Vec::new();
        for file in &files[start..] {
            let Some(cached) = diff.get_cached(file) else {
                break;
            };
            drained.push(Ok(cached));
        }
        if !drained.is_empty() {
            let mut updated = (*entries).clone();
            updated.extend(drained);
            let next = Rc::new(updated);
            entries = Rc::clone(&next);
            set_loaded.set((Rc::clone(files), next));
        }
    }

    let active_in_flight = in_flight
        .as_ref()
        .and_then(|(f, start, count)| (*f == *files).then_some((*start, *count)));

    let diff = ctx.diff.clone();
    let files_for_load = Rc::clone(files);
    use_effect(scope, (Rc::clone(files), active_in_flight), move || {
        let (Some((start, count)), Some(diff)) = (active_in_flight, diff) else {
            return;
        };
        let batch_files: Vec<File> = files_for_load
            .iter()
            .skip(start)
            .take(count)
            .cloned()
            .collect();
        if batch_files.is_empty() {
            return;
        }
        let actual_count = batch_files.len();
        let results: Rc<RefCell<Vec<BatchSlot>>> = Rc::new(RefCell::new(vec![None; actual_count]));

        for (offset, file) in batch_files.into_iter().enumerate() {
            let results = Rc::clone(&results);
            let files_for_done = Rc::clone(&files_for_load);
            let (resolver, reply) = promise();
            reply.then(move |result| {
                let mut guard = results.borrow_mut();
                guard[offset] = Some(result);
                if guard.iter().all(Option::is_some) {
                    let completed: Vec<_> = guard.iter_mut().map(|r| r.take().unwrap()).collect();
                    set_in_flight.update(|slot| {
                        if slot
                            .as_ref()
                            .is_some_and(|(f, s, _)| *f == files_for_done && *s == start)
                        {
                            *slot = None;
                        }
                    });
                    set_loaded.update(|slot| {
                        if slot.0 != files_for_done {
                            return;
                        }
                        if slot.1.len() == start {
                            Rc::make_mut(&mut slot.1).extend(completed);
                        }
                    });
                }
            });
            diff.compute(file, resolver);
        }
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
                    DiffCard {
                        key: index,
                        content: Arc::clone(content),
                        viewer_mode,
                        wrap,
                        height: Some(height),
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
    let total = files.len();
    use_effect(scope, (end_line_visible, shown), move || {
        if end_line_visible {
            set_loaded.update(|slot| {
                if slot.0 != files_for_open {
                    *slot = (Rc::clone(&files_for_open), Rc::new(Vec::new()));
                }
            });
            if shown < total {
                let batch = (total - shown).min(CARD_BATCH_SIZE);
                set_in_flight.update(|slot| {
                    let active = slot.as_ref().is_some_and(|(f, _, _)| *f == files_for_open);
                    if !active {
                        *slot = Some((Rc::clone(&files_for_open), shown, batch));
                    }
                });
            }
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
