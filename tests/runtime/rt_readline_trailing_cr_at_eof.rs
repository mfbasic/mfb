//! bug-1632: `io::readLine` / `io::input` drop a carriage return only when it ends a CRLF.
//! A final line that stops at end of input has no LF, so a CR it ends with is part of the
//! line (`fs::readLine` already returned it). Before the fix `abc\r` came back as `abc` and
//! `abc\r\r` as `abc\r`: the line finisher took "the last byte is CR" for "the line ended
//! in CRLF", and the LF it should have asked about is never stored.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::{build_project, run_with_stdin, temp_project};

/// One `readLine` (or `input`) per call, the line printed with its byte length and bracketed.
const READ_LINE: &str = "IMPORT io\nIMPORT errorCode\n\nFUNC one() AS String\n  LET s AS String = io::readLine() TRAP(e)\n    IF e.code = errorCode::ErrEndOfFile THEN\n      RETURN \"<EOF>\"\n    END IF\n    RETURN \"<err \" & toString(e.code) & \">\"\n  END TRAP\n  RETURN \"len=\" & toString(len(s)) & \" [\" & s & \"]\"\nEND FUNC\n\nFUNC main() AS Integer\n  io::print(one())\n  io::print(one())\n  RETURN 0\nEND FUNC\n";

/// What each reader returns for each stdin: the bytes, then the expected output.
const CASES: &[(&[u8], &str)] = &[
    // Unterminated: nothing may be removed.
    (b"abc\r", "len=4 [abc\r]\n<EOF>\n"),
    (b"abc\r\r", "len=5 [abc\r\r]\n<EOF>\n"),
    (b"\r", "len=1 [\r]\n<EOF>\n"),
    (b"abc", "len=3 [abc]\n<EOF>\n"),
    // Terminated: exactly the CR before the LF goes with it.
    (b"abc\r\n", "len=3 [abc]\n<EOF>\n"),
    (b"a\r\r\n", "len=2 [a\r]\n<EOF>\n"),
    (b"\r\n", "len=0 []\n<EOF>\n"),
    // A terminated line followed by an unterminated one that ends in a CR.
    (b"x\r\nabc\r", "len=1 [x]\nlen=4 [abc\r]\n"),
];

fn check(name: &str, source: &str) {
    let exe = build_project(&temp_project(name, source));
    for (stdin, want) in CASES {
        let got = run_with_stdin(&exe, stdin);
        assert_eq!(got, *want, "{name}: stdin {stdin:?}");
    }
}

#[test]
fn read_line_keeps_a_cr_that_ends_an_unterminated_line() {
    check("readline_cr_at_eof", READ_LINE);
}

#[test]
fn input_keeps_a_cr_that_ends_an_unterminated_line() {
    check(
        "input_cr_at_eof",
        &READ_LINE.replace("io::readLine()", "io::input(\"\")"),
    );
}

/// The CR arrives alone, after a pause, and then the input ends: still one unterminated line.
#[test]
fn read_line_keeps_a_cr_that_arrives_in_its_own_chunk() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let exe = build_project(&temp_project("readline_cr_own_chunk", READ_LINE));
    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn the probe");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(b"abc").expect("write the line");
    stdin.flush().expect("flush");
    std::thread::sleep(std::time::Duration::from_millis(300));
    stdin.write_all(b"\r").expect("write the CR");
    drop(stdin);
    let out = child.wait_with_output().expect("wait for the probe");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "len=4 [abc\r]\n<EOF>\n"
    );
}
