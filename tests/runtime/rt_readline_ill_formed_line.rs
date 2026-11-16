//! bug-891: `io::readLine` / `io::input` consume a whole ill-formed line and raise
//! `ErrEncoding` once; the next call starts at the next line (as `fs::readLine` does).
//! Before the fix the error fired at the bad byte and the tail of the line came back
//! as a separate, error-free line (and a bad byte before the LF produced a phantom
//! empty line, one error per bad byte).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::{build_project, run_pty_prompt_interaction_echo_off, run_with_stdin, temp_project};

const READ_LINE: &str = "IMPORT io\n\nFUNC one() AS Boolean\n  io::print(\"[\" & io::readLine() & \"]\")\n  RETURN TRUE\n  TRAP(err)\n    io::print(\"ERR \" & toString(err.code))\n    RETURN err.code <> 77020003\n  END TRAP\nEND FUNC\n\nFUNC main AS Integer\n  WHILE one()\n  END WHILE\n  RETURN 0\nEND FUNC\n";

const INPUT: &str = "IMPORT io\n\nFUNC one() AS Boolean\n  io::print(\"[\" & io::input(\"\") & \"]\")\n  RETURN TRUE\n  TRAP(err)\n    io::print(\"ERR \" & toString(err.code))\n    RETURN err.code <> 77020003\n  END TRAP\nEND FUNC\n\nFUNC main AS Integer\n  WHILE one()\n  END WHILE\n  RETURN 0\nEND FUNC\n";

fn lines(out: &str) -> Vec<&str> {
    out.lines().collect()
}

fn check(name: &str, source: &str) {
    let exe = build_project(&temp_project(name, source));
    let out = run_with_stdin(&exe, b"ok\nab\xffcd\nnext\n");
    assert_eq!(
        lines(&out),
        ["[ok]", "ERR 77020004", "[next]", "ERR 77020003"],
        "{name}: tail of the bad line must not come back as a line"
    );
    let out = run_with_stdin(&exe, b"\xc0\xaf\nx\n");
    assert_eq!(
        lines(&out),
        ["ERR 77020004", "[x]", "ERR 77020003"],
        "{name}: one error per bad line, no phantom empty line"
    );
    // A sequence cut short by the LF, a bad line at end of input, and a lead byte
    // that a bad continuation byte starts afresh.
    let out = run_with_stdin(&exe, b"a\xe2\n\xe2\x82\xac\nz\xff");
    assert_eq!(
        lines(&out),
        ["ERR 77020004", "[\u{20ac}]", "ERR 77020004", "ERR 77020003"],
        "{name}: truncated sequence, valid scalar line, final bad line"
    );
}

#[test]
fn read_line_consumes_the_whole_ill_formed_line() {
    check("readline_ill_formed", READ_LINE);
}

#[test]
fn input_consumes_the_whole_ill_formed_line() {
    check("input_ill_formed", INPUT);
}

/// bug-1633: a timed line read that runs out gives the part line back, and an
/// ill-formed byte in it is part of what is given back. Two 300 ms reads time out
/// while the writer holds the line, then a 5 s read completes it.
const TIMED: &str = "IMPORT io\nIMPORT errorCode\n\nFUNC rl(t AS Integer) AS String\n  LET s AS String = io::readLine(t) TRAP(e)\n    IF e.code = errorCode::ErrTimeout THEN\n      RETURN \"<TIMEOUT>\"\n    END IF\n    RETURN \"<err \" & toString(e.code) & \">\"\n  END TRAP\n  RETURN \"[\" & s & \"]\"\nEND FUNC\n\nFUNC main() AS Integer\n  io::print(rl(300))\n  io::print(rl(300))\n  io::print(rl(5000))\n  io::print(rl(5000))\n  RETURN 0\nEND FUNC\n";

/// Run `exe`, write `first`, wait past both short timeouts, then write `rest`.
fn run_split(exe: &std::path::Path, first: &[u8], rest: &[u8]) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the probe");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(first).expect("write the part line");
    stdin.flush().expect("flush");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    stdin.write_all(rest).expect("write the rest");
    drop(stdin);
    let out = child.wait_with_output().expect("wait for the probe");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn read_line_keeps_an_ill_formed_byte_across_a_timeout() {
    let exe = build_project(&temp_project("readline_bad_across_timeout", TIMED));
    let out = run_split(&exe, b"ba\xff", b"d\nok\n");
    assert_eq!(
        lines(&out),
        ["<TIMEOUT>", "<TIMEOUT>", "<err 77020004>", "[ok]"],
        "the bad byte read before the timeout must still make the line bad"
    );
    // A bad continuation that restarts the sequence, before the timeout.
    let out = run_split(&exe, b"b\xc3a", b"d\nok\n");
    assert_eq!(
        lines(&out),
        ["<TIMEOUT>", "<TIMEOUT>", "<err 77020004>", "[ok]"],
        "a broken sequence before the timeout"
    );
    // A valid sequence split across the timeout still comes back whole.
    let out = run_split(&exe, b"ba\xc3", b"\xa9d\nok\n");
    assert_eq!(
        lines(&out),
        ["<TIMEOUT>", "<TIMEOUT>", "[ba\u{e9}d]", "[ok]"],
        "a split valid sequence"
    );
}

