//! `thread::poll`'s `timeoutMs` follows the timeout convention (spec `language
//! builtin-functions` §18.4; owner ruling 2026-11-09, bug-1306): it is an optional
//! trailing parameter, omitted waits with no deadline, and a negative value raises
//! `ErrInvalidArgument`.
//!
//! Before bug-1306 the parameter was a required `ms` (§18.4 carried a parenthetical
//! exception for it), so `thread::poll(t)` did not compile.

#[path = "../common/mod.rs"]
mod common;

/// Build and run a program whose worker sleeps `delay_ms`, then sends `"late"` when
/// `send` is true, and whose `main` runs `body` with `t` the started thread. Returns
/// the non-empty output lines.
fn run(name: &str, send: bool, body: &str) -> Vec<String> {
    let send_line = if send {
        "  thread::send(worker, \"late\")\n"
    } else {
        ""
    };
    let source = format!(
        r#"IMPORT datetime
IMPORT errorCode
IMPORT io
IMPORT os
IMPORT thread

ISOLATED FUNC lateSender(worker AS ThreadWorker OF String TO Integer, delayMs AS Integer) AS Integer
  os::sleep(delayMs)
{send_line}  RETURN 0
END FUNC

FUNC main() AS Nothing
  RES t AS Thread OF String TO Integer = thread::start(lateSender, 1000)
  LET started AS Integer = datetime::monotonicNanos()
{body}
  LET code AS Integer = thread::waitFor(t)
END FUNC

FUNC probe(t AS Thread OF String TO Integer) AS String
  LET ready AS Boolean = thread::poll(t, -1)
  RETURN "returned=" & toString(ready)
  TRAP(err)
    RETURN "invalid=" & toString(err.code = errorCode::ErrInvalidArgument)
  END TRAP
END FUNC
"#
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

const WAITED: &str = r#"  LET waitedMs AS Integer = (datetime::monotonicNanos() - started) / 1000000
  io::print("ready=" & toString(ready))
  io::print("waited=" & toString(waitedMs >= 500))"#;

#[test]
fn omitted_timeout_waits_for_a_late_message() {
    let lines = run(
        "bug1306_thread_poll_omitted",
        true,
        &format!(
            "  LET ready AS Boolean = thread::poll(t)\n{WAITED}\n  \
             IF ready THEN io::print(\"message=\" & thread::receive(t))"
        ),
    );
    assert_eq!(
        lines,
        vec!["ready=TRUE", "waited=TRUE", "message=late"],
        "thread::poll(t) with no timeoutMs waits with no deadline for the message"
    );
}

#[test]
fn omitted_timeout_answers_false_when_the_worker_finishes_silent() {
    let lines = run(
        "bug1306_thread_poll_silent",
        false,
        &format!("  LET ready AS Boolean = thread::poll(t)\n{WAITED}"),
    );
    assert_eq!(
        lines,
        vec!["ready=FALSE", "waited=TRUE"],
        "an unbounded thread::poll ends with FALSE when the worker finishes without sending"
    );
}

#[test]
fn negative_timeout_raises_invalid_argument() {
    let lines = run(
        "bug1306_thread_poll_negative",
        false,
        "  io::print(probe(t))",
    );
    assert_eq!(lines, vec!["invalid=TRUE"], "thread::poll(t, -1)");
}
