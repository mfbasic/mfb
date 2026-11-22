//! bug-1947: `mfb test` on a `"mode": "app"` project. The test driver is the
//! executable that runs, so it is always a console build, whatever the project's
//! shipped mode: it used to be built as the sealed `.app` bundle directory (macOS) and
//! the run died `Permission denied` before any case was reported. The project is still
//! an app project, so it may `IMPORT app` / `IMPORT canvas`.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::fs;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"IMPORT io
IMPORT app

FUNC add(a AS Integer, b AS Integer) AS Integer
  RETURN a + b
END FUNC

FUNC main() AS Nothing
  io::print(toString(add(1, 2)))
END FUNC

TESTING
  TGROUP "add"
    TCASE "add works"
      expectInteger(add(1, 2), 3)
    END TCASE
    TCASE "add is wrong"
      expectInteger(add(1, 2), CASE_WANTS)
    END TCASE
  END TGROUP
END TESTING
"#;

fn app_project(name: &str, wanted: &str) -> std::path::PathBuf {
    let project = temp_project(name, &SOURCE.replace("CASE_WANTS", wanted));
    let manifest = project.join("project.json");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replacen("\"kind\"", "\"mode\":\"app\",\"kind\"", 1),
    )
    .unwrap();
    project
}

fn mfb_test(project: &Path, extra: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(mfb_exe())
        .arg("test")
        .args(extra)
        .arg(project)
        .output()
        .expect("run mfb test");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn an_app_mode_project_runs_its_cases() {
    let project = app_project("bug1947_pass", "3");
    let (code, stdout, stderr) = mfb_test(&project, &[]);
    assert!(!stderr.contains("Permission denied"), "{stderr}");
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("[P] add works"), "{stdout}");
    assert!(stdout.contains("Tests: 2  Pass: 2  Fail: 0"), "{stdout}");
}

#[test]
fn an_app_mode_project_reports_a_failing_case() {
    let project = app_project("bug1947_fail", "4");
    let (code, stdout, stderr) = mfb_test(&project, &[]);
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("[F] add is wrong"), "{stdout}");
    assert!(stdout.contains("Tests: 2  Pass: 1  Fail: 1"), "{stdout}");
}

#[test]
fn an_app_mode_project_runs_under_coverage() {
    let project = app_project("bug1947_cov", "3");
    let (code, stdout, stderr) = mfb_test(&project, &["--coverage"]);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("Tests: 2  Pass: 2  Fail: 0"), "{stdout}");
}

/// The console test driver is private to `mfb test`: it never touches the project's
/// `build/`, so the shipped app artifact is neither built nor replaced.
#[test]
fn an_app_mode_test_run_leaves_build_alone() {
    let project = app_project("bug1947_build", "3");
    let (code, _, stderr) = mfb_test(&project, &[]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!project.join("build").exists());
}
