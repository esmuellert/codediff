//! Highlights diffed files in chunks on the shared [`WorkPool`].

use std::sync::Arc;

use diff::DiffContent;
use file_types::DiffVersion;
use loom::Observer;
use syntax::{Clues, Engine, Highlighted, Palette, Span};

use super::WorkPool;

/// Lines highlighted before the interface is told.
const CHUNK_LINES: u32 = 2_000;

/// Highlights [`DiffContent`] lines on a [`WorkPool`].
pub struct SyntaxService {
    pool: WorkPool,
    engine: Arc<Engine>,
    palette: Arc<Palette>,
}

impl SyntaxService {
    /// Creates a [`SyntaxService`] sharing `pool`.
    pub fn new(pool: WorkPool) -> Self {
        Self {
            pool,
            engine: Arc::new(Engine::new()),
            palette: Arc::new(Palette::new()),
        }
    }

    /// Streams syntax highlight chunks for `content` into `observer`, aborting
    /// immediately when `observer.is_wanted()` turns false.
    pub fn highlight(
        &self,
        content: Arc<DiffContent>,
        observer: Observer<(DiffVersion, Vec<Vec<Span>>)>,
    ) {
        let engine = Arc::clone(&self.engine);
        let palette = Arc::clone(&self.palette);
        self.pool.spawn(move || {
            for side in [DiffVersion::Original, DiffVersion::Modified] {
                if !observer.is_wanted() {
                    return;
                }
                let text = match content.as_ref() {
                    DiffContent::Diff(diff) => diff.alignment.text(side),
                    DiffContent::SingleFile(single) if single.side() == side => {
                        Arc::clone(&single.lines)
                    }
                    DiffContent::SingleFile(_) => continue,
                };
                let Some(path) = content.file().path_of_version(side) else {
                    continue;
                };
                if !highlight_side(
                    &engine,
                    &palette,
                    path.as_str(),
                    &text,
                    || observer.is_wanted(),
                    |lines| observer.next((side, lines)),
                ) {
                    return;
                }
            }
            observer.complete();
        });
    }
}

fn highlight_side(
    engine: &Engine,
    palette: &Palette,
    path: &str,
    text: &[String],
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
        if !deliver(lines) {
            return false;
        }
    }
    true
}
