//! `process::poll`'s `timeoutMs` follows the timeout convention (spec `language
//! builtin-functions` §18.4; owner ruling 2026-11-09, bug-1127/bug-1306/bug-1450) on
//! every host: omitted waits with no deadline, a negative value raises
//! `ErrInvalidArgument`, and a positive value too large for a C `int` still waits.
//!
//! bug-1127: the Windows path computed `deadline = GetTickCount64() + ms`
//! unconditionally, and the Unix path handed a negative value to `poll(2)` as an
//! infinite wait, so the two hosts disagreed and neither followed §18.4.
//! bug-1450: the Unix path handed the 64-bit value to `poll(2)`'s `int` argument, so
//! `2^32 + 50` waited 50 ms; the Windows deadline sum overflowed.
//!
//! The child here is silent for about a second, then writes one line. These are the
//! Windows-row tests too: run on Windows (box 206) they cover the `PeekNamedPipe`
//! loop's deadline.

#[path = "../common/mod.rs"]
mod common;

/// A child that is silent for about a second, then writes one line.
fn late_child() -> &'static str {
    if cfg!(windows) {
        "ping -n 2 127.0.0.1 >nul & echo late"
    } else {
        "sleep 1; echo late"
    }
}

/// Build and run `body` (statements inside `main`, with `p` the late child) with the
/// functions in `extra` after `main`, and return its non-empty output lines.
/// `process::receive` returns the line with its
/// trailing newline, so printing it adds an empty line; only the rest is protocol.
fn run(name: &str, body: &str, extra: &str) -> Vec<String> {
    let late = late_child();
    let source = format!(
        r#"IMPORT datetime
IMPORT errorCode
IMPORT io
IMPORT process

FUNC main() AS Nothing
  RES p = process::shell("{late}")
  LET started AS Integer = datetime::monotonicNanos()
{body}
  LET code = process::waitFor(p)
END FUNC
{extra}"#
    );
    let project = common::temp_project(name, &source);
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = std::fs::remove_dir_all(&project);
    output
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// The lines a poll that waited for the late line prints.
const WAITED: &str = r#"  LET waitedMs AS Integer = (datetime::monotonicNanos() - started) / 1000000
  io::print("ready=" & toString(ready))
  io::print("waited=" & toString(waitedMs >= 500))
  IF ready THEN io::print("line=" & process::receive(p))"#;

#[test]
fn omitted_timeout_waits_for_late_output() {
    let lines = run(
        "bug1127_poll_omitted",
        &format!("  LET ready AS Boolean = process::poll(p)\n{WAITED}"),
        "",
    );
    assert_eq!(
        lines,
        vec!["ready=TRUE", "waited=TRUE", "line=late"],
        "poll(p) with no timeoutMs waits with no deadline for the child's late line"
    );
}

#[test]
fn omitted_timeout_with_stream_waits_for_late_output() {
    let lines = run(
        "bug1127_poll_from_omitted",
        &format!("  LET ready AS Boolean = process::poll(p, process::Stream.StdOut)\n{WAITED}"),
        "",
    );
    assert_eq!(
        lines,
        vec!["ready=TRUE", "waited=TRUE", "line=late"],
        "poll(p, Stream.StdOut) with no timeoutMs waits with no deadline"
    );
}

#[test]
fn negative_timeout_raises_invalid_argument() {
    let lines = run(
        "bug1127_poll_negative",
        "  io::print(probe(p, FALSE))\n  io::print(probe(p, TRUE))",
        r#"
FUNC probe(p AS process::Process, withStream AS Boolean) AS String
  MUT ready AS Boolean = FALSE
  IF withStream THEN
    ready = process::poll(p, process::Stream.StdOut, -1)
  ELSE
    ready = process::poll(p, -1)
  END IF
  RETURN "returned=" & toString(ready)
  TRAP(err)
    RETURN "invalid=" & toString(err.code = errorCode::ErrInvalidArgument)
  END TRAP
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec!["invalid=TRUE", "invalid=TRUE"],
        "a negative timeoutMs raises ErrInvalidArgument on both poll forms"
    );
}

#[test]
fn timeout_above_c_int_waits_for_late_output() {
    // bug-1450: 2^32 + 50. Through poll(2)'s `int` it read as 50 ms.
    let lines = run(
        "bug1450_poll_huge",
        &format!("  LET ready AS Boolean = process::poll(p, 4294967346)\n{WAITED}"),
        "",
    );
    assert_eq!(
        lines,
        vec!["ready=TRUE", "waited=TRUE", "line=late"],
        "a timeoutMs above 2147483647 is clamped, not truncated"
    );
}
