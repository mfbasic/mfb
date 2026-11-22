//! bug-1711: a LINK logical name is a per-package label, but the build resolved it
//! once for the whole program (the first unit whose table carried it), so two
//! imported packages that both wrote `LINK "tiny"` with different `libraries`
//! locators were silently bound to ONE library: no diagnostic, and the executable
//! died at startup (`7-703-0007`) because the other package's symbols were not in
//! the chosen library. The build now refuses a label two units declare with
//! different locators, naming the label and both units, and writes no executable.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, unique_nonce};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A package named `name` linking logical library `tiny` to the macOS system
/// library `dylib`, exporting `one()`.
fn write_package(root: &Path, name: &str, dylib: &str) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("project.json"),
        format!(
            r#"{{"name":"{name}","version":"0.1.0","mfb":"1.0","kind":"package","description":"d",
 "sources":[{{"root":"src","role":"lib","include":["**/*.mfb"]}}],
 "libraries":{{"tiny":[{{"os":"macos","type":"system","source":"{dylib}"}}]}}}}"#
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.mfb"),
        "LINK \"tiny\" AS t\n  FUNC one() AS Integer\n    SYMBOL \"tiny_one\"\n    ABI () AS r CInt64\n    RETURN r\n  END FUNC\nEND LINK\n\nEXPORT FUNC one() AS Integer\n  RETURN t::one()\nEND FUNC\n",
    )
    .unwrap();
}

/// The workspace: packages `a` (`a_lib`) and `b` (`b_lib`), and an executable `app`
/// importing both. Returns the executable's directory.
fn workspace(a_lib: &str, b_lib: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_bug1711_{}", unique_nonce()));
    write_package(&root, "a", a_lib);
    write_package(&root, "b", b_lib);
    let app = root.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("project.json"),
        r#"{"name":"app","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","targets":["native"],
 "packages":[{"name":"a","version":"=0.1.0","source":"file:../a","direct":true,"requiredBy":[]},
             {"name":"b","version":"=0.1.0","source":"file:../b","direct":true,"requiredBy":[]}],
 "sources":[{"root":"src","role":"main","include":["**/*.mfb"]}]}"#,
    )
    .unwrap();
    fs::write(
        app.join("src/main.mfb"),
        "IMPORT io\nIMPORT a\nIMPORT b\n\nFUNC main() AS Nothing\n  io::print(toString(a::one() + b::one()))\nEND FUNC\n",
    )
    .unwrap();
    app
}

fn build(app: &Path) -> Output {
    // macOS is named so the system locators resolve on every host.
    Command::new(mfb_exe())
        .args(["build", "-q", "--target", "macos-aarch64"])
        .arg(app)
        .output()
        .expect("run mfb build")
}

#[test]
fn two_packages_linking_one_label_to_different_libraries_are_refused() {
    let app = workspace("libz.dylib", "libsqlite3.dylib");
    let output = build(&app);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("NATIVE_LIBRARY_LABEL_CONFLICT")
            && stderr.contains("\"tiny\"")
            && stderr.contains("`a`")
            && stderr.contains("`b`")
            && stderr.contains("libz.dylib")
            && stderr.contains("libsqlite3.dylib"),
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("NATIVE_LIBRARY_LABEL_CONFLICT").count(),
        1,
        "reported once, not once per pass: {stderr}"
    );
    assert!(
        !app.join("build/app.out").exists(),
        "an executable was written despite the conflict"
    );
}

#[test]
fn two_packages_linking_one_label_to_the_same_library_still_build() {
    let app = workspace("libz.dylib", "libz.dylib");
    let output = build(&app);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(app.join("build/app.out").is_file());
}
