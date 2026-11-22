//! bug-1900: `mfb build --target <well-formed os-arch no backend serves>` (and
//! `mfb test --target`) ran the whole front end, emptied `build/` — every prior
//! target's outputs and any file the user kept there — and only then failed with
//! `native output does not support <target> yet`. The registered backend set is
//! consulted before anything is lowered or cleared: an unsupported target is a
//! usage-class failure (exit 1, the existing message) with `build/` untouched, for
//! executable and package projects alike.

use std::path::Path;
use std::process::{Command, Output};

#[path = "../common/mod.rs"]
mod common;
use common::*;

fn seed_build_dir(project: &Path) {
    let build = project.join("build");
    std::fs::create_dir_all(build.join("sub")).unwrap();
    std::fs::write(build.join("keep.txt"), "user file").unwrap();
    std::fs::write(build.join("sub/inner.txt"), "inner").unwrap();
    std::fs::write(build.join("prior.out"), "prior build").unwrap();
}

fn assert_build_dir_untouched(project: &Path, what: &str) {
    let build = project.join("build");
    assert_eq!(
        std::fs::read_to_string(build.join("keep.txt")).unwrap(),
        "user file",
        "{what}"
    );
    assert_eq!(
        std::fs::read_to_string(build.join("sub/inner.txt")).unwrap(),
        "inner",
        "{what}"
    );
    assert_eq!(
        std::fs::read_to_string(build.join("prior.out")).unwrap(),
        "prior build",
        "{what}"
    );
}

fn run(project: &Path, args: &[&str]) -> Output {
    Command::new(mfb_exe())
        .args(args)
        .arg(project)
        .output()
        .expect("run mfb")
}

#[test]
fn build_rejects_an_unsupported_target_before_touching_build_dir() {
    for target in [
        "linux-arm64",
        "macos-x86_64",
        "windows-aarch64",
        "ios-aarch64",
        "bogus-x",
    ] {
        let project = temp_project(
            "bug1900_build",
            "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
        );
        seed_build_dir(&project);
        let output = run(&project, &["build", "-q", "--target", target]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{target}: {stderr}");
        assert!(
            stderr.contains(&format!("native output does not support {target} yet")),
            "{target}: {stderr}"
        );
        assert_build_dir_untouched(&project, target);
    }
}

#[test]
fn test_rejects_an_unsupported_target_before_touching_build_dir() {
    let project = temp_project(
        "bug1900_test",
        "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
    );
    seed_build_dir(&project);
    let output = run(&project, &["test", "--target", "macos-x86_64"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("native output does not support macos-x86_64 yet"),
        "{stderr}"
    );
    assert_build_dir_untouched(&project, "mfb test");
}

#[test]
fn a_package_build_for_an_unsupported_target_is_refused_too() {
    let project = temp_project("bug1900_pkg", "");
    std::fs::write(
        project.join("project.json"),
        "{\"name\":\"bug1900_pkg\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\"description\":\"x\",\"sources\":[{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}],\"targets\":[\"native\"]}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("src/main.mfb"),
        "EXPORT FUNC one() AS Integer\n  RETURN 1\nEND FUNC\n",
    )
    .unwrap();
    let output = run(&project, &["build", "-q", "--target", "bogus-x"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("native output does not support bogus-x yet"),
        "{stderr}"
    );
    assert!(
        !project.join("bug1900_pkg.mfp").exists(),
        "no package may be written"
    );
}

#[test]
fn a_registered_target_still_builds_and_clears_build_dir() {
    // The clear itself is unchanged (plan-55-A §4.2): a supported target empties
    // `build/` before it writes its own outputs.
    let project = temp_project(
        "bug1900_ok",
        "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
    );
    seed_build_dir(&project);
    let output = run(&project, &["build", "-q", "--target", "linux-x86_64"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!project.join("build/keep.txt").exists());
}
