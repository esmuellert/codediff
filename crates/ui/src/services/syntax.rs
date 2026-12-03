//! Highlights diffed files in chunks on the shared [`WorkPool`].

use std::sync::{Arc, Mutex};

use diff::DiffContent;
use file_types::DiffVersion;
use syntax::{Clues, Engine, Highlighted, Palette, Span};

use super::WorkPool;

/// Lines highlighted before the interface is told.
const CHUNK_LINES: u32 = 2_000;

type SideSpans = [Vec<Vec<Span>>; 2];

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

    /// Starts highlighting `content`, returning the shared spans filled in chunks.
    pub fn highlight(&self, content: Arc<DiffContent>) -> Arc<Mutex<SideSpans>> {
        let spans = Arc::new(Mutex::new([Vec::new(), Vec::new()]));
        let weak = Arc::downgrade(&spans);
        let pool = self.pool.clone();
        let engine = Arc::clone(&self.engine);
        let palette = Arc::clone(&self.palette);
        self.pool.spawn(move || {
            if weak.strong_count() == 0 {
                return;
            }
            for side in [DiffVersion::Original, DiffVersion::Modified] {
                if weak.strong_count() == 0 {
                    break;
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
                highlight_side(&engine, &palette, path.as_str(), &text, |lines| {
                    let Some(target) = weak.upgrade() else {
                        return false;
                    };
                    target.lock().unwrap()[side as usize].extend(lines);
                    pool.notify();
                    true
                });
            }
            if weak.strong_count() > 0 {
                pool.notify();
            }
        });
        spans
    }
}

fn highlight_side(
    engine: &Engine,
    palette: &Palette,
    path: &str,
    text: &[String],
    mut deliver: impl FnMut(Vec<Vec<Span>>) -> bool,
) {
    let Some(last_line) = (text.len() as u32).checked_sub(1) else {
        return;
    };
    let clues = Clues::new(path, text.first().map(String::as_str));
    let Some(grammar) = engine.find(clues, text.len()) else {
        return;
    };
    let mut reading = Highlighted::new(engine, grammar, palette, text);
    while !reading.finished() {
        let from = reading.get_lines_coloured();
        let to = from.saturating_add(CHUNK_LINES - 1).min(last_line);
        let mut lines = Vec::new();
        reading.read_colours_to_line(engine, palette, to, text, &mut lines);
        if lines.is_empty() || !deliver(lines) {
            return;
        }
    }
}
