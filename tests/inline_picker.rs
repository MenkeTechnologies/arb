//! The inline (`--height`) picker under a real terminal: its stdout is the data
//! channel, so nothing but the accepted lines may reach it.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};

/// `printf … | arb --fzf --height 10 > OUT` on a pty, Enter pressed once the
/// picker has drawn. Before the fix the viewport wipe went through ratatui's
/// `Terminal::clear`, whose cursor snapshot wrote ESC[6n to stdout — into OUT,
/// where a consumer like `$(… | arb | …)` took it for a selection — and then
/// waited forever for a reply the terminal never saw.
#[test]
fn inline_picker_writes_only_the_selection_to_stdout() {
    let out = std::env::temp_dir().join(format!("arb-inline-{}.out", std::process::id()));
    let _ = std::fs::remove_file(&out);

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("openpty");
    let mut cmd = CommandBuilder::new("sh");
    cmd.arg("-c");
    cmd.arg(format!(
        "printf '/tmp/one/file.txt\\n/tmp/two\\n' | '{}' --fzf --height 10 > '{}'",
        env!("CARGO_BIN_EXE_arb"),
        out.display()
    ));
    cmd.env("TERM", "xterm-256color");
    cmd.env_remove("FZF_DEFAULT_OPTS");
    let mut child = pair.slave.spawn_command(cmd).expect("spawn");
    drop(pair.slave);

    // Drain the terminal side so the picker never blocks on a full pty buffer,
    // and report once it has drawn its candidates.
    let mut reader = pair.master.try_clone_reader().expect("reader");
    let (drawn_tx, drawn_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut seen = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen.extend_from_slice(&buf[..n]);
            if seen.windows(4).any(|w| w == b"/two") {
                let _ = drawn_tx.send(());
            }
        }
    });
    if drawn_rx.recv_timeout(Duration::from_secs(20)).is_err() {
        let _ = child.kill();
        let stdout = std::fs::read(&out).unwrap_or_default();
        panic!("the picker never drew its candidates; its stdout held {stdout:?}");
    }

    let mut writer = pair.master.take_writer().expect("writer");
    writer.write_all(b"\r").unwrap();
    writer.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let stdout = std::fs::read(&out).unwrap_or_default();
            panic!("arb never exited after Enter; its stdout held {stdout:?}");
        }
        thread::sleep(Duration::from_millis(50));
    };

    let stdout = std::fs::read(&out).expect("arb's stdout file");
    let _ = std::fs::remove_file(&out);
    assert!(status.success(), "arb exited {status:?}");
    assert_eq!(String::from_utf8_lossy(&stdout), "/tmp/one/file.txt\n");
}
