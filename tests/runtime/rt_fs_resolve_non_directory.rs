//! bug-893: a path that uses a regular file as a directory (`file/`, `file/.`,
//! `file/..`) is `ENOTDIR` → `ErrInvalidPath` on every host (`mfb spec stdlib
//! fs-host-errors`), for every member that resolves a path.
//!
//! macOS `realpath(3)` collapses those shapes lexically and succeeds, where glibc
//! and musl fail `ENOTDIR`. `fs::canonicalPath`, `fs::isWithin` and
//! `fs::openWithin`'s root therefore handed back a path on macOS for an input no
//! `fs` member can open. Their one resolution step now has the kernel walk the
//! input as well, so the answer no longer depends on the libc.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;

#[test]
fn file_used_as_directory_is_invalid_path_for_every_resolver() {
    let base = std::env::temp_dir().join(format!("mfb_bug893_{}", common::unique_nonce()));
    fs::create_dir_all(base.join("dir")).expect("create dirs");
    fs::write(base.join("file"), "x").expect("create file");
    let d = fs::canonicalize(&base).expect("canonicalize base");
    let lit = common::mfb_path_literal(&d);
    let source = format!(
        r#"IMPORT fs
IMPORT io

FUNC canon(label AS String, p AS String) AS Nothing
  LET r = fs::canonicalPath(p) TRAP(e)
    RECOVER "ERR " & toString(e.code)
  END TRAP
  io::print("canonicalPath " & label & " -> " & r)
END FUNC

FUNC within(label AS String, b AS String, c AS String) AS Nothing
  LET r = toString(fs::isWithin(b, c)) TRAP(e)
    RECOVER "ERR " & toString(e.code)
  END TRAP
  io::print("isWithin " & label & " -> " & r)
END FUNC

FUNC openIn(label AS String, root AS String, rel AS String) AS Nothing
  RES f AS fs::File = fs::openWithin(root, rel, "r") TRAP(e)
    io::print("openWithin " & label & " -> ERR " & toString(e.code))
    RETURN
  END TRAP
  io::print("openWithin " & label & " -> ok")
END FUNC

FUNC main() AS Nothing
  LET d = "{lit}"
  canon("file/", d & "/file/")
  canon("file/.", d & "/file/.")
  canon("file/..", d & "/file/..")
  canon("file", d & "/file")
  canon("dir/", d & "/dir/")
  canon("dir/..", d & "/dir/..")
  within("(d, file/)", d, d & "/file/")
  within("(file/.., file)", d & "/file/..", d & "/file")
  within("(d, file)", d, d & "/file")
  openIn("(file/.., file)", d & "/file/..", "file")
  openIn("(dir/.., file)", d & "/dir/..", "file")
END FUNC
"#
    );
    let project = common::temp_project("bug893_resolve_non_directory", &source);
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = fs::remove_dir_all(&project);
    let _ = fs::remove_dir_all(&base);
    let ds = d.to_string_lossy();
    // ErrInvalidPath is 77030002.
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            "canonicalPath file/ -> ERR 77030002".to_string(),
            "canonicalPath file/. -> ERR 77030002".to_string(),
            "canonicalPath file/.. -> ERR 77030002".to_string(),
            format!("canonicalPath file -> {ds}/file"),
            format!("canonicalPath dir/ -> {ds}/dir"),
            format!("canonicalPath dir/.. -> {ds}"),
            "isWithin (d, file/) -> ERR 77030002".to_string(),
            "isWithin (file/.., file) -> ERR 77030002".to_string(),
            "isWithin (d, file) -> TRUE".to_string(),
            "openWithin (file/.., file) -> ERR 77030002".to_string(),
            "openWithin (dir/.., file) -> ok".to_string(),
        ],
        "a file used as a directory is ErrInvalidPath for canonicalPath, isWithin and openWithin"
    );
}
