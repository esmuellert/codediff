//! Every gallery story through the binary that users run.

#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::num::NonZero;
use std::process::Command;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use super::super::pty::{
    ENTER_ALT, LEAVE_ALT, collect, committed_len, drawn, drawn_after, on_a_terminal, written,
};
#[cfg(unix)]
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const EXPECTED_STORIES: &[(&str, &[&str], &[&str])] = &[
    ("welcome/default", &["Select a file to review."], &[]),
    ("explorer/empty", &[], &["Changes"]),
    ("explorer/tree", &["src", "button.rs", "README.md"], &[]),
    (
        "explorer/list",
        &["src/app.rs", "tests/app_test.rs"],
        &["├ ", "└ "],
    ),
    ("explorer/folded", &["src"], &["button.rs"]),
    ("explorer/selected", &["button.rs"], &[]),
    (
        "explorer/cards",
        &["src/app.rs", "src/button.rs", "old_name", "new_name"],
        &[],
    ),
    ("explorer/long-list", &["story-01.rs", "story-20.rs"], &[]),
    (
        "explorer/mixed-status",
        &["Staged Changes", "conflict.rs", "new feature.rs"],
        &[],
    ),
    (
        "explorer/awkward-paths",
        &["中文.rs", "with spaces.rs", "same-name.rs"],
        &[],
    ),
    (
        "explorer/commit-range",
        &[
            "engine.rs",
            "added.rs",
            "range.rs",
            "legacy.rs",
            "before_count",
            "after_count",
        ],
        &["dirty.rs", "Staged Changes"],
    ),
    ("side-by-side/unchanged", &["same on both sides", "│"], &[]),
    ("side-by-side/replacement", &["blue", "green", "│"], &[]),
    (
        "side-by-side/insert-delete",
        &["removed original", "inserted modified", "╱"],
        &[],
    ),
    ("side-by-side/tabs-unicode", &["你好", "您好", "│"], &[]),
    (
        "side-by-side/long-lines",
        &["ORIGINAL_LONG_PREFIX", "MODIFIED_LONG_PREFIX"],
        &[],
    ),
    (
        "side-by-side/wrapped-lines",
        &[
            "ORIGINAL_WRAPPED",
            "MODIFIED_WRAPPED",
            "old tail",
            "new tail",
        ],
        &[],
    ),
    (
        "side-by-side/compact",
        &["before_one", "first", "second", "···"],
        &[],
    ),
    (
        "side-by-side/edge-matrix",
        &["whitespace only", "deleted only", "你好"],
        &[],
    ),
    ("inline/unchanged", &["same in one column"], &["│", "╱"]),
    ("inline/replacement", &["blue", "green"], &["│", "╱"]),
    (
        "inline/insert-delete",
        &["removed", "inserted"],
        &["│", "╱"],
    ),
    ("inline/tabs-unicode", &["你好", "您好"], &["│", "╱"]),
    ("inline/long-lines", &["INLINE_ORIGINAL"], &["│", "╱"]),
    (
        "inline/wrapped-lines",
        &["INLINE_WRAPPED_ORIGINAL", "INLINE_WRAPPED_MODIFIED"],
        &["│", "╱"],
    ),
    (
        "inline/compact",
        &["before_one", "first", "second", "···"],
        &[],
    ),
    ("inline/edge-matrix", &["whitespace", "你好"], &["│", "╱"]),
    (
        "single-file/added",
        &["newly_added", "added story"],
        &["│", "╱"],
    ),
    (
        "single-file/deleted",
        &["removed_file", "deleted story"],
        &["│", "╱"],
    ),
    (
        "single-file/rust-syntax",
        &["fn highlighted", "let answer"],
        &["│", "╱"],
    ),
    (
        "single-file/long-lines",
        &["SINGLE_LONG_PREFIX", "short tail"],
        &["│", "╱"],
    ),
    (
        "single-file/wrapped-lines",
        &["SINGLE_WRAPPED", "tail"],
        &["│", "╱"],
    ),
    ("single-file/empty", &[], &["  1 ", "│", "╱"]),
    (
        "single-file/long-syntax-file",
        &["generated_001", "generated_020"],
        &["│", "╱"],
    ),
    (
        "single-file/compact",
        &["generated_001", "generated_020"],
        &["│", "╱"],
    ),
    (
        "card/comprehensive",
        &["diff_card.rs", "+23 -17", "···"],
        &[],
    ),
    (
        "cards/comprehensive",
        &["alpha.rs", "beta.rs", "MODIFIED_PAYLOAD_START"],
        &[],
    ),
    (
        "revision-picker/default",
        &[
            "git log",
            "\u{e0b6}/ search\u{e0b4}",
            "Working tree",
            "changed · 6 files",
            "⇅ main",
            "v0.29.0",
            "fb0d76c",
            "\u{f605}\u{f5d0}\u{f5d7}",
        ],
        &["›", "No commits", "No revisions match.", "◎─╮"],
    ),
    (
        "revision-picker/box-fallback",
        &[
            "git log",
            "\u{e0b6}/ search\u{e0b4}",
            "Working tree",
            "changed · 6 files",
            "⇅ main",
            "v0.29.0",
            "fb0d76c",
            "◎─╮",
        ],
        &["›", "No commits", "No revisions match.", "\u{f605}"],
    ),
    (
        "revision-picker/search",
        &[
            "git log",
            "\u{e0b6}Esc close\u{e0b4}",
            "\u{f422} v0.28",
            "\u{e0b6}v0.28.4\u{e0b4}",
            "v0.28.3",
            "v0.28.2",
            "v0.28.1",
            "v0.28.0",
        ],
        &[
            "›",
            "Working tree",
            "v0.29.0",
            "\u{f5ee}",
            "●",
            "\u{f605}\u{f5d0}\u{f5d7}",
            "No revisions match.",
        ],
    ),
    (
        "revision-header/default",
        &["Working tree", "From", "\u{f418} main", "codediff"],
        &["Compare", "[s] swap", "6152138"],
    ),
    (
        "revision-header/picking",
        &["Working tree", "From", "\u{f418} main", "codediff"],
        &["Compare", "[s] swap", "6152138"],
    ),
    (
        "clipboard/osc52",
        &["clipboard", "2fa7871", "Last copied"],
        &[],
    ),
];

