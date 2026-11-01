//! Regression tests for bug-1120 and bug-1124: the `fs` members that promise never to
//! act through a symbolic link keep that promise for every spelling of the path.
//!
//! bug-1120: `fs::deleteDirectory(link & "/")` on macOS removed the link's TARGET and
//! left the link dangling: the trailing separator made the host resolve the link
//! before `rmdir` looked at it. The last NAMED entry decides (`mfb man fs
//! deleteDirectory`): a link, with or without trailing separators, raises
//! `ErrInvalidPath` and removes nothing; a real directory spelled with a trailing
//! separator is still removed.
//!
//! The Windows row (a junction) was run on the Windows box by hand (see the bug
//! doc), because creating a link there needs `mklink`, which this harness does not
//! drive.
//!
//! bug-1124 (Windows) made `fs::openWithin` refuse a reparse point that stays inside
//! `root`; the POSIX hosts already refused it. The row here pins that parity on the
//! host `cargo test` runs on; the bug doc records what the Windows box could and
//! could not show.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;

/// `ErrInvalidPath`, `7-703-0002`.
const INVALID_PATH: &str = "77030002";
/// `ErrAccessDenied`, `7-703-0003`.
const ACCESS_DENIED: &str = "77030003";

/// One `FUNC` per call: run it under a `TRAP` and print `label: ok` or the code.
fn program(rows: &[(&str, &str, String)]) -> String {
    let mut source = String::from("IMPORT fs\nIMPORT io\n\n");
    for (index, (label, kind, call)) in rows.iter().enumerate() {
        let open = match *kind {
            "res" => format!("RES v = {call}"),
            _ => call.clone(),
        };
        source.push_str(&format!(
            "FUNC c{index}() AS Nothing\n  {open} TRAP(e)\n    io::print(\"{label}: \" & toString(e.code))\n    RETURN\n  END TRAP\n  io::print(\"{label}: ok\")\nEND FUNC\n\n"
        ));
    }
    source.push_str("FUNC main() AS Nothing\n");
    for index in 0..rows.len() {
        source.push_str(&format!("  c{index}()\n"));
    }
    source.push_str("END FUNC\n");
    source
}

#[test]
fn delete_directory_never_removes_through_a_directory_link() {
    let dir = std::env::temp_dir().join(format!("mfb_bug1120_{}", common::unique_nonce()));
    fs::create_dir_all(dir.join("target")).expect("create link target");
    fs::create_dir_all(dir.join("real")).expect("create real dir");
    std::os::unix::fs::symlink("target", dir.join("link")).expect("symlink");
    let root = common::mfb_path_literal(&dir);
    let rows = vec![
        (
            "link",
            "sub",
            format!(r#"fs::deleteDirectory("{root}/link")"#),
        ),
        (
            "link/",
            "sub",
            format!(r#"fs::deleteDirectory("{root}/link/")"#),
        ),
        (
            "link//",
            "sub",
            format!(r#"fs::deleteDirectory("{root}/link//")"#),
        ),
        (
            "real/",
            "sub",
            format!(r#"fs::deleteDirectory("{root}/real/")"#),
        ),
    ];
    let project = common::temp_project("bug1120_delete_directory_link", &program(&rows));
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let target_kept = dir.join("target").is_dir();
    let link_kept = fs::symlink_metadata(dir.join("link")).is_ok();
    let real_gone = !dir.join("real").exists();
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&project);
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            format!("link: {INVALID_PATH}"),
            format!("link/: {INVALID_PATH}"),
            format!("link//: {INVALID_PATH}"),
            "real/: ok".to_string(),
        ],
        "a link, with or without trailing separators, is refused; a real directory is removed"
    );
    assert!(
        target_kept,
        "the link's target directory was removed through the link"
    );
    assert!(link_kept, "the link itself was removed");
    assert!(
        real_gone,
        "a real directory spelled with a trailing separator survived"
    );
}

#[test]
fn open_within_refuses_a_link_that_stays_inside_root() {
    let dir = std::env::temp_dir().join(format!("mfb_bug1124_{}", common::unique_nonce()));
    fs::create_dir_all(dir.join("inner")).expect("create inner dir");
    fs::write(dir.join("inner").join("f.txt"), "x").expect("write fixture");
    std::os::unix::fs::symlink("inner", dir.join("alias")).expect("symlink");
    let root = common::mfb_path_literal(&dir);
    let rows = vec![
        (
            "plain",
            "res",
            format!(r#"fs::openWithin("{root}", "inner/f.txt")"#),
        ),
        (
            "through link",
            "res",
            format!(r#"fs::openWithin("{root}", "alias/f.txt")"#),
        ),
    ];
    let project = common::temp_project("bug1124_open_within_link", &program(&rows));
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&project);
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            "plain: ok".to_string(),
            format!("through link: {ACCESS_DENIED}"),
        ],
        "a relPath through a link inside root is refused"
    );
}
