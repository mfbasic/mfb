//! The bytes `fs::readAll` / `fs::readAllBytes` return: everything from the current
//! position to the end of the file, `max(0, end - start)` bytes.
//!
//! bug-892: `fs::seek` allows a position past the end (`mfb spec` §"fs::seek"), and
//! `fs::eof` then reports `TRUE`, but both whole-file reads measured the remainder
//! and sent `end < start` to `ErrReadFailed`. A position past the end leaves zero
//! bytes, the same as a position exactly at the end.
//!
//! bug-1123: on a handle not opened for reading the remainder measures 0, so both
//! readers returned an empty value without ever asking the host to read, while
//! `fs::readLine` raised `ErrReadFailed`. Every reader raises it.

#[path = "../common/mod.rs"]
mod common;

use std::fs;

fn run(name: &str, source: &str) -> Vec<String> {
    let project = common::temp_project(name, source);
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = fs::remove_dir_all(&project);
    output.lines().map(str::to_string).collect()
}

/// Seek past the end, exactly to the end, and into the middle, on an `openData`
/// file and on a disk file, and read the rest with both whole-file readers.
#[test]
fn read_all_past_end_returns_empty() {
    let out_dir = std::env::temp_dir().join(format!("mfb_bug892_{}", common::unique_nonce()));
    fs::create_dir_all(&out_dir).expect("create output dir");
    let path = common::mfb_path_literal(&out_dir.join("six.txt"));
    let source = format!(
        r#"IMPORT fs
IMPORT io

FUNC probe(label AS String, f AS fs::File, at AS Integer) AS Nothing
  fs::seek(f, at)
  LET atEnd = fs::eof(f)
  LET text = fs::readAll(f) TRAP(e)
    RECOVER "error " & toString(e.code)
  END TRAP
  fs::seek(f, at)
  LET count = len(fs::readAllBytes(f)) TRAP(e)
    io::print(label & " readAllBytes error " & toString(e.code))
    RECOVER -1
  END TRAP
  io::print(label & " " & toString(at) & " eof=" & toString(atEnd) & " [" & text & "] " & toString(count))
END FUNC

FUNC main() AS Nothing
  RES m AS fs::File = fs::openData("abcdef", "r")
  probe("data", m, 10)
  probe("data", m, 6)
  probe("data", m, 2)
  fs::writeText("{path}", "abcdef")
  RES d AS fs::File = fs::open("{path}", "rw")
  probe("disk", d, 10)
  probe("disk", d, 6)
  probe("disk", d, 2)
END FUNC
"#
    );
    let lines = run("bug892_read_all_past_end", &source);
    let _ = fs::remove_dir_all(&out_dir);
    assert_eq!(
        lines,
        vec![
            "data 10 eof=TRUE [] 0",
            "data 6 eof=TRUE [] 0",
            "data 2 eof=FALSE [cdef] 4",
            "disk 10 eof=TRUE [] 0",
            "disk 6 eof=TRUE [] 0",
            "disk 2 eof=FALSE [cdef] 4",
        ],
        "a position at or past the end leaves zero bytes for readAll and readAllBytes"
    );
}

/// A `"w"` or `"a"` handle, on disk and from `openData`, refuses every reader with
/// `ErrReadFailed` (77020001), `readLine` and the whole-file readers alike.
#[test]
fn read_all_on_write_only_handle_fails() {
    let out_dir = std::env::temp_dir().join(format!("mfb_bug1123_{}", common::unique_nonce()));
    fs::create_dir_all(&out_dir).expect("create output dir");
    let w = common::mfb_path_literal(&out_dir.join("w.txt"));
    let a = common::mfb_path_literal(&out_dir.join("a.txt"));
    let source = format!(
        r#"IMPORT fs
IMPORT io

FUNC probe(label AS String, f AS fs::File) AS Nothing
  LET line = fs::readLine(f) TRAP(e)
    RECOVER "error " & toString(e.code)
  END TRAP
  LET text = fs::readAll(f) TRAP(e)
    RECOVER "error " & toString(e.code)
  END TRAP
  LET bytes = toString(len(fs::readAllBytes(f))) TRAP(e)
    RECOVER "error " & toString(e.code)
  END TRAP
  io::print(label & ": readLine " & line & "; readAll " & text & "; readAllBytes " & bytes)
END FUNC

FUNC main() AS Nothing
  RES dw AS fs::File = fs::open("{w}", "w")
  probe("disk w", dw)
  fs::writeText("{a}", "data")
  RES da AS fs::File = fs::open("{a}", "a")
  probe("disk a", da)
  RES mw AS fs::File = fs::openData("data", "w")
  probe("data w", mw)
  RES ma AS fs::File = fs::openData("data", "a")
  probe("data a", ma)
END FUNC
"#
    );
    let lines = run("bug1123_read_all_write_only", &source);
    let _ = fs::remove_dir_all(&out_dir);
    let refused = "readLine error 77020001; readAll error 77020001; readAllBytes error 77020001";
    assert_eq!(
        lines,
        vec![
            format!("disk w: {refused}"),
            format!("disk a: {refused}"),
            format!("data w: {refused}"),
            format!("data a: {refused}"),
        ],
        "a handle not opened for reading refuses readAll and readAllBytes as readLine does"
    );
}
