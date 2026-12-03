//! UI hook for streaming [`SyntaxService`] highlight chunks into a component.

use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use loom::{Scope, observable, use_effect, use_state};
use syntax::Span;

use super::SyntaxService;
use crate::services::DiffService;

/// Per-side syntax span lists (`[original, modified]`).
pub type SideSpans = Rc<[Rc<Vec<Vec<Span>>>; 2]>;

fn empty_spans() -> SideSpans {
    Rc::new([Rc::new(Vec::new()), Rc::new(Vec::new())])
}

fn to_side_spans(raw: &[Vec<Vec<Span>>; 2]) -> SideSpans {
    Rc::new([Rc::new(raw[0].clone()), Rc::new(raw[1].clone())])
}

impl SyntaxService {
    /// Streams syntax highlight chunks for `content` on the shared [`WorkPool`].
    pub fn use_spans(
        scope: &mut Scope,
        syntax: Option<&Rc<Self>>,
        content: Option<&Arc<DiffContent>>,
    ) -> SideSpans {
        Self::use_cached_spans(scope, syntax, None, content)
    }

    /// Streams syntax highlight chunks for `content`, seeding Frame 0 from
    /// `diff`'s cached prefix or completed spans when available.
    pub fn use_cached_spans(
        scope: &mut Scope,
        syntax: Option<&Rc<Self>>,
        diff: Option<&Rc<DiffService>>,
        content: Option<&Arc<DiffContent>>,
    ) -> SideSpans {
        let content_key = content.map(|c| Arc::as_ptr(c) as usize);
        let (state, set_state) = use_state(scope, || (None::<usize>, empty_spans()));

        let cached = if state.0 != content_key {
            content.and_then(|c| diff.and_then(|d| d.cached_spans(c)))
        } else {
            None
        };
        let already_complete = cached.as_ref().is_some_and(|(_, complete)| *complete);
        let skip_lines = cached
            .as_ref()
            .map(|(spans, _)| [spans[0].len(), spans[1].len()])
            .unwrap_or([0, 0]);

        let mut effective_spans = if state.0 == content_key && content_key.is_some() {
            Rc::clone(&state.1)
        } else {
            empty_spans()
        };
        if state.0 != content_key
            && let Some(key) = content_key
            && let Some((initial, _)) = &cached
        {
            let seeded = to_side_spans(initial);
            effective_spans = Rc::clone(&seeded);
            set_state.set((Some(key), seeded));
        }

        let syntax_for_effect = syntax.map(Rc::clone);
        let diff_for_effect = diff.map(Rc::clone);
        let content_for_effect = content.map(Arc::clone);
        use_effect(scope, content_key, move || {
            let (Some(syntax), Some(content), Some(key)) =
                (syntax_for_effect, content_for_effect, content_key)
            else {
                set_state.set((None, empty_spans()));
                return;
            };
            if already_complete {
                return;
            }
            if skip_lines == [0, 0] {
                set_state.update(|current| {
                    if current.0 != Some(key) {
                        *current = (Some(key), empty_spans());
                    }
                });
            }
            let (observer, chunks) = observable();
            chunks.subscribe(move |(side, lines)| {
                set_state.update(|(active_key, spans)| {
                    let mut sides = if *active_key == Some(key) {
                        (**spans).clone()
                    } else {
                        [Rc::new(Vec::new()), Rc::new(Vec::new())]
                    };
                    Rc::make_mut(&mut sides[side as usize]).extend(lines);
                    *active_key = Some(key);
                    *spans = Rc::new(sides);
                });
            });
            let on_complete = diff_for_effect.map(|d| {
                let d = (*d).clone();
                let c = Arc::clone(&content);
                Box::new(move |full: [Vec<Vec<Span>>; 2]| {
                    d.update_cached_spans(&c, full);
                }) as Box<dyn FnOnce([Vec<Vec<Span>>; 2]) + Send>
            });
            syntax.highlight(content, skip_lines, observer, on_complete);
        });

        effective_spans
    }
}
