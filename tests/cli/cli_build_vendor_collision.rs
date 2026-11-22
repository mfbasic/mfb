//! bug-1867: a vendored library is copied to `build/vendor/<declaring-unit>-<source>`,
//! and both unit names and sources may contain `-`, so unit `a-b` with `c.dylib` and
//! unit `a` with `b-c.dylib` both copy to `a-b-c.dylib`. `NATIVE_LIBRARY_VENDOR_COLLISION`
//! is the documented guard for it, but `resolved_vendor_libraries` collapsed the two by
//! output name before the check could see them: the build succeeded, one file overwrote
//! the other and a binding loaded the wrong library. The build now refuses, before
//! anything is linked.

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, unique_nonce};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The workspace: package `a` vendoring `b-c.dylib`, and executable `<exe>` vendoring
/// `c.dylib`, depending on `a` by path. Returns the executable's directory.
fn workspace(exe: &str, exe_blob: &[u8]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_bug1867_{}", unique_nonce()));
    let package = root.join("a");
    let app = root.join(exe);
    for dir in [&package, &app] {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("vendor")).unwrap();
    }
    fs::write(
        package.join("project.json"),
        r#"{"name":"a","version":"0.1.0","mfb":"1.0","kind":"package","description":"d",
 "sources":[{"root":"src","role":"lib","include":["**/*.mfb"]}],
 "libraries":{"tiny":[{"os":"macos","type":"vendor","source":"b-c.dylib"}]}}"#,
    )
    .unwrap();
    fs::write(
        package.join("src/lib.mfb"),
        "LINK \"tiny\" AS t\n  FUNC one() AS Integer\n    SYMBOL \"tiny_one\"\n    ABI () AS r CInt64\n    RETURN r\n  END FUNC\nEND LINK\n\nEXPORT FUNC one() AS Integer\n  RETURN t::one()\nEND FUNC\n",
    )
    .unwrap();
    fs::write(package.join("vendor/b-c.dylib"), b"package bytes").unwrap();
    fs::write(
        app.join("project.json"),
        format!(
            r#"{{"name":"{exe}","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","targets":["native"],
 "packages":[{{"name":"a","version":"=0.1.0","source":"file:../a","direct":true,"requiredBy":[]}}],
 "sources":[{{"root":"src","role":"main","include":["**/*.mfb"]}}],
 "libraries":{{"own":[{{"os":"macos","type":"vendor","source":"c.dylib"}}]}}}}"#
        ),
    )
    .unwrap();
    fs::write(
        app.join("src/main.mfb"),
        "IMPORT io\nIMPORT a\n\nLINK \"own\" AS o\n  FUNC two() AS Integer\n    SYMBOL \"own_two\"\n    ABI () AS r CInt64\n    RETURN r\n  END FUNC\nEND LINK\n\nFUNC main() AS Nothing\n  io::print(toString(o::two() + a::one()))\nEND FUNC\n",
    )
    .unwrap();
    fs::write(app.join("vendor/c.dylib"), exe_blob).unwrap();
    app
}

fn build(app: &Path) -> Output {
    // macOS is named so the vendor locators resolve on every host.
    Command::new(mfb_exe())
        .args(["build", "-q", "--target", "macos-aarch64"])
        .arg(app)
        .output()
        .expect("run mfb build")
}

#[test]
fn two_units_whose_vendor_outputs_share_a_name_are_refused() {
    let app = workspace("a-b", b"project bytes");
    let output = build(&app);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("NATIVE_LIBRARY_VENDOR_COLLISION")
            && stderr.contains("`a-b`")
            && stderr.contains("`a`")
            && stderr.contains("\"a-b-c.dylib\""),
        "{stderr}"
    );
    assert!(
        !app.join("build/a-b.out").exists(),
        "an executable was written despite the collision"
    );
    assert!(!app.join("build/vendor").exists());
}

#[test]
fn the_same_two_libraries_under_a_unit_name_with_no_collision_still_build() {
    let app = workspace("proj", b"project bytes");
    let output = build(&app);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(app.join("build/vendor/proj-c.dylib").is_file());
    assert!(app.join("build/vendor/a-b-c.dylib").is_file());
}
