//! The terminal, taken on entry and given back however the program ends.
//!
//! Raw mode and the alternate screen must both be undone, or the shell is
//! left with no echo and an invisible cursor.

use std::io::{self, Stdout, Write};

use crossterm::{ExecutableCommand, QueueableCommand, cursor, event, terminal};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer as Cells;
use ratatui::layout::Rect;

/// The terminal, restored when this is dropped.
pub struct Screen {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl Screen {
    /// Takes over the terminal. Installs a panic hook so panics restore it.
    pub fn open() -> io::Result<Self> {
        install_panic_hook();
        take()?;
        Ok(Self {
            terminal: Terminal::new(CrosstermBackend::new(io::stdout()))?,
        })
    }

    /// Draws one frame, bracketed in synchronized output (DEC mode 2026).
    ///
    /// The terminal holds the previous frame while receiving updates and
    /// flips once at the end, so a redraw spanning several pty reads does
    /// not tear.
    pub fn draw<F>(&mut self, paint: F) -> io::Result<()>
    where
        F: FnOnce(&mut Cells, Rect),
    {
        io::stdout().queue(terminal::BeginSynchronizedUpdate)?;
        let result = self.terminal.draw(|frame| {
            let area = frame.area();
            paint(frame.buffer_mut(), area);
        });
        let _ = io::stdout().execute(terminal::EndSynchronizedUpdate);
        result.map(|_| ())
    }

    /// Writes `text` to the terminal clipboard via OSC 52 outside synchronized updates.
    pub fn write_clipboard(&mut self, text: &str) -> io::Result<()> {
        let in_tmux = std::env::var_os("TMUX").is_some_and(|v| !v.is_empty());
        let bytes = encode_osc52(text, in_tmux);
        let mut stdout = io::stdout();
        stdout.write_all(&bytes)?;
        stdout.flush()
    }

    /// Gives the terminal back, stops this process, and takes it again when
    /// the shell resumes us.
    #[cfg(unix)]
    pub fn suspend(&mut self) -> io::Result<()> {
        restore();
        signal_hook::low_level::raise(signal_hook::consts::SIGTSTP)?;
        take()?;
        self.terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
    }
}

/// Switches the terminal into the state an interface needs.
fn take() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(terminal::EnterAlternateScreen)?;
    stdout.execute(event::EnableMouseCapture)?;
    stdout.execute(event::EnableBracketedPaste)?;
    stdout.execute(cursor::Hide)?;
    Ok(())
}

/// Restores the terminal. Errors are ignored because this runs during drop
/// and panic handling.
pub fn restore() {
    let mut stdout = io::stdout();
    // End any synchronized update in progress, or the terminal stays frozen.
    let _ = stdout.write_all(b"\x1b[?2026l");
    let _ = stdout.execute(cursor::Show);
    let _ = stdout.execute(event::DisableBracketedPaste);
    let _ = stdout.execute(event::DisableMouseCapture);
    let _ = stdout.execute(terminal::LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
    let _ = stdout.flush();
}

/// Restores the terminal before the default hook prints anything.
fn install_panic_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();

    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
    });
}

pub(crate) fn encode_osc52(text: &str, in_tmux: bool) -> Vec<u8> {
    let encoded = encode_base64(text.as_bytes());
    let mut out = Vec::with_capacity(encoded.len() + 24);
    if in_tmux {
        out.extend_from_slice(b"\x1bPtmux;\x1b\x1b]52;c;");
        out.extend_from_slice(&encoded);
        out.extend_from_slice(b"\x07\x1b\\");
    } else {
        out.extend_from_slice(b"\x1b]52;c;");
        out.extend_from_slice(&encoded);
        out.push(b'\x07');
    }
    out
}

fn encode_base64(bytes: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize]);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize]);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize]
        } else {
            b'='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::encode_osc52;

    #[test]
    fn osc52_encodes_padding_cases_multiline_unicode_and_tmux() {
        assert_eq!(encode_osc52("", false), b"\x1b]52;c;\x07");
        assert_eq!(encode_osc52("f", false), b"\x1b]52;c;Zg==\x07");
        assert_eq!(encode_osc52("fo", false), b"\x1b]52;c;Zm8=\x07");
        assert_eq!(encode_osc52("foo", false), b"\x1b]52;c;Zm9v\x07");
        assert_eq!(encode_osc52("a\nb\tc", false), b"\x1b]52;c;YQpiCWM=\x07");
        assert_eq!(
            encode_osc52("你好 🦀", false),
            b"\x1b]52;c;5L2g5aW9IPCfpoA=\x07"
        );
        assert_eq!(
            encode_osc52("2fa7871", false),
            b"\x1b]52;c;MmZhNzg3MQ==\x07"
        );
        assert_eq!(
            encode_osc52("2fa7871", true),
            b"\x1bPtmux;\x1b\x1b]52;c;MmZhNzg3MQ==\x07\x1b\\"
        );
    }
}
