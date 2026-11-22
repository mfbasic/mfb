//! `mfb test --target <non-host>` never touches the release executables and never
//! reports success for tests that did not run (bug-1688).
//!
//! The host `mfb test` links its driver into a private temp directory. A cross-target
//! test build used to clear `build/` and write the driver under the release names
//! (`<name>-glibc.out`, `<name>-musl.out`) and exit 0 with no case run.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project};
use std::fs;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"IMPORT io

FUNC main() AS Nothing
  io::print("release program")
END FUNC

TESTING
  TGROUP "g"
    TCASE "fails"
      expectInteger(1, 2)
    END TCASE
  END TGROUP
END TESTING
"#;

/// A Linux target other than the one this host runs, so the driver cannot be run here.
fn foreign_target() -> &'static str {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-aarch64"
    } else {
        "linux-x86_64"
    }
}

fn build_contents(project: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(project.join("build"))
        .expect("build dir")
        .map(|entry| {
            let path = entry.expect("entry").path();
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(&path).expect("read artifact"),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn a_cross_target_test_build_leaves_the_release_executables_and_does_not_pass() {
    let project = temp_project("cross_test", SOURCE);
    let built = Command::new(mfb_exe())
        .args(["build", "-q", "--target", foreign_target()])
        .arg(&project)
        .output()
        .expect("run mfb build");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let release = build_contents(&project);
    assert!(!release.is_empty(), "the release build wrote nothing");

    let tested = Command::new(mfb_exe())
        .args(["test", "--target", foreign_target()])
        .arg(&project)
        .output()
        .expect("run mfb test");
    let stdout = String::from_utf8_lossy(&tested.stdout);
    let stderr = String::from_utf8_lossy(&tested.stderr);
    assert_eq!(tested.status.code(), Some(1), "{stdout}\n{stderr}");
    assert!(
        stderr.contains("cannot run on this host; no case ran"),
        "{stderr}"
    );
    assert!(!stdout.contains("Wrote test executable"), "{stdout}");
    assert_eq!(
        build_contents(&project),
        release,
        "the cross-target test build changed build/"
    );
    let _ = fs::remove_dir_all(&project);
}

#[test]
fn a_cross_target_test_build_writes_nothing_into_a_project_without_a_build_dir() {
    let project = temp_project("cross_test_clean", SOURCE);
    let tested = Command::new(mfb_exe())
        .args(["test", "--target", foreign_target()])
        .arg(&project)
        .output()
        .expect("run mfb test");
    assert_eq!(tested.status.code(), Some(1));
    assert!(
        !project.join("build").exists(),
        "a cross-target test build left a build/ directory"
    );
    let _ = fs::remove_dir_all(&project);
}
