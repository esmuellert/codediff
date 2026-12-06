use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// DEC Mode 2026 Synchronized Output start and end markers.
const SYNC_START: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";

/// Returns the byte prefix length excluding any trailing unclosed DEC Mode 2026
/// synchronized update and any trailing proper prefix of [`SYNC_START`].
pub fn committed_len(bytes: &[u8]) -> usize {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(SYNC_START) {
            let search_from = i + SYNC_START.len();
            let Some(rel_end) = bytes[search_from..]
                .windows(SYNC_END.len())
                .position(|w| w == SYNC_END)
            else {
                return i;
            };
            i = search_from + rel_end + SYNC_END.len();
        } else {
            i += 1;
        }
    }

    // Hold back a trailing proper prefix of SYNC_START so incremental readers
    // never split SYNC_START across two committed_len slices.
    let max_prefix = bytes.len().min(SYNC_START.len() - 1);
    for len in (1..=max_prefix).rev() {
        if bytes[bytes.len() - len..] == SYNC_START[..len] {
            return bytes.len() - len;
        }
    }
    bytes.len()
}

/// Everything the child has written, and when it last wrote.
#[derive(Default)]
pub struct Output {
    pub bytes: Vec<u8>,
    last: Option<Instant>,
}

/// Reads the pty on a thread of its own, into something a test can watch.
pub fn collect(
    mut reader: Box<dyn Read + Send>,
) -> (std::thread::JoinHandle<()>, Arc<Mutex<Output>>) {
    let shared = Arc::new(Mutex::new(Output::default()));
    let filling = Arc::clone(&shared);
    let thread = std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(read) = reader.read(&mut chunk) {
            if read == 0 {
                break;
            }
            let mut held = filling.lock().expect("nothing else holds the lock");
            held.bytes.extend_from_slice(&chunk[..read]);
            held.last = Some(Instant::now());
        }
    });
    (thread, shared)
}

/// Blocks until the child has entered the alternate screen and drawn a quiet frame.
///
/// Checking `ENTER_ALT` avoids mistaking the startup `OSC 11` / `DA1` terminal
/// probe query (which awaits up to 500 ms on an unresponsive PTY) for a frame.
pub fn drawn(output: &Arc<Mutex<Output>>) {
    const QUIET: Duration = Duration::from_millis(250);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        {
            let held = output.lock().expect("nothing else holds the lock");
            if held
                .bytes
                .windows(ENTER_ALT.len())
                .any(|w| w == ENTER_ALT.as_bytes())
                && held.last.is_some_and(|last| last.elapsed() >= QUIET)
            {
                return;
            }
        }
        assert!(Instant::now() < deadline, "the child never drew anything");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Blocks until output grew past `before` and the new frame went quiet.
pub fn drawn_after(output: &Arc<Mutex<Output>>, before: usize) {
    const QUIET: Duration = Duration::from_millis(250);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        {
            let held = output.lock().expect("nothing else holds the lock");
            if held.bytes.len() > before && held.last.is_some_and(|last| last.elapsed() >= QUIET) {
                return;
            }
        }
        assert!(Instant::now() < deadline, "the child never drew anything");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the child wrote, once it has stopped writing.
pub fn written(thread: std::thread::JoinHandle<()>, output: &Arc<Mutex<Output>>) -> String {
    thread.join().expect("collecting output");
    let held = output.lock().expect("the reader is gone");
    String::from_utf8_lossy(&held.bytes).into_owned()
}

/// `CSI ? 1049 h` and `l` — the alternate screen on and off.
pub const ENTER_ALT: &str = "\u{1b}[?1049h";
pub const LEAVE_ALT: &str = "\u{1b}[?1049l";

/// Runs the binary on a real terminal, sends `keys`, and returns everything it
/// wrote plus its exit status.
#[allow(dead_code)]
pub fn on_a_terminal(args: &[&str], cwd: Option<&PathBuf>, keys: &[u8]) -> (String, bool) {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");

    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(args);
    if let Some(cwd) = cwd {
        command.cwd(cwd);
    }
    // Otherwise the child inherits the test runner's idea of the terminal,
    // which may be `dumb` and would change what crossterm emits.
    command.env("TERM", "xterm-256color");

    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, output) = collect(reader);

    if !keys.is_empty() {
        // The child has to have drawn its first frame before a keystroke means
        // Prevent input from being echoed before raw mode is enabled.
        drawn(&output);
        let mut writer = pty.master.take_writer().expect("writing to the pty");
        writer.write_all(keys).expect("sending keys");
        writer.flush().expect("flushing");
        drop(writer);
    }

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(Instant::now() < deadline, "codediff {args:?} never exited");
        std::thread::sleep(Duration::from_millis(25));
    };

    drop(pty.master);
    (written(collector, &output), status.success())
}

#[cfg(test)]
mod tests {
    use super::{SYNC_END, SYNC_START, committed_len};

    #[test]
    fn committed_len_handles_plain_complete_partial_and_incremental_frames() {
        // Plain non-TUI output passes through in full.
        assert_eq!(committed_len(b"hello world"), 11);

        // Trailing proper prefix of SYNC_START is held back.
        let mut with_prefix = b"hello".to_vec();
        with_prefix.extend_from_slice(b"\x1b[?20");
        assert_eq!(committed_len(&with_prefix), 5);

        // Complete synchronized frame passes through in full.
        let mut one_frame = Vec::new();
        one_frame.extend_from_slice(SYNC_START);
        one_frame.extend_from_slice(b"hello");
        one_frame.extend_from_slice(SYNC_END);
        assert_eq!(committed_len(&one_frame), one_frame.len());

        // Two frames where the second is half-written stops right before frame 2.
        let mut two_frames = one_frame.clone();
        let frame1_end = two_frames.len();
        two_frames.extend_from_slice(SYNC_START);
        two_frames.extend_from_slice(b"f2_partial");
        assert_eq!(committed_len(&two_frames), frame1_end);

        // Incremental slicing across a split SYNC_START and frame body.
        let mut stream = Vec::new();
        let mut processed = 0;

        stream.extend_from_slice(b"pre\x1b[?20");
        let safe = committed_len(&stream);
        assert_eq!(&stream[processed..safe], b"pre");
        processed = safe;

        stream.extend_from_slice(b"26hpartial");
        let safe = committed_len(&stream);
        assert_eq!(safe, processed);

        stream.extend_from_slice(SYNC_END);
        let safe = committed_len(&stream);
        assert_eq!(
            &stream[processed..safe],
            [SYNC_START, b"partial", SYNC_END].concat().as_slice()
        );
    }
}