fn snapshot(story: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_codediff"))
        .args([
            "debug",
            "ui",
            story,
            "--snapshot",
            "--width",
            "100",
            "--height",
            "24",
        ])
        .output()
        .expect("running a story");
    assert!(
        output.status.success(),
        "{story} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("story snapshot is utf-8")
}

#[test]
fn list_names_every_story_in_order() {
    let output = Command::new(env!("CARGO_BIN_EXE_codediff"))
        .args(["debug", "ui", "--list"])
        .output()
        .expect("listing stories");
    assert!(output.status.success());
    let listed: Vec<&str> = std::str::from_utf8(&output.stdout)
        .expect("story list is utf-8")
        .lines()
        .collect();
    let expected: Vec<&str> = EXPECTED_STORIES.iter().map(|(name, _, _)| *name).collect();
    assert_eq!(listed, expected);
}

#[test]
fn catalog_snapshot_has_a_clear_two_line_menu() {
    let output = Command::new(env!("CARGO_BIN_EXE_codediff"))
        .args([
            "debug",
            "ui",
            "--snapshot",
            "--width",
            "100",
            "--height",
            "24",
        ])
        .output()
        .expect("rendering the catalog");
    assert!(output.status.success());
    let screen = String::from_utf8(output.stdout).expect("catalog is utf-8");
    let mut lines = screen.lines();

    assert_eq!(lines.next(), Some(" STORIES  43"));
    let menu = lines.next().unwrap_or_default();
    for label in ["j/k Select", "Enter Open", "/ Filter", "q Quit"] {
        assert!(menu.contains(label), "missing {label:?}: {menu:?}");
    }
    assert!(screen.contains("explorer/tree"));
    assert!(screen.contains("Nested changed files in tree mode"));
}

#[test]
fn an_unknown_story_points_to_the_catalog() {
    let output = Command::new(env!("CARGO_BIN_EXE_codediff"))
        .args(["debug", "ui", "not-a-story", "--snapshot"])
        .output()
        .expect("running an unknown story");

    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("unknown UI story"), "{error}");
    assert!(error.contains("--list"), "{error}");
}

