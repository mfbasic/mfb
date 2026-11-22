//! bug-1645: `mfb build` and `mfb fmt` panicked (exit 101, "failed printing to
//! stdout: Broken pipe") when the reader of their output had gone away, and for
//! `fmt` the panic landed inside the rewrite loop, leaving the project half
//! formatted. A closed reader is a normal way to stop listening: the command's
//! work runs to completion and its exit code is the one the work dictates
//! (bug-787 settled this for `spec`; `src/out.rs` is the one shared helper).
//!
//! The pipe's read end is closed before the child starts, so the first write fails
//! deterministically instead of depending on how fast `head` exits.

#![cfg(unix)]

use std::os::fd::FromRawFd;
use std::path::Path;
use std::process::{Command, Output, Stdio};

#[path = "../common/mod.rs"]
mod common;
use common::*;

extern "C" {
    fn pipe(fds: *mut i32) -> i32;
    fn close(fd: i32) -> i32;
}

/// A write end whose read end is already closed.
fn closed_reader() -> Stdio {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` is a valid two-element buffer `pipe` fills with fresh descriptors.
    assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0, "pipe failed");
    // SAFETY: `fds[0]` is the read end just created and owned by nothing else.
    unsafe { close(fds[0]) };
    // SAFETY: `fds[1]` is the write end just created; `Stdio` takes sole ownership.
    unsafe { Stdio::from_raw_fd(fds[1]) }
}

#[derive(Clone, Copy)]
enum Closed {
    Stdout,
    Stderr,
}

fn run_closed(args: &[&str], dir: &Path, closed: Closed) -> Output {
    let mut command = Command::new(mfb_exe());
    command.args(args).current_dir(dir);
    match closed {
        Closed::Stdout => command.stdout(closed_reader()).stderr(Stdio::piped()),
        Closed::Stderr => command.stderr(closed_reader()).stdout(Stdio::piped()),
    };
    command.output().expect("run mfb")
}

fn assert_no_panic(output: &Output, what: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_ne!(
        output.status.code(),
        Some(101),
        "{what}: panicked: {stderr}"
    );
    assert!(!stderr.contains("panicked"), "{what}: {stderr}");
    assert!(!stdout.contains("panicked"), "{what}: {stdout}");
}

const UNFORMATTED: &str = "func helper() as Integer\nreturn 1\nend func\n";
const FORMATTED: &str = "FUNC helper() AS Integer\n  RETURN 1\nEND FUNC\n";

fn fmt_project(name: &str) -> std::path::PathBuf {
    let project = temp_project(
        name,
        "import io\nfunc main() as Nothing\nio::print(\"a\")\nend func\n",
    );
    for file in ["a", "b", "c", "d", "e"] {
        std::fs::write(project.join("src").join(format!("{file}.mfb")), UNFORMATTED).unwrap();
    }
    project
}

#[test]
fn fmt_rewrites_every_file_when_its_stdout_reader_is_closed() {
    let project = fmt_project("bug1645_fmt");
    let output = run_closed(&["fmt", "."], &project, Closed::Stdout);
    assert_no_panic(&output, "fmt");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for file in ["a", "b", "c", "d", "e"] {
        let text =
            std::fs::read_to_string(project.join("src").join(format!("{file}.mfb"))).unwrap();
        assert_eq!(text, FORMATTED, "{file}.mfb was left unformatted");
    }
    assert!(std::fs::read_to_string(project.join("src/main.mfb"))
        .unwrap()
        .starts_with("IMPORT io"));
}

#[test]
fn fmt_check_keeps_its_exit_code_when_its_stdout_reader_is_closed() {
    let project = fmt_project("bug1645_fmt_check");
    let output = run_closed(&["fmt", "--check", "."], &project, Closed::Stdout);
    assert_no_panic(&output, "fmt --check");
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn fmt_keeps_its_exit_code_when_its_stderr_reader_is_closed() {
    let project = fmt_project("bug1645_fmt_stderr");
    let output = run_closed(&["fmt", "--check", "."], &project, Closed::Stderr);
    assert_no_panic(&output, "fmt --check, stderr closed");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn build_finishes_and_exits_zero_when_its_stdout_reader_is_closed() {
    let project = temp_project(
        "bug1645_build_ok",
        "import io\nfunc main() as Nothing\nio::print(\"hi\")\nend func\n",
    );
    let output = run_closed(&["build", "."], &project, Closed::Stdout);
    assert_no_panic(&output, "build");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let built = std::fs::read_dir(project.join("build")).unwrap().count();
    assert!(built > 0, "the build wrote nothing");
}

#[test]
fn build_exits_one_when_its_stderr_reader_is_closed_and_diagnostics_flood() {
    // More diagnostics than the renderer's cap, so both the located stream and
    // the closing "suppressed" notice write to the closed stderr.
    let mut source = String::from("import io\nfunc main() as Nothing\n");
    for index in 0..150 {
        source.push_str(&format!("io::print(undefined{index})\n"));
    }
    source.push_str("end func\n");
    let project = temp_project("bug1645_build_fail", &source);
    let output = run_closed(&["build", "."], &project, Closed::Stderr);
    assert_no_panic(&output, "build, stderr closed");
    assert_eq!(output.status.code(), Some(1));
}
