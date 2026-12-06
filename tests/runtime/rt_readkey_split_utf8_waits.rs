//! bug-1787: a multi-byte UTF-8 key whose bytes reach the terminal further apart than
//! the 25 ms escape delay is one key, not a dropped one. The delay is for an Escape
//! and for a base character a combining mark may follow; half a character is not
//! ambiguous, and `io::readKey` waits for the rest of it for as long as the call
//! allows. The driver writes the pieces to a pty, as a slow link or a multiplexer
//! hands them over.

#[path = "../common/mod.rs"]
mod common;
use common::*;
use std::process::Command;

/// Run `exe` on a pty and write each `(pause in ms before it, bytes)`; the output is
/// everything the program printed, CR LF as LF.
#[cfg(unix)]
fn run_with_pieces(exe: &std::path::Path, pieces: &[(u64, &[u8])]) -> String {
    let script = r#"import os, pty, select, subprocess, sys, termios, time
master, slave = pty.openpty()
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True)
out = b""
def drain(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([master], [], [], 0.002)
        if r:
            try:
                out += os.read(master, 4096)
            except OSError:
                return
deadline = time.time() + 10
while termios.tcgetattr(slave)[3] & termios.ICANON and time.time() < deadline:
    drain(0.005)
args = sys.argv[2:]
for i in range(0, len(args), 2):
    drain(int(args[i]) / 1000)
    os.write(master, bytes.fromhex(args[i + 1]))
end = time.time() + 15
while proc.poll() is None and time.time() < end:
    drain(0.05)
drain(0.1)
if proc.poll() is None:
    proc.kill()
    sys.stderr.write("timed out; saw %r\n" % out)
    sys.exit(124)
sys.stdout.buffer.write(out)
"#;
    let mut command = Command::new("python3");
    command.arg("-c").arg(script).arg(exe);
    for (pause, bytes) in pieces {
        command.arg(pause.to_string());
        command.arg(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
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

#[cfg(unix)]
fn key_printer(name: &str) -> std::path::PathBuf {
    build_project(&temp_project(
        name,
        r#"
IMPORT io

FUNC main AS Integer
  WHILE TRUE
    LET k AS io::Key = io::readKey(5000) TRAP(e)
      io::print("ERR " & toString(e.code))
      RETURN 1
    END TRAP
    io::print("g=[" & k.grapheme & "]")
    IF k.grapheme = "q" THEN
      RETURN 0
    END IF
  END WHILE
  RETURN 0
END FUNC
"#,
    ))
}

#[cfg(unix)]
#[test]
fn a_character_split_past_the_escape_delay_is_read_whole() {
    let exe = key_printer("rt_readkey_split_utf8");
    // Each character in two pieces, then in three, the gaps well past 25 ms; `q`
    // ends the program.
    let out = run_with_pieces(
        &exe,
        &[
            (800, b"\xe6"),
            (80, b"\x97\xa5"),
            (80, b"\xf0\x9f"),
            (80, b"\x98"),
            (150, b"\x80"),
            (80, b"q"),
        ],
    );
    assert!(
        out.contains("g=[日]\ng=[😀]\ng=[q]\n"),
        "the split characters were lost:\n{out}"
    );
}

/// The delay still decides an Escape, and an Escape is not held up by a character
/// that starts after it.
#[cfg(unix)]
#[test]
fn a_lone_escape_is_still_reported_after_the_delay() {
    let exe = key_printer("rt_readkey_split_utf8_escape");
    let out = run_with_pieces(&exe, &[(800, b"\x1b"), (300, b"q")]);
    assert!(
        out.contains("g=[\u{1b}]\ng=[q]\n"),
        "the Escape key was not reported on its own:\n{out}"
    );
}