#[test]
fn every_story_opens_through_the_binary_with_its_expected_content() {
    let mut failures = Vec::new();
    for (story, required_text, forbidden_text) in EXPECTED_STORIES {
        let screen = snapshot(story);
        let heading = screen.lines().next().unwrap_or_default();
        if !heading.contains("STORY") || !heading.contains(story) {
            failures.push(format!("{story}: missing gallery heading\n{screen}"));
            continue;
        }
        for marker in *required_text {
            if !screen.contains(marker) {
                failures.push(format!("{story}: missing {marker:?}\n{screen}"));
            }
        }
        for marker in *forbidden_text {
            if screen.contains(marker) {
                failures.push(format!(
                    "{story}: unexpectedly contains {marker:?}\n{screen}"
                ));
            }
        }
        if *story == "side-by-side/unchanged" && screen.matches("same on both sides").count() != 2 {
            failures.push(format!(
                "{story}: unchanged text did not appear twice\n{screen}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
#[cfg(unix)]
fn every_story_draws_on_a_real_terminal() {
    for (story, required_text, _) in EXPECTED_STORIES {
        let marker = match *story {
            "explorer/empty"
            | "side-by-side/long-lines"
            | "side-by-side/wrapped-lines"
            | "inline/long-lines"
            | "inline/wrapped-lines"
            | "single-file/empty"
            | "single-file/wrapped-lines" => match *story {
                "side-by-side/wrapped-lines" => "ORIGINAL_WRAPPED",
                "inline/wrapped-lines" => "INLINE_WRAPPED_",
                "single-file/wrapped-lines" => "SINGLE_WRAPPED",
                _ => *story,
            },
            "explorer/awkward-paths" => "with spaces.rs",
            "side-by-side/tabs-unicode" | "inline/tabs-unicode" => "您",
            "single-file/rust-syntax" => "highlighted",
            _ => required_text[0],
        };
        let quit: &[u8] = match *story {
            "revision-picker/search" => b"\x03",
            _ => b"q",
        };
        let (output, ok) = on_a_terminal(&["debug", "ui", story], None, quit);
        assert!(ok, "{story} exited unsuccessfully:\n{output}");
        assert!(output.contains(ENTER_ALT), "{story} never took the screen");
        assert!(
            output.contains(marker),
            "{story} did not draw {marker:?}:\n{output:?}"
        );
        assert!(output.contains(LEAVE_ALT), "{story} kept the screen");
    }
}

#[test]
#[cfg(unix)]
fn a_story_accepts_keys_wheels_resize_and_quit() {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(["debug", "ui", "inline/long-lines"]);
    command.env("TERM", "xterm-256color");
    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, output) = collect(reader);
    drawn(&output);
    let before = output
        .lock()
        .expect("nothing else holds the lock")
        .bytes
        .len();

    let mut writer = pty.master.take_writer().expect("writing to the pty");
    writer
        .write_all(b"jll\x1b[<65;10;3M\x1b[<67;10;3M")
        .expect("sending key and wheel input");
    writer.flush().expect("flushing input");
    pty.master
        .resize(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("resizing the pty");
    drawn_after(&output, before);

    writer.write_all(b"q").expect("quitting");
    writer.flush().expect("flushing quit");
    drop(writer);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(Instant::now() < deadline, "the story never exited");
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pty.master);
    let output = written(collector, &output);

    assert!(status.success(), "{output}");
    assert!(output.contains(ENTER_ALT));
    let resized_frame = output.rsplit("\u{1b}[2J").next().unwrap_or(&output);
    assert!(
        resized_frame.contains("789abcdef"),
        "the vertical viewport never moved into the wrapped continuation: {output:?}"
    );
    assert!(
        resized_frame.contains("inline line"),
        "the horizontal viewport never moved: {output:?}"
    );
    assert!(output.contains(LEAVE_ALT));
}

#[test]
#[cfg(unix)]
fn cards_story_scrolls_a_long_diff_to_its_end() {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(["debug", "ui", "cards/comprehensive"]);
    command.env("TERM", "xterm-256color");
    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, output) = collect(reader);
    drawn(&output);
    let initial_bytes = output
        .lock()
        .expect("nothing else holds the lock")
        .bytes
        .clone();
    let initial_end = committed_len(&initial_bytes);
    // Read the screen, not the bytes: a redraw writes only changed cells.
    let mut screen = vt100::Parser::new(
        NonZero::new(24).expect("non-zero rows"),
        NonZero::new(80).expect("non-zero cols"),
        0,
    );
    screen.process(&initial_bytes[..initial_end]);
    assert!(!screen.screen().contents().contains("PAYLOAD_END;"));

    let mut writer = pty.master.take_writer().expect("writing to the pty");
    writer
        .write_all(&[b'l'; 400])
        .expect("scrolling to the line end");
    writer.flush().expect("flushing the scroll key");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut processed = initial_end;
    loop {
        let bytes = output
            .lock()
            .expect("nothing else holds the lock")
            .bytes
            .clone();
        let end = committed_len(&bytes);
        if end > processed {
            screen.process(&bytes[processed..end]);
            processed = end;
        }
        if screen.screen().contents().contains("PAYLOAD_END;") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the card never revealed the end of its long line: {:?}",
            screen.screen().contents()
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    writer.write_all(b"q").expect("quitting");
    writer.flush().expect("flushing quit");
    drop(writer);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(Instant::now() < deadline, "the cards story never exited");
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pty.master);
    let output = written(collector, &output);

    assert!(status.success(), "{output}");
    assert!(output.contains(ENTER_ALT));
    assert!(output.contains(LEAVE_ALT));
}

#[test]
#[cfg(unix)]
fn revision_picker_story_preserves_pasted_slash_query_burst_on_a_real_terminal() {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 110,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(["debug", "ui", "revision-picker/default"]);
    command.env("TERM", "xterm-256color");
    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, output) = collect(reader);
    drawn(&output);
    let initial_bytes = output
        .lock()
        .expect("nothing else holds the lock")
        .bytes
        .clone();
    let initial_end = committed_len(&initial_bytes);
    let mut screen = vt100::Parser::new(
        NonZero::new(24).expect("non-zero rows"),
        NonZero::new(110).expect("non-zero cols"),
        0,
    );
    screen.process(&initial_bytes[..initial_end]);

    let mut writer = pty.master.take_writer().expect("writing to the pty");
    writer
        .write_all(b"/v0.28")
        .expect("writing pasted /v0.28 burst");
    writer.flush().expect("flushing pasted burst");
    drawn_after(&output, initial_bytes.len());
    let after_burst = output
        .lock()
        .expect("nothing else holds the lock")
        .bytes
        .clone();
    let after_end = committed_len(&after_burst);
    screen.process(&after_burst[initial_end..after_end]);
    let contents = screen.screen().contents();
    assert!(
        contents.contains("\u{f422} v0.28"),
        "pasted /v0.28 burst lost characters: {contents:?}"
    );
    assert!(
        contents.contains("\u{e0b6}v0.28.4\u{e0b4}"),
        "filtered tag missing after burst: {contents:?}"
    );

    writer.write_all(b"\x03").expect("quitting");
    writer.flush().expect("flushing quit");
    drop(writer);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "revision-picker story never exited"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pty.master);
    let output = written(collector, &output);
    assert!(status.success(), "{output}");
    assert!(output.contains(ENTER_ALT));
    assert!(output.contains(LEAVE_ALT));
}

#[test]
#[cfg(unix)]
fn clipboard_story_emits_osc52_for_ascii_multiline_unicode_and_tmux() {
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(["debug", "ui", "clipboard/osc52"]);
    command.env("TERM", "xterm-256color");
    command.env_remove("TMUX");
    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, output) = collect(reader);
    drawn(&output);

    let mut writer = pty.master.take_writer().expect("writing to the pty");
    let before = output.lock().expect("output lock").bytes.len();
    writer.write_all(b"1").expect("sending preset 1");
    writer.flush().expect("flushing preset 1");
    drawn_after(&output, before);

    let before = output.lock().expect("output lock").bytes.len();
    writer.write_all(b"3").expect("sending preset 3");
    writer.flush().expect("flushing preset 3");
    drawn_after(&output, before);

    writer.write_all(b"q").expect("quitting");
    writer.flush().expect("flushing quit");
    drop(writer);

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(Instant::now() < deadline, "clipboard story never exited");
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pty.master);
    let output = written(collector, &output);
    assert!(status.success(), "clipboard/osc52 failed:\n{output}");
    assert!(output.contains(ENTER_ALT));
    assert!(output.contains(LEAVE_ALT));
    assert!(
        output.contains("\x1b]52;c;MmZhNzg3MQ==\x07"),
        "missing OSC 52 sequence for 2fa7871: {output:?}"
    );
    assert!(
        output.contains("\x1b]52;c;5L+u6K6i5a+55q+UIMK3IOWJqui0tOadv+a1i+ivlSDwn6aAIOKckw==\x07"),
        "missing OSC 52 sequence for unicode sample: {output:?}"
    );

    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("opening a pty");
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_codediff"));
    command.args(["debug", "ui", "clipboard/osc52"]);
    command.env("TERM", "xterm-256color");
    command.env("TMUX", "/tmp/tmux-1000/default,123,0");
    let mut child = pty.slave.spawn_command(command).expect("spawning codediff");
    drop(pty.slave);

    let reader = pty.master.try_clone_reader().expect("reading the pty");
    let (collector, tmux_output) = collect(reader);
    drawn(&tmux_output);

    let mut writer = pty.master.take_writer().expect("writing to the pty");
    writer.write_all(b"1q").expect("sending preset 1 and quit");
    writer.flush().expect("flushing input");
    drop(writer);

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for codediff") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "tmux clipboard story never exited"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(pty.master);
    let tmux_output = written(collector, &tmux_output);
    assert!(status.success(), "{tmux_output}");
    assert!(
        tmux_output.contains("\x1bPtmux;\x1b\x1b]52;c;MmZhNzg3MQ==\x07\x1b\\"),
        "missing tmux DCS-wrapped OSC 52 sequence: {tmux_output:?}"
    );
}
