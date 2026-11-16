//! bug-1923: an untrapped error raised while TUI mode is on is reported on the user's
//! restored screen. The entry wrote the banner first and the shutdown's automatic
//! `term::off` left the alternate screen after it, so leaving it erased the only
//! message the user would have seen. The entry now leaves TUI mode (the same
//! idempotent `term::off`) before the report, and the shutdown finds it off.

#[path = "../common/mod.rs"]
mod common;
use common::*;

const ALT_ON: &[u8] = b"\x1b[?1049h";
const ALT_OFF: &[u8] = b"\x1b[?1049l";

/// Run `exe` on a pty and return everything it wrote and its exit status. The shared
/// `run_under_pty_bytes` requires exit 0, and these programs end with an untrapped
/// error's 255.
fn run_on_pty(exe: &std::path::Path) -> (Vec<u8>, i32) {
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            r#"import fcntl, os, pty, select, struct, subprocess, sys, termios, time
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
keep = os.dup(slave)
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True)
os.close(slave)
chunks = []
deadline = time.time() + 30.0
while True:
    ready, _, _ = select.select([master], [], [], 0.2)
    if ready:
        try:
            data = os.read(master, 4096)
        except OSError:
            data = b""
        if data:
            chunks.append(data)
            continue
    if proc.poll() is not None:
        while select.select([master], [], [], 0.0)[0]:
            try:
                data = os.read(master, 4096)
            except OSError:
                data = b""
            if not data:
                break
            chunks.append(data)
        break
    if time.time() > deadline:
        proc.kill()
        sys.exit(124)
sys.stdout.buffer.write(b"".join(chunks))
sys.stderr.write(str(proc.wait()))"#,
        )
        .arg(exe)
        .output()
        .expect("run pty helper");
    assert!(output.status.success(), "pty helper failed");
    let status = String::from_utf8_lossy(&output.stderr)
        .trim()
        .parse()
        .expect("child status");
    (output.stdout, status)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[test]
fn the_banner_is_written_after_tui_mode_is_left() {
    let program = "IMPORT term\nIMPORT io\n\nFUNC main() AS Nothing\n  term::on()\n  \
                   term::drawText(0, 0, \"hello\")\n  term::sync()\n  \
                   LET x = toInteger(\"nope\")\n  io::print(toString(x))\n  term::off()\nEND FUNC\n";
    let exe = build_project(&temp_project("bug1923_tui_error", program));
    let (bytes, status) = run_on_pty(&exe);
    let text = String::from_utf8_lossy(&bytes).to_string();
    assert_eq!(status, 255, "an untrapped error exits 255: {text:?}");
    assert!(
        find(&bytes, ALT_ON).is_some(),
        "term::on enters the alternate screen: {text:?}"
    );
    let banner = find(&bytes, b"Error:").unwrap_or_else(|| panic!("no banner: {text:?}"));
    let left = rfind(&bytes, ALT_OFF).unwrap_or_else(|| panic!("never left: {text:?}"));
    assert!(
        left < banner,
        "the alternate screen must be left before the banner is written: {text:?}"
    );
    // Nothing paints over the banner after it: no second screen switch, no repaint.
    assert!(
        find(&bytes[banner..], ALT_ON).is_none() && find(&bytes[banner..], ALT_OFF).is_none(),
        "the banner is the last screen content: {text:?}"
    );
}

/// A program that never turns TUI mode on reports exactly as before: no screen switch.
#[test]
fn a_program_without_tui_mode_writes_no_screen_switch() {
    let program = "IMPORT io\n\nFUNC main() AS Nothing\n  LET x = toInteger(\"nope\")\n  \
                   io::print(toString(x))\nEND FUNC\n";
    let exe = build_project(&temp_project("bug1923_plain_error", program));
    let (bytes, status) = run_on_pty(&exe);
    let text = String::from_utf8_lossy(&bytes).to_string();
    assert_eq!(status, 255, "an untrapped error exits 255: {text:?}");
    assert!(find(&bytes, b"Error:").is_some(), "no banner: {text:?}");
    assert!(
        find(&bytes, ALT_ON).is_none() && find(&bytes, ALT_OFF).is_none(),
        "no screen switch: {text:?}"
    );
}
