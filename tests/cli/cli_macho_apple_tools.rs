//! bug-958: Apple's binary tools accept every macOS executable `mfb build`
//! writes — console, `--debug` and `--app`. Before the fix `__LINKEDIT` was
//! packed in a non-canonical order with a misaligned symbol table, so `strip`
//! and `install_name_tool` refused the file ("file not in an order that can be
//! processed (function starts data out of place)") and `dyld_info` printed only
//! "mis-aligned LINKEDIT content 'symbol table'". Each edited binary must still
//! run once re-signed ad hoc.
//!
//! `install_name_tool` is exercised with an in-place rewrite (`-change` of the
//! libSystem install name to itself): `-add_rpath` needs header padding the
//! writer does not leave (bug-1311).

#![cfg(target_os = "macos")]

use std::path::Path;
use std::process::Command;

#[path = "../common/mod.rs"]
mod common;
use common::*;

const SOURCE: &str =
    "IMPORT io\n\nFUNC main() AS Nothing\n  io::print(\"Hello World\")\nEND FUNC\n";

/// Runs `program args... path`, asserting success; answers stdout.
fn tool(program: &str, args: &[&str], path: &Path) -> String {
    let output = Command::new(program)
        .args(args)
        .arg(path)
        .output()
        .unwrap_or_else(|err| panic!("run {program}: {err}"));
    assert!(
        output.status.success(),
        "{program} {args:?} {} failed:\n{}{}",
        path.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Every tool on a copy of `built`; then the copy, re-signed, runs (`run`).
fn assert_tools_accept(built: &Path, run: bool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let copy = dir.path().join("x");
    std::fs::copy(built, &copy).expect("copy executable");
    let fixups = tool("dyld_info", &["-fixups"], &copy);
    assert!(
        fixups.contains("bind"),
        "dyld_info listed no binds:\n{fixups}"
    );
    tool(
        "install_name_tool",
        &[
            "-change",
            "/usr/lib/libSystem.B.dylib",
            "/usr/lib/libSystem.B.dylib",
        ],
        &copy,
    );
    tool("strip", &[], &copy);
    tool("codesign", &["-f", "-s", "-"], &copy);
    tool("codesign", &["-v"], &copy);
    if run {
        let output = Command::new(&copy).output().expect("run edited executable");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "Hello World\n");
    }
}

#[test]
fn apple_tools_accept_a_console_build() {
    let project = temp_project("bug958_console", SOURCE);
    assert_tools_accept(&build_project(&project), true);
    let _ = std::fs::remove_dir_all(&project);
}

#[test]
fn apple_tools_accept_a_debug_build() {
    let project = temp_project("bug958_debug", SOURCE);
    let mut command = Command::new(mfb_exe());
    let output = command
        .args(["build", "--debug", "-q"])
        .arg(&project)
        .output()
        .expect("run mfb build --debug");
    assert!(output.status.success(), "{output:?}");
    assert_tools_accept(&host_executable(&project, "bug958_debug"), true);
    let _ = std::fs::remove_dir_all(&project);
}

/// The `--app` executable is edited and re-signed but not launched: it would
/// open a window.
#[test]
fn apple_tools_accept_an_app_build() {
    let project = temp_project("bug958_app", SOURCE);
    assert_tools_accept(&build_app(&project, "bug958_app"), false);
    let _ = std::fs::remove_dir_all(&project);
}
