//! bug-1127: `process::poll` with a negative `ms` waits with no deadline, until the
//! stream is readable or the child exits (`mfb man process poll`), on every host.
//!
//! The Unix path hands the value to `poll(2)`, whose negative timeout is infinite.
//! The Windows path computed `deadline = GetTickCount64() + ms` unconditionally, so a
//! negative value was a deadline already past: one immediate check, `FALSE`, and
//! the late line unread. The child here writes after about a second; the poll must
//! wait for it and report `TRUE`.
//!
//! This is the Windows-row test: on macOS and Linux it guards the Unix half, and run
//! on Windows (box 206) it is the regression test for the deadline.

#[path = "../common/mod.rs"]
mod common;

#[test]
fn negative_timeout_waits_for_late_output() {
    // A child that is silent for about a second, then writes one line.
    let late = if cfg!(windows) {
        "ping -n 2 127.0.0.1 >nul & echo late"
    } else {
        "sleep 1; echo late"
    };
    let source = format!(
        r#"IMPORT datetime
IMPORT io
IMPORT process

FUNC main() AS Nothing
  RES p = process::shell("{late}")
  LET started AS Integer = datetime::monotonicNanos()
  LET ready AS Boolean = process::poll(p, -1)
  LET waitedMs AS Integer = (datetime::monotonicNanos() - started) / 1000000
  io::print("ready=" & toString(ready))
  io::print("waited=" & toString(waitedMs >= 500))
  IF ready THEN io::print("line=" & process::receive(p))
  LET code = process::waitFor(p)
END FUNC
"#
    );
    let project = common::temp_project("bug1127_poll_unbounded", &source);
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = std::fs::remove_dir_all(&project);
    // `process::receive` returns the line with its trailing newline, so printing it
    // adds an empty line; only the non-empty lines are the protocol.
    let lines: Vec<String> = output
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(
        lines,
        vec!["ready=TRUE", "waited=TRUE", "line=late"],
        "poll(p, -1) waits with no deadline for the child's late line"
    );
}
