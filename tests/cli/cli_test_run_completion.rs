//! `mfb test` reports a run that did not finish (bug-1745, bug-1686).
//!
//! A run is complete only if the driver printed its `Tests: <n>  Pass: <n>  Fail: <n>`
//! summary line. A program that ends without it — a case calling `os::exit`, or death
//! by a signal — is an error that names how the program ended and the case that was
//! running, and `mfb test` exits non-zero. These cases drive the real CLI because the
//! classification lives in the host-run path, which only a real run reaches.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::fs;
use std::process::Command;

fn run_test(source: &str, name: &str) -> (Option<i32>, String, String) {
    let project = temp_project(name, source);
    let output = Command::new(mfb_exe())
        .arg("test")
        .arg(&project)
        .output()
        .expect("run mfb test");
    let _ = fs::remove_dir_all(&project);
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn a_case_that_exits_zero_does_not_pass_the_run() {
    let (code, stdout, stderr) = run_test(
        r#"IMPORT os

FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "passes"
      expectInteger(1, 1)
    END TCASE
    TCASE "exit"
      os::exit(0)
    END TCASE
    TCASE "would fail"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
"#,
        "run_exit_zero",
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("[P] passes"), "{stdout}");
    assert!(!stdout.contains("Tests:"), "{stdout}");
    assert!(
        stderr.contains(
            "error: the test program exited (status 0) during case \"exit\" before the run finished"
        ),
        "{stderr}"
    );
}

#[test]
fn a_case_that_exits_nonzero_names_the_status_and_the_case() {
    let (code, stdout, stderr) = run_test(
        r#"IMPORT os

FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "first"
      expectInteger(1, 1)
    END TCASE
    TCASE "leaves with three"
      os::exit(3)
    END TCASE
  END TGROUP
END TESTING
"#,
        "run_exit_three",
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stderr.contains(
            "error: the test program exited (status 3) during case \"leaves with three\" before the run finished"
        ),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_case_killed_by_a_signal_names_the_signal_and_the_case() {
    let (code, stdout, stderr) = run_test(
        r#"IMPORT io
IMPORT os
IMPORT process

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "crash"
    TCASE "first"
      expectInteger(1, 1)
    END TCASE
    TCASE "dies by SIGSEGV"
      RES p AS process::Process = process::shell("kill -SEGV " & toString(os::pid()))
      LET c AS Integer = process::waitFor(p)
      os::sleep(1000)
    END TCASE
    TCASE "later"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
"#,
        "run_signal",
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("[P] first"), "{stdout}");
    assert!(
        stderr.contains(
            "error: the test program was killed by signal 11 (SIGSEGV) during case \"dies by SIGSEGV\""
        ),
        "{stderr}"
    );
}

/// A suite that finishes keeps its output and its exit status: the failing case is
/// reported in the tree, the summary prints, nothing is added on stderr.
#[test]
fn a_finished_run_with_a_failing_case_is_unchanged() {
    let (code, stdout, stderr) = run_test(
        r#"FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "passes"
      expectInteger(1, 1)
    END TCASE
    TCASE "fails"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
"#,
        "run_finished_failing",
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("Tests: 2  Pass: 1  Fail: 1"), "{stdout}");
    assert!(!stderr.contains("error:"), "{stderr}");
}

#[test]
fn a_finished_passing_run_exits_zero() {
    let (code, stdout, stderr) = run_test(
        r#"FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "passes"
      expectInteger(1, 1)
    END TCASE
  END TGROUP
END TESTING
"#,
        "run_finished_passing",
    );
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("Tests: 1  Pass: 1  Fail: 0"), "{stdout}");
}
