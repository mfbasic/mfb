//! bug-1712: packages install as `packages/<name>.mfp`, and APFS / NTFS fold case, so a
//! package named `GEO` added to a project that declares `geo` replaced `geo`'s bytes and
//! left two `project.json` entries. `mfb pkg add` must refuse a name that case-folds onto
//! a declared one, on every host, and leave the installed file and the manifest alone.

use std::path::{Path, PathBuf};

#[path = "../common/mod.rs"]
mod common;
use common::*;

/// Build an unsigned package named `name` under `parent` and return its `.mfp`.
fn build_package(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    let dir_arg = dir.to_str().unwrap();
    assert!(run_mfb_plain(&["init-pkg", dir_arg]).status.success());
    let build = run_mfb_plain(&["build", dir_arg]);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let mfp = dir.join(format!("{name}.mfp"));
    assert!(mfp.is_file());
    mfp
}

fn pkg_add(app: &Path, mfp: &Path) -> std::process::Output {
    std::process::Command::new(mfb_exe())
        .args(["pkg", "add", &format!("file://{}", mfp.display())])
        .current_dir(app)
        .output()
        .expect("pkg add")
}

#[test]
fn pkg_add_refuses_a_name_that_case_folds_onto_a_declared_package() {
    let work = tempfile::tempdir().unwrap();
    let lower = build_package(&work.path().join("lower"), "geo");
    let upper = build_package(&work.path().join("upper"), "GEO");

    let app = work.path().join("app");
    assert!(run_mfb_plain(&["init", app.to_str().unwrap()])
        .status
        .success());
    let first = pkg_add(&app, &lower);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let installed = app.join("packages").join("geo.mfp");
    let installed_bytes = std::fs::read(&installed).unwrap();
    let manifest_before = std::fs::read_to_string(app.join("project.json")).unwrap();

    let second = pkg_add(&app, &upper);
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert_eq!(second.status.code(), Some(1), "stderr:\n{stderr}");
    assert!(
        stderr.contains("`GEO`") && stderr.contains("`geo`") && stderr.contains("case"),
        "the refusal names both spellings: {stderr}"
    );
    assert_eq!(std::fs::read(&installed).unwrap(), installed_bytes);
    assert_eq!(
        std::fs::read_to_string(app.join("project.json")).unwrap(),
        manifest_before
    );
}

#[test]
fn pkg_add_of_the_same_name_still_reaches_the_duplicate_rule() {
    let work = tempfile::tempdir().unwrap();
    let lower = build_package(&work.path().join("lower"), "geo");
    let app = work.path().join("app");
    assert!(run_mfb_plain(&["init", app.to_str().unwrap()])
        .status
        .success());
    assert!(pkg_add(&app, &lower).status.success());
    let again = pkg_add(&app, &lower);
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(!again.status.success());
    assert!(
        stderr.contains("already declares package `geo`"),
        "{stderr}"
    );
}
