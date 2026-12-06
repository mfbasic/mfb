//! bug-1615: `io::print` / `io::printError` issue a line as ONE `write`, so four threads
//! printing into one pipe never tear a line.
//!
//! The unbuffered path wrote the text with one `write` loop and then the line feed with a
//! second `write(fd, "\n", 1)`; another thread's write landed between the two, so the output
//! held `text1text2\n\n` — two texts glued together and an empty line — even for a line far
//! below the pipe's atomic-write size. The text and its LF are now staged contiguously and
//! written by one loop, which is one `write` syscall whenever the host takes it whole.
//!
//! Four workers each print a 300-byte line 3000 times into a pipe (the shell here is the
//! pipe's reader), and an awk filter counts every output line that is not exactly one
//! worker's 300 bytes. A second row prints longer than the staging buffer, whose line is
//! written in two pieces, and only the byte count is checked there.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT strings
IMPORT thread

ISOLATED FUNC w(t AS ThreadWorker OF Nothing TO Integer, k AS Integer) AS Integer
  LET body AS String = strings::repeat(toString(k), toInteger(os::getEnvOr("L", "300")))
  MUT i AS Integer = 0
  WHILE i < 3000
    IF os::getEnvOr("E", "0") = "1" THEN
      io::printError(body)
    ELSE
      io::print(body)
    END IF
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  RES a AS Thread OF Nothing TO Integer = thread::start(w, 1)
  RES b AS Thread OF Nothing TO Integer = thread::start(w, 2)
  RES c AS Thread OF Nothing TO Integer = thread::start(w, 3)
  RES d AS Thread OF Nothing TO Integer = thread::start(w, 4)
  LET n AS Integer = thread::waitFor(a) + thread::waitFor(b) + thread::waitFor(c) + thread::waitFor(d)
  RETURN 0
END FUNC
"#;

/// Run the probe with `L`-byte lines (stderr when `stderr`), its output piped into awk, and
/// return awk's `<lines> bad=<n>` summary; a line is bad unless it is one worker's `L` bytes.
fn torn_lines(executable: &std::path::Path, length: usize, stderr: bool) -> String {
    let redirect = if stderr { "2>&1 >/dev/null" } else { "" };
    let prefix = format!(
        "run() {{ [ \"$1\" = exec ] && shift; L={length} E={} \"$1\" {redirect} | \
         awk -v want={length} '{{ if ($0 !~ /^(1+|2+|3+|4+)$/ || length($0) != want) bad++ }} \
         END {{ print NR, \"bad=\" bad+0 }}'; }}; run",
        u8::from(stderr)
    );
    let output = common::remote::output_in_shell(executable, &prefix);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn concurrent_print_lines_stay_whole() {
    let project = common::temp_project("io_print_lines_whole", PROGRAM);
    let executable = common::build_project(&project);
    assert_eq!(
        torn_lines(&executable, 300, false),
        "12000 bad=0",
        "io::print tore a line"
    );
    assert_eq!(
        torn_lines(&executable, 300, true),
        "12000 bad=0",
        "io::printError tore a line"
    );
    let _ = std::fs::remove_dir_all(&project);
}

#[test]
fn a_line_longer_than_the_staging_buffer_is_still_written_in_full() {
    let project = common::temp_project("io_print_long_line", PROGRAM);
    let executable = common::build_project(&project);
    let output = Command::new(&executable)
        .env("L", "5000")
        .output()
        .expect("run the probe");
    assert!(output.status.success());
    // 4 workers x 3000 prints x (5000 bytes + LF); the pieces may interleave, the bytes may not vanish.
    assert_eq!(output.stdout.len(), 4 * 3000 * 5001);
    let _ = std::fs::remove_dir_all(&project);
}
