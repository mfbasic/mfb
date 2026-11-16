//! bug-1631: one transfer of 2^31 bytes or more. macOS `write(2)`/`read(2)` refuse
//! `nbyte > INT_MAX` with `EINVAL`, so a sink that handed the whole length to one call
//! raised ErrWriteFailed / ErrReadFailed with nothing transferred. Every stdout,
//! stderr and file sink, and both whole-file reads, must move the full length.
//!
//! Needs about 7 GiB of memory (a 2 GiB String, then the file read back as text and
//! as bytes) and as much free temp disk as the String; it skips itself on a host
//! with less than 16 GiB.

#![cfg(target_os = "macos")]

#[path = "../common/mod.rs"]
mod common;

use common::{build_project, temp_project};
use std::process::{Command, Stdio};

/// 2^31 + 5: past INT_MAX, and not a multiple of any chunk size.
const N: u64 = (1u64 << 31) + 5;

const PROBE: &str = r#"IMPORT io
IMPORT os
IMPORT fs
IMPORT strings
IMPORT collections

FUNC main() AS Integer
  LET mode = collections::get(os::args(), 0)
  LET n = toInteger(collections::get(os::args(), 1))
  LET big = strings::repeat("x", n)
  IF mode = "write" THEN
    io::write(big)
  ELSEIF mode = "print" THEN
    io::print(big)
  ELSEIF mode = "writeError" THEN
    io::writeError(big)
  ELSEIF mode = "buffered" THEN
    io::setBuffered(TRUE)
    io::write(big)
    io::flush()
  ELSEIF mode = "fs" THEN
    LET path = collections::get(os::args(), 2)
    fs::writeText(path, big)
    LET back = fs::readText(path)
    io::printError("readText " & toString(len(back)))
    LET bytes = fs::readBytes(path)
    io::printError("readBytes " & toString(len(bytes)))
  END IF
  RETURN 0
END FUNC
"#;

fn enough_memory() -> bool {
    let out = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .expect("sysctl hw.memsize");
    let bytes: u64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    bytes >= 16 << 30
}

/// Run the probe in `mode`; return (exit code, stdout bytes, stderr bytes, stderr text
/// when it is short).
fn run(exe: &std::path::Path, mode: &str, extra: &[&str]) -> (i32, u64, u64, String) {
    let dir = std::env::temp_dir().join(format!("mfb_bug1631_{mode}_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let out_path = dir.join("out.bin");
    let err_path = dir.join("err.bin");
    let status = Command::new(exe)
        .arg(mode)
        .arg(N.to_string())
        .args(extra)
        .stdout(Stdio::from(
            std::fs::File::create(&out_path).expect("stdout file"),
        ))
        .stderr(Stdio::from(
            std::fs::File::create(&err_path).expect("stderr file"),
        ))
        .status()
        .expect("run the probe");
    let out_len = std::fs::metadata(&out_path).expect("stdout file").len();
    let err_len = std::fs::metadata(&err_path).expect("stderr file").len();
    let err_text = if err_len < 4096 {
        std::fs::read_to_string(&err_path).unwrap_or_default()
    } else {
        String::new()
    };
    let _ = std::fs::remove_dir_all(&dir);
    (status.code().unwrap_or(-1), out_len, err_len, err_text)
}

#[test]
fn every_sink_transfers_more_than_int_max_bytes() {
    if !enough_memory() {
        eprintln!("skipped: needs 16 GiB of memory");
        return;
    }
    let exe = build_project(&temp_project("io_write_above_int_max", PROBE));
    for (mode, want_out, want_err) in [
        ("write", N, 0),
        ("print", N + 1, 0),
        ("writeError", 0, N),
        ("buffered", N, 0),
    ] {
        let (code, out, err, text) = run(&exe, mode, &[]);
        assert_eq!(
            (code, out, err),
            (0, want_out, want_err),
            "{mode}: exit code, stdout bytes, stderr bytes ({text})"
        );
    }
    let file = std::env::temp_dir().join(format!("mfb_bug1631_file_{}.bin", std::process::id()));
    let path = file.to_string_lossy().into_owned();
    let (code, _, _, text) = run(&exe, "fs", &[&path]);
    let _ = std::fs::remove_file(&file);
    assert_eq!(
        (code, text.lines().collect::<Vec<_>>()),
        (
            0,
            vec![
                format!("readText {N}").as_str(),
                format!("readBytes {N}").as_str(),
            ]
        ),
        "fs::writeText, fs::readText, fs::readBytes of {N} bytes"
    );
}