#[test]
fn input_keeps_an_ill_formed_byte_across_a_timeout() {
    let source = TIMED.replace("io::readLine(t)", "io::input(\"\", t)");
    let exe = build_project(&temp_project("input_bad_across_timeout", &source));
    let out = run_split(&exe, b"ba\xff", b"d\nok\n");
    assert_eq!(
        lines(&out),
        ["<TIMEOUT>", "<TIMEOUT>", "<err 77020004>", "[ok]"],
        "io::input shares the line reader's give-back"
    );
}

/// Keystrokes: a terminal's VEOF (Ctrl+D) hands the line discipline's part line
/// over without its LF, so the keystroke reader times out holding it.
#[test]
fn read_line_on_a_terminal_keeps_an_ill_formed_byte_across_a_timeout() {
    let source = TIMED.replace(
        "FUNC main() AS Integer\n",
        "FUNC main() AS Integer\n  io::write(\"go> \")\n",
    );
    let exe = build_project(&temp_project("readline_bad_across_timeout_pty", &source));
    let output = std::process::Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(
            r#"import os, pty, select, subprocess, sys, termios, time
master, slave = pty.openpty()
probe = os.dup(slave)
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True)
os.close(slave)
seen = b""
def drain(seconds):
    global seen
    end = time.time() + seconds
    while time.time() < end:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                data = os.read(master, 4096)
            except OSError:
                return
            seen += data
deadline = time.time() + 10.0
while b"go> " not in seen and time.time() < deadline:
    drain(0.05)
while termios.tcgetattr(probe)[3] & termios.ECHO and time.time() < deadline:
    time.sleep(0.001)
os.write(master, b"ba\xff\x04")
drain(1.5)
os.write(master, b"d\nok\n")
while proc.poll() is None and time.time() < deadline + 10.0:
    drain(0.1)
drain(0.2)
sys.stdout.buffer.write(seen)"#,
        )
        .arg(&exe)
        .output()
        .expect("run the pty driver");
    let transcript = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert!(
        transcript.contains("<TIMEOUT>\n<TIMEOUT>\n<err 77020004>\n[ok]\n"),
        "terminal source: {transcript:?}"
    );
}

/// The given-back bytes are exactly the bytes read: a raw reader after the
/// timeout sees the ill-formed byte where it was.
#[test]
fn a_timed_out_line_gives_back_its_ill_formed_byte_to_a_raw_reader() {
    let source = "IMPORT io\n\nFUNC main() AS Integer\n  LET s AS String = io::readLine(300) TRAP(e)\n    io::print(\"timeout \" & toString(e.code))\n    RECOVER \"\"\n  END TRAP\n  io::print(toString(toInteger(io::readRaw())))\n  io::print(toString(toInteger(io::readRaw())))\n  io::print(toString(toInteger(io::readRaw())))\n  io::print(toString(toInteger(io::readRaw())))\n  RETURN 0\nEND FUNC\n";
    let exe = build_project(&temp_project("readline_bad_give_back_raw", source));
    let out = run_split(&exe, b"a\xff", b"z\n");
    assert_eq!(
        lines(&out),
        ["timeout 77050008", "97", "255", "122", "10"],
        "the give-back must hold the ill-formed byte"
    );
}

#[test]
fn read_line_on_a_terminal_consumes_the_whole_ill_formed_line() {
    let source = "IMPORT io\n\nFUNC one() AS Boolean\n  io::print(\"[\" & io::readLine() & \"]\")\n  RETURN TRUE\n  TRAP(err)\n    io::print(\"ERR \" & toString(err.code))\n    RETURN err.code <> 77020003\n  END TRAP\nEND FUNC\n\nFUNC main AS Integer\n  io::write(\"go> \")\n  IF one() THEN\n    io::write(\"\")\n  END IF\n  IF one() THEN\n    io::write(\"\")\n  END IF\n  RETURN 0\nEND FUNC\n";
    let exe = build_project(&temp_project("readline_ill_formed_pty", source));
    let transcript = run_pty_prompt_interaction_echo_off(&exe, "go> ", b"ab\xffcd\nnext\n");
    let normalized = transcript.replace("\r\n", "\n");
    assert!(
        normalized.contains("ERR 77020004\n[next]\n"),
        "terminal source: {normalized:?}"
    );
    assert!(
        !normalized.contains("[cd]"),
        "terminal source: {normalized:?}"
    );
}
