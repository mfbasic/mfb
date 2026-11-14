//! bug-1625: output waiting in a buffered `"rw"` handle's write buffer belongs at
//! the position it was written for, so every operation that uses the OS position
//! drains it first — the rule `fs::seek` already followed. The readers
//! (`readLine`, `readAll`, `readAllBytes`, `readBytesAt`, `eof`) used to read at
//! the un-advanced OS position (returning the bytes the write had replaced) and
//! leave the held write to land wherever the read left the position.
//!
//! The oracle is the same program run unbuffered: buffering may change only
//! WHEN bytes reach the OS, never what a read returns or where a write lands.

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const PROGRAM: &str = r#"IMPORT io
IMPORT fs
IMPORT encoding

FUNC prep(path AS String, text AS String, buffered AS Boolean) AS RES fs::File
  fs::writeText(path, text)
  RES f AS fs::File = fs::open(path, "rw")
  fs::setBuffered(f, buffered)
  fs::writeAll(f, "AB")
  RETURN f
END FUNC

FUNC run(tag AS String, buffered AS Boolean) AS Nothing
  RES a AS fs::File = prep(tag & "-line.txt", "0123456789\nsecond\n", buffered)
  io::print(tag & " readLine [" & fs::readLine(a) & "]")
  fs::close(a)
  io::print(tag & " readLine-file [" & encoding::hexEncode(fs::readBytes(tag & "-line.txt")) & "]")

  RES b AS fs::File = prep(tag & "-all.txt", "0123456789", buffered)
  io::print(tag & " readAll [" & fs::readAll(b) & "]")
  fs::close(b)
  io::print(tag & " readAll-file [" & fs::readText(tag & "-all.txt") & "]")

  RES c AS fs::File = prep(tag & "-bytes.txt", "0123456789", buffered)
  io::print(tag & " readAllBytes [" & encoding::hexEncode(fs::readAllBytes(c)) & "]")
  fs::close(c)
  io::print(tag & " readAllBytes-file [" & fs::readText(tag & "-bytes.txt") & "]")

  RES d AS fs::File = prep(tag & "-at.txt", "0123456789", buffered)
  io::print(tag & " readBytesAt [" & encoding::hexEncode(fs::readBytesAt(d, 0, 4)) & "]")
  fs::close(d)
  io::print(tag & " readBytesAt-file [" & fs::readText(tag & "-at.txt") & "]")

  RES e AS fs::File = prep(tag & "-eof.txt", "XY", buffered)
  io::print(tag & " eof [" & toString(fs::eof(e)) & "]")
  fs::close(e)
  io::print(tag & " eof-file [" & fs::readText(tag & "-eof.txt") & "]")

  RES m AS fs::File = fs::openData("0123456789", "rw")
  fs::setBuffered(m, buffered)
  fs::writeAll(m, "AB")
  io::print(tag & " openData-readAll [" & fs::readAll(m) & "]")
  fs::seek(m, 0)
  io::print(tag & " openData-whole [" & fs::readAll(m) & "]")
  fs::close(m)
END FUNC

FUNC main() AS Nothing
  run("unbuffered", FALSE)
  run("buffered", TRUE)
END FUNC
"#;

#[test]
fn a_read_on_a_buffered_rw_handle_drains_pending_output_first() {
    let project = common::temp_project("fs_buffered_rw_read_drains", PROGRAM);
    let executable = common::build_project(&project);
    let work = project.join("work");
    std::fs::create_dir_all(&work).expect("make work dir");
    let out = Command::new(&executable)
        .current_dir(&work)
        .output()
        .expect("run program");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        out.status.success(),
        "program failed:\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let half = |tag: &str| -> Vec<String> {
        stdout
            .lines()
            .filter_map(|l| l.strip_prefix(&format!("{tag} ")))
            .map(str::to_string)
            .collect()
    };
    let unbuffered = half("unbuffered");
    let expected: Vec<String> = [
        "readLine [23456789]".to_string(),
        format!("readLine-file [{}]", common::hex(b"AB23456789\nsecond\n")),
        "readAll [23456789]".to_string(),
        "readAll-file [AB23456789]".to_string(),
        format!("readAllBytes [{}]", common::hex(b"23456789")),
        "readAllBytes-file [AB23456789]".to_string(),
        format!("readBytesAt [{}]", common::hex(b"AB23")),
        "readBytesAt-file [AB23456789]".to_string(),
        "eof [TRUE]".to_string(),
        "eof-file [AB]".to_string(),
        "openData-readAll [23456789]".to_string(),
        "openData-whole [AB23456789]".to_string(),
    ]
    .to_vec();
    assert_eq!(unbuffered, expected, "the unbuffered control\n{stdout}");
    assert_eq!(
        half("buffered"),
        expected,
        "a buffered run must read and write exactly what the unbuffered run does\n{stdout}"
    );
}
