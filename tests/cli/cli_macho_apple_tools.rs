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

/// Runs `codesign --verify --deep --strict` on `path`, answering whether it
/// passed and what it said.
fn codesign_verify(path: &Path) -> (bool, String) {
    let output = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(path)
        .output()
        .expect("run codesign");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// bug-960: an `--app` bundle is signed as a bundle, so `codesign --verify`
/// passes on the `.app` and on the executable inside it — also when the build
/// vendors a native library into `Contents/Frameworks/` and copies a declared
/// resource into `Contents/Resources/` after the executable is written. Before
/// the fix both said "code has no resources but signature indicates they must be
/// present". The seal covers the copied files: changing one fails verification.
#[test]
fn codesign_verifies_an_app_bundle_and_its_executable() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/rt-behavior/native/libsnd-read-samples-rt");
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("sealed");
    std::fs::create_dir_all(project.join("vendor")).expect("vendor dir");
    std::fs::create_dir_all(project.join("data")).expect("data dir");
    for part in ["src", "vendor"] {
        for entry in std::fs::read_dir(fixture.join(part)).expect("read fixture") {
            let entry = entry.expect("fixture entry");
            std::fs::create_dir_all(project.join(part)).expect("part dir");
            std::fs::copy(entry.path(), project.join(part).join(entry.file_name()))
                .expect("copy fixture file");
        }
    }
    std::fs::write(project.join("data/greeting.txt"), "hello\n").expect("write resource");
    let manifest = std::fs::read_to_string(fixture.join("project.json")).expect("manifest");
    let manifest = manifest.replacen(
        "\"entry\": \"main\",",
        "\"entry\": \"main\",\n  \"resources\": [{ \"src\": \"data/greeting.txt\", \"dst\": \"./\" }],",
        1,
    );
    std::fs::write(project.join("project.json"), manifest).expect("write manifest");

    let output = Command::new(mfb_exe())
        .args(["build", "-q", "--app"])
        .arg(&project)
        .output()
        .expect("run mfb build --app");
    assert!(output.status.success(), "{output:?}");
    let bundle = project.join("build/libsnd_read_samples_rt.app");
    let contents = bundle.join("Contents");
    assert!(
        contents
            .join("Frameworks")
            .read_dir()
            .is_ok_and(|mut d| d.next().is_some())
            && contents.join("Resources/greeting.txt").is_file(),
        "the bundle vendors a library and carries the resource"
    );
    for path in [
        bundle.clone(),
        contents.join("MacOS/libsnd_read_samples_rt"),
    ] {
        let (ok, said) = codesign_verify(&path);
        assert!(ok, "codesign --verify {}: {said}", path.display());
    }

    std::fs::write(contents.join("Resources/greeting.txt"), "changed\n").expect("tamper");
    let (ok, said) = codesign_verify(&bundle);
    assert!(
        !ok && said.contains("sealed resource"),
        "a changed resource must fail the seal: {said}"
    );
}
