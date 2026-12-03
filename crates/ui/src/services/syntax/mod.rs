//! Highlights diffed files in chunks on the shared [`WorkPool`].

use std::sync::{Arc, OnceLock};

use diff::DiffContent;
use file_types::DiffVersion;
use loom::Observer;
use syntax::{Clues, Engine, Highlighted, Palette, Span};

use super::WorkPool;

mod hooks;

pub use self::hooks::SideSpans;

/// Lines highlighted synchronously on the diff worker before the first frame.
const INITIAL_PREFIX_LINES: usize = 250;

/// Lines highlighted before the interface is told.
const CHUNK_LINES: u32 = 2_000;

pub(super) type OnComplete = Box<dyn FnOnce([Vec<Vec<Span>>; 2]) + Send>;

/// Highlights [`DiffContent`] lines on a [`WorkPool`].
#[derive(Clone)]
pub struct SyntaxService {
    pool: WorkPool,
    engine: Arc<Engine>,
    palette: Arc<Palette>,
}

impl SyntaxService {
    /// Creates a [`SyntaxService`] sharing `pool` and the global grammar engine.
    pub fn new(pool: WorkPool) -> Self {
        static SHARED: OnceLock<(Arc<Engine>, Arc<Palette>)> = OnceLock::new();
        let (engine, palette) =
            SHARED.get_or_init(|| (Arc::new(Engine::new()), Arc::new(Palette::new())));
        Self {
            pool,
            engine: Arc::clone(engine),
            palette: Arc::clone(palette),
        }
    }

    /// Highlights up to [`INITIAL_PREFIX_LINES`] per side synchronously.
    ///
    /// Returns the prefix spans and whether all worth-highlighting lines fit
    /// within the prefix.
    pub(super) fn highlight_prefix(&self, content: &DiffContent) -> ([Vec<Vec<Span>>; 2], bool) {
        let mut spans = [Vec::new(), Vec::new()];
        let mut complete = true;

        for side in [DiffVersion::Original, DiffVersion::Modified] {
            let Some((path, text)) = side_text(content, side) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let clues = Clues::new(path, text.first().map(String::as_str));
            let Some(grammar) = self.engine.find(clues, text.len()) else {
                continue;
            };

            let prefix_len = INITIAL_PREFIX_LINES.min(text.len());
            let prefix = &text[..prefix_len];
            let mut reading = Highlighted::new(&self.engine, grammar, &self.palette, prefix);
            if let Some(last_line) = (prefix_len as u32).checked_sub(1) {
                reading.read_colours_to_line(
                    &self.engine,
                    &self.palette,
                    last_line,
                    prefix,
                    &mut spans[side as usize],
                );
            }

            if text.len() > INITIAL_PREFIX_LINES {
                let bytes: usize = text.iter().map(|line| line.len() + 1).sum();
                if syntax::limits::worth_highlighting(bytes, text.len()) {
                    complete = false;
                }
            }
        }

        (spans, complete)
    }

    fn highlight(
        &self,
        content: Arc<DiffContent>,
        skip_lines: [usize; 2],
        observer: Observer<(DiffVersion, Vec<Vec<Span>>)>,
        on_complete: Option<OnComplete>,
    ) {
        let engine = Arc::clone(&self.engine);
        let palette = Arc::clone(&self.palette);
        self.pool.spawn(move || {
            let mut full = on_complete.as_ref().map(|_| [Vec::new(), Vec::new()]);
            for side in [DiffVersion::Original, DiffVersion::Modified] {
                if !observer.is_wanted() {
                    return;
                }
                let Some((path, text)) = side_text(&content, side) else {
                    continue;
                };
                let skip = skip_lines[side as usize];
                if text.len() <= skip && full.is_none() {
                    continue;
                }
                if !highlight_side(
                    &engine,
                    &palette,
                    path,
                    &text,
                    skip,
                    full.as_mut().map(|f| &mut f[side as usize]),
                    || observer.is_wanted(),
                    |lines| observer.next((side, lines)),
                ) {
                    return;
                }
            }
            if let (Some(done), Some(full_spans)) = (on_complete, full) {
                done(full_spans);
            }
            observer.complete();
        });
    }
}

fn side_text(content: &DiffContent, side: DiffVersion) -> Option<(&str, Arc<Vec<String>>)> {
    let text = match content {
        DiffContent::Diff(diff) => diff.alignment.text(side),
        DiffContent::SingleFile(single) if single.side() == side => Arc::clone(&single.lines),
        DiffContent::SingleFile(_) => return None,
    };
    let path = content.file().path_of_version(side)?;
    Some((path.as_str(), text))
}

#[allow(clippy::too_many_arguments)]
fn highlight_side(
    engine: &Engine,
    palette: &Palette,
    path: &str,
    text: &[String],
    mut skip: usize,
    mut full_out: Option<&mut Vec<Vec<Span>>>,
    mut is_alive: impl FnMut() -> bool,
    mut deliver: impl FnMut(Vec<Vec<Span>>) -> bool,
) -> bool {
    let Some(last_line) = (text.len() as u32).checked_sub(1) else {
        return true;
    };
    let clues = Clues::new(path, text.first().map(String::as_str));
    let Some(grammar) = engine.find(clues, text.len()) else {
        return true;
    };
    let mut reading = Highlighted::new(engine, grammar, palette, text);
    while !reading.finished() {
        if !is_alive() {
            return false;
        }
        let from = reading.get_lines_coloured();
        let to = from.saturating_add(CHUNK_LINES - 1).min(last_line);
        let mut lines = Vec::new();
        reading.read_colours_to_line(engine, palette, to, text, &mut lines);
        if lines.is_empty() {
            return true;
        }
        if let Some(out) = full_out.as_deref_mut() {
            out.extend(lines.iter().cloned());
        }
        if skip > 0 {
            if lines.len() <= skip {
                skip -= lines.len();
                continue;
            }
            lines = lines.split_off(skip);
            skip = 0;
        }
        if !deliver(lines) {
            return false;
        }
    }
    true
}
