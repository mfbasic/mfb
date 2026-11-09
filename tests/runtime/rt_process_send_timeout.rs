//! `process::send`/`process::sendBytes`'s `timeoutMs` follows the timeout convention
//! (spec `language builtin-functions` §18.4; owner ruling 2026-11-09, bug-1306): a
//! negative value raises `ErrInvalidArgument`.
//!
//! Before bug-1306 the Unix helper handed the 64-bit value straight to `poll(2)`, so a
//! negative value waited with no deadline, and the Windows helper ignored the argument
//! entirely: `send(p, "x", -1)` wrote and returned on both.

#[path = "../common/mod.rs"]
mod common;

/// Build and run `main`'s `body`, with `extra` functions after it, and return the
/// non-empty output lines.
fn run(name: &str, body: &str, extra: &str) -> Vec<String> {
    let source = format!(
        r#"IMPORT errorCode
IMPORT io
IMPORT process

FUNC main() AS Nothing
{body}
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

#[test]
fn negative_timeout_raises_invalid_argument() {
    let lines = run(
        "bug1306_send_negative",
        r#"  RES p = process::spawn(["cat"])
  io::print(trySend(p, FALSE))
  io::print(trySend(p, TRUE))
  process::closeInput(p)
  LET code AS Integer = process::waitFor(p)"#,
        r#"
FUNC trySend(p AS process::Process, bytes AS Boolean) AS String
  IF bytes THEN
    process::sendBytes(p, [toByte(65)], -1)
  ELSE
    process::send(p, "x", -1)
  END IF
  RETURN "sent"
  TRAP(err)
    RETURN "invalid=" & toString(err.code = errorCode::ErrInvalidArgument)
  END TRAP
END FUNC
"#,
    );
    assert_eq!(
        lines,
        vec!["invalid=TRUE", "invalid=TRUE"],
        "a negative timeoutMs raises ErrInvalidArgument on send and sendBytes"
    );
}
