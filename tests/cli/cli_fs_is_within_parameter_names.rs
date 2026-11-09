//! bug-1122: `fs::isWithin`'s parameters had aliases that read backwards — the
//! container `base` was also accepted as `path`, and the tested `child` as
//! `parent` — so `fs::isWithin(parent := root, path := file)` compiled with the two
//! roles silently swapped. Both aliases are gone: a call naming either is the
//! compile error `TYPE_UNKNOWN_ARGUMENT_NAME`, and only `base`/`child` bind.

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

/// `mfb build -ast -ir` of `source`: (succeeded, combined output).
fn check(name: &str, source: &str) -> (bool, String) {
    let project = common::temp_project(name, source);
    let output = Command::new(common::mfb_exe())
        .args(["build", "-q", "-ast", "-ir"])
        .arg(&project)
        .output()
        .expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn is_within_rejects_the_removed_aliases() {
    for alias_call in [
        r#"fs::isWithin(parent := ".", child := ".")"#,
        r#"fs::isWithin(base := ".", parent := ".")"#,
        r#"fs::isWithin(path := ".", child := ".")"#,
    ] {
        let source = format!(
            "IMPORT fs\nIMPORT io\n\nFUNC main() AS Nothing\n  LET r AS Boolean = {alias_call}\n  io::print(toString(r))\nEND FUNC\n"
        );
        let (ok, text) = check("bug1122_alias", &source);
        assert!(!ok, "{alias_call} must not compile:\n{text}");
        assert!(
            text.contains("TYPE_UNKNOWN_ARGUMENT_NAME"),
            "{alias_call} must be rejected as an unknown argument name:\n{text}"
        );
    }

    let (ok, text) = check(
        "bug1122_names",
        "IMPORT fs\nIMPORT io\n\nFUNC main() AS Nothing\n  LET r AS Boolean = fs::isWithin(child := \".\", base := \".\")\n  io::print(toString(r))\nEND FUNC\n",
    );
    assert!(ok, "the parameter names base and child still bind:\n{text}");
}
