//! bug-901: the main thread is subscribed to the stdin broadcast log at program
//! entry whenever the module uses a stdin builtin (`mfb spec threading
//! os-integration` § Standard Input Broadcast), so the first user code that runs
//! — a module-level initializer included — can read stdin.
//!
//! Before the fix the entry sequence subscribed the main thread AFTER the global
//! initializer, so `LET FIRST AS String = io::readLine()` failed at startup with
//! `ErrInvalidContext` (7-705-0019) and exit 255 in a program that never names
//! `thread::`.

#[path = "../common/mod.rs"]
mod common;
use common::*;
use std::process::Command;

/// The bug document's repro: the global initializer reads the first line, `main`
/// the second.
#[test]
fn a_global_initializer_reads_stdin_on_the_main_thread() {
    let exe = build_project(&temp_project(
        "rt_global_init_reads_stdin",
        r#"IMPORT io

LET FIRST AS String = io::readLine()

FUNC main AS Integer
  io::print("first=[" & FIRST & "]")
  LET second AS String = io::readLine()
  io::print("second=[" & second & "]")
  RETURN 0
END FUNC
"#,
    ));
    assert_eq!(
        run_with_stdin(&exe, b"one\ntwo\n"),
        "first=[one]\nsecond=[two]\n"
    );
}

/// The subscription moved ahead of the initializers, past the point where the
/// entry parks argc/argv: an arg-accepting entry still receives its arguments.
#[test]
fn a_global_initializer_reads_stdin_and_main_still_gets_its_arguments() {
    let exe = build_project(&temp_project(
        "rt_global_init_reads_stdin_args",
        r#"IMPORT io

LET FIRST AS String = io::readLine()

FUNC main(args AS List OF String) AS Integer
  io::print("first=[" & FIRST & "] args=" & toString(len(args)))
  FOR EACH a IN args
    IF a = "alpha" OR a = "beta" THEN
      io::print("arg=[" & a & "]")
    END IF
  NEXT
  RETURN 0
END FUNC
"#,
    ));
    let mut child = Command::new(&exe)
        .args(["alpha", "beta"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn executable");
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("stdin pipe");
        stdin.write_all(b"one\n").expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait for executable");
    assert!(
        output.status.success(),
        "program failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "first=[one] args=3\narg=[alpha]\narg=[beta]\n"
    );
}
