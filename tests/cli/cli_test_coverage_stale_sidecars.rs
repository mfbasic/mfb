//! `mfb test --coverage` never reads another run's counts (bug-1744).
//!
//! The run writes `coverage.covdata` / `coverage.covfail` when the driver finishes. A
//! run that ends before the dump (a case calling `os::exit`) wrote nothing, so a file
//! left by an earlier build belongs to a different slot map and must not be folded into
//! `coverage.html`.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::fs;
use std::process::Command;

const PASSING: &str = r#"FUNC main() AS Integer
  RETURN 0
END FUNC

TESTING
  TGROUP "g"
    TCASE "passes"
      expectInteger(1, 1)
    END TCASE
  END TGROUP
END TESTING
"#;

const EXITS_EARLY: &str = r#"IMPORT os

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
  END TGROUP
END TESTING
"#;

fn coverage_run(project: &std::path::Path) -> (Option<i32>, String, String) {
    let output = Command::new(mfb_exe())
        .arg("test")
        .arg("--coverage")
        .arg(project)
        .output()
        .expect("run mfb test --coverage");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn a_run_that_ends_before_the_dump_does_not_read_the_previous_runs_counts() {
    let project = temp_project("cov_stale", PASSING);
    let (code, stdout, stderr) = coverage_run(&project);
    assert_eq!(code, Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("Wrote coverage report"), "{stdout}");
    assert!(project.join("coverage.covdata").is_file());
    let _ = fs::remove_file(project.join("coverage.html"));

    // The same project now has a case that ends the process before the dump.
    fs::write(project.join("src/main.mfb"), EXITS_EARLY).expect("rewrite source");
    let (code, stdout, stderr) = coverage_run(&project);
    assert_eq!(code, Some(1), "{stdout}\n{stderr}");
    assert!(
        stderr.contains("warning: the test run wrote no coverage data"),
        "{stderr}"
    );
    assert!(!stdout.contains("Wrote coverage report"), "{stdout}");
    assert!(!project.join("coverage.html").exists());
    assert!(!project.join("coverage.covdata").exists());
    assert!(!project.join("coverage.covfail").exists());
    let _ = fs::remove_dir_all(&project);
}

#[test]
fn a_planted_covdata_is_removed_before_the_run() {
    let project = temp_project("cov_planted", EXITS_EARLY);
    fs::write(project.join("coverage.covdata"), "7\n7\n7\n").expect("plant covdata");
    fs::write(project.join("coverage.covfail"), "src/main.mfb:1\n").expect("plant covfail");
    let (_, stdout, stderr) = coverage_run(&project);
    assert!(!stdout.contains("Wrote coverage report"), "{stdout}");
    assert!(stderr.contains("wrote no coverage data"), "{stderr}");
    assert!(!project.join("coverage.covdata").exists());
    assert!(!project.join("coverage.covfail").exists());
    let _ = fs::remove_dir_all(&project);
}

#[test]
fn a_run_that_reaches_the_dump_still_writes_the_report() {
    let project = temp_project("cov_normal", PASSING);
    let (code, stdout, stderr) = coverage_run(&project);
    assert_eq!(code, Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("Wrote coverage report"), "{stdout}");
    assert!(project.join("coverage.html").is_file());
    assert!(!stderr.contains("warning"), "{stderr}");
    let _ = fs::remove_dir_all(&project);
}
