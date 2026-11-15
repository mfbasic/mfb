//! bug-1783: in single-key mode every key in `mfb man io readKey`'s table reaches
//! `io::readKey` — Ctrl+S, Ctrl+Q, Ctrl+V, Ctrl+O, Ctrl+R, Ctrl+T, Ctrl+Y, Ctrl+Z and
//! Ctrl+\ included — and Ctrl+C keeps the one documented exception: it stops the
//! program, at once, with the terminal restored.
//!
//! The driver sets the pty up the way a shell does: the driver is the session leader
//! with the pty as its controlling terminal (`setsid` + `TIOCSCTTY`), and the program
//! runs in its own process group, made the foreground one (`tcsetpgrp`). So the line
//! discipline's signal characters are live exactly as under a shell — a pty that is
//! only the child's stdin never signals anybody, and a Ctrl+\ or Ctrl+Z test on one
//! passes whatever the termios says — and the pty outlives the program, so its
//! termios can be read after the exit.

#[path = "../common/mod.rs"]
mod common;
use common::*;
use std::process::Command;

/// Drive `exe` on a pty it owns as its controlling terminal: wait until single-key
/// mode is in (`ICANON` clear), write each piece 80 ms apart, wait for the exit, and
/// return what it printed followed by `STATUS <code>` (negative: the signal) and
/// `RESTORED <0|1>` (ECHO and ICANON back on once it is gone).
#[cfg(unix)]
fn run_with_controlling_pty(exe: &std::path::Path, pieces: &[&[u8]]) -> String {
    let script = r#"import fcntl, os, pty, select, signal, subprocess, sys, termios, time
pieces = [bytes.fromhex(p) for p in sys.argv[2:]]
master, slave = pty.openpty()
os.setsid()
fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
signal.signal(signal.SIGTTOU, signal.SIG_IGN)
probe = slave
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True, preexec_fn=lambda: os.setpgid(0, 0))
os.tcsetpgrp(slave, proc.pid)
out = b""
def drain(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([master], [], [], 0.01)
        if r:
            try:
                out += os.read(master, 4096)
            except OSError:
                return
deadline = time.time() + 10
while termios.tcgetattr(probe)[3] & termios.ICANON and time.time() < deadline:
    drain(0.005)
for data in pieces:
    drain(0.08)
    os.write(master, data)
deadline = time.time() + 10
while proc.poll() is None and time.time() < deadline:
    drain(0.05)
drain(0.1)
if proc.poll() is None:
    proc.kill()
    sys.stderr.write("timed out; saw %r\n" % out)
    sys.exit(124)
lflag = termios.tcgetattr(probe)[3]
restored = 1 if (lflag & termios.ECHO) and (lflag & termios.ICANON) else 0
os.close(probe)
sys.stdout.buffer.write(out + b"\nSTATUS %d\nRESTORED %d\n" % (proc.returncode, restored))
"#;
    let mut command = Command::new("python3");
    command.arg("-c").arg(script).arg(exe);
    for bytes in pieces {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        command.arg(hex);
    }
    let output = command.output().expect("run pty driver");
    assert!(
        output.status.success(),
        "pty run failed ({:?}): {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// The keys the line discipline owns when its extensions, flow control and signal
/// characters are on, and what `io::readKey` must report for each: `Unicode`, the
/// letter or punctuation as hex, with `ctrl`.
const CONTROL_KEYS: [(u8, &str); 9] = [
    (0x13, "73"), // Ctrl+S: IXON STOP
    (0x11, "71"), // Ctrl+Q: IXON START
    (0x16, "76"), // Ctrl+V: IEXTEN LNEXT
    (0x0F, "6f"), // Ctrl+O: IEXTEN DISCARD (macOS)
    (0x12, "72"), // Ctrl+R: IEXTEN REPRINT
    (0x14, "74"), // Ctrl+T: STATUS (macOS)
    (0x19, "79"), // Ctrl+Y: DSUSP (macOS)
    (0x1A, "7a"), // Ctrl+Z: SUSP
    (0x1C, "5c"), // Ctrl+\: QUIT
];

/// `READS` keys, then one line per key: `name grapheme-hex ctrl`. With `TERM_ON`
/// set, the keys are read under `term::on` and printed after `term::off`.
fn key_reader(name: &str, term_on: bool) -> std::path::PathBuf {
    let source = r#"
IMPORT encoding
IMPORT io
IMPORT strings
IMPORT term

FUNC main AS Integer
  IF TERM_ON THEN
    term::on()
  END IF
  MUT lines AS String = ""
  MUT n AS Integer = 0
  WHILE n < READS
    LET k AS io::Key = io::readKey(5000)
    MUT c AS String = "0"
    IF k.ctrl THEN
      c = "1"
    END IF
    lines = lines & toString(k.key) & " " & encoding::hexEncode(strings::toBytes(k.grapheme)) & " " & c & "\n"
    n = n + 1
  END WHILE
  IF TERM_ON THEN
    term::off()
  END IF
  io::write(lines)
  RETURN 0
END FUNC
"#
    .replace("READS", &(CONTROL_KEYS.len() + 1).to_string())
    .replace("TERM_ON", if term_on { "TRUE" } else { "FALSE" });
    build_project(&temp_project(name, &source))
}

#[cfg(unix)]
fn assert_every_control_key_arrives(name: &str, term_on: bool) {
    let exe = key_reader(name, term_on);
    let mut pieces: Vec<&[u8]> = CONTROL_KEYS
        .iter()
        .map(|(b, _)| std::slice::from_ref(b))
        .collect();
    pieces.push(b"x");
    let out = run_with_controlling_pty(&exe, &pieces);
    let mut want = String::new();
    for (_, hex) in CONTROL_KEYS {
        want.push_str(&format!("Unicode {hex} 1\n"));
    }
    want.push_str("Unicode 78 0\n");
    assert!(out.contains(&want), "want\n{want}in\n{out}");
    assert!(
        out.contains("STATUS 0\n"),
        "the program did not exit 0:\n{out}"
    );
    assert!(
        out.contains("RESTORED 1\n"),
        "the terminal was left raw:\n{out}"
    );
}

#[cfg(unix)]
#[test]
fn every_documented_ctrl_key_reaches_read_key() {
    assert_every_control_key_arrives("rt_ctrl_keys_read_key", false);
}

#[cfg(unix)]
#[test]
fn every_documented_ctrl_key_reaches_read_key_under_term_on() {
    assert_every_control_key_arrives("rt_ctrl_keys_term_on", true);
}

/// The documented exception, unchanged: Ctrl+C stops a program in single-key mode at
/// once — here one in `term::on` that is not reading at all — with the status the
/// SIGINT handler gives (130) and the terminal restored.
#[cfg(unix)]
#[test]
fn ctrl_c_in_single_key_mode_still_stops_the_program_at_once() {
    let exe = build_project(&temp_project(
        "rt_ctrl_c_single_key",
        r#"
IMPORT os
IMPORT term

FUNC main AS Integer
  term::on()
  MUT n AS Integer = 0
  WHILE n < 100
    os::sleep(50)
    n = n + 1
  END WHILE
  term::off()
  RETURN 7
END FUNC
"#,
    ));
    let started = std::time::Instant::now();
    let out = run_with_controlling_pty(&exe, &[b"\x03"]);
    assert!(
        out.contains("STATUS 130\n"),
        "Ctrl+C did not stop the program:\n{out}"
    );
    assert!(
        out.contains("RESTORED 1\n"),
        "the terminal was left raw:\n{out}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "Ctrl+C waited for the program instead of stopping it ({:?})",
        started.elapsed()
    );
}
