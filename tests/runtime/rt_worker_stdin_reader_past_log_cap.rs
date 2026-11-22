//! bug-1624: a worker that reads standard input reads all of it while `main` never
//! does. The compiler subscribes the main thread to the stdin broadcast log at
//! program entry, and that implicit subscription's cursor never moved, so the
//! log's `base` stayed at 0 and the worker blocked forever once the log held
//! `options.stdinLogCap` bytes (`mfb spec threading os-integration`, *Standard
//! Input Broadcast*).
//!
//! `stdinLogCap` is set to its floor (one 8 KiB read chunk) so the cap is reached
//! in a few chunks instead of 4 MiB. Every run has a watchdog: the failure this
//! guards is a hang, and a hang must fail the test, not stall the suite.
#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const WATCHDOG: Duration = Duration::from_secs(30);

/// A `project.json` with `options.stdinLogCap = 8192` for `source`.
fn capped_project(name: &str, source: &str) -> std::path::PathBuf {
    let root = common::temp_project(name, source);
    let manifest = root.join("project.json");
    let text = std::fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"options\":{\"stdinLogCap\":8192}",
        1,
    );
    std::fs::write(&manifest, text).expect("write project.json");
    root
}

/// `lines` lines of exactly 100 bytes each, numbered from 0.
fn input(lines: usize) -> Vec<u8> {
    (0..lines)
        .flat_map(|i| format!("{i:099}\n").into_bytes())
        .collect()
}

/// Run `exe` with `stdin` fed from a writer thread, killing it at the watchdog.
/// Returns its stdout, or panics naming the hang.
fn run_watched(name: &str, exe: &std::path::Path, stdin: Vec<u8>) -> String {
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn executable");
    let mut pipe = child.stdin.take().expect("stdin pipe");
    // A hung reader stops draining the pipe, so the feeder must not block the test.
    let feeder = std::thread::spawn(move || {
        let _ = pipe.write_all(&stdin);
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll executable") {
            break status;
        }
        if started.elapsed() > WATCHDOG {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{name}: still running after {WATCHDOG:?} (a hung stdin reader)");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = feeder.join();
    let output = child.wait_with_output().expect("collect output");
    assert!(
        status.success(),
        "{name} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

const WORKER_READS_ALL: &str = r#"IMPORT io
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  thread::openStdIn()
  MUT count AS Integer = 0
  MUT more AS Boolean = TRUE
  WHILE more
    LET l AS String = io::readLine() TRAP(e)
      more = FALSE
      RECOVER ""
    END TRAP
    IF more THEN
      count = count + 1
    END IF
  END WHILE
  RETURN count
END FUNC

FUNC main() AS Nothing
  RES t = thread::start(reader, 0)
  io::print("worker read " & toString(thread::waitFor(t)) & " lines")
END FUNC
"#;

/// The bug document's probe: only a worker reads, `main` waits for it.
#[test]
fn a_worker_reads_past_the_log_cap_while_main_never_reads() {
    let project = capped_project("rt_worker_stdin_past_cap", WORKER_READS_ALL);
    let exe = common::build_project(&project);
    let out = run_watched("worker-only reader", &exe, input(2000));
    assert_eq!(out, "worker read 2000 lines\n");
    let _ = std::fs::remove_dir_all(&project);
}

/// Below the cap nothing is released: a `main` that reads AFTER the worker still
/// sees the stream from its first byte (reading in one thread does not take input
/// away from another).
#[test]
fn main_reading_after_a_worker_below_the_cap_still_sees_the_first_line() {
    let source = r#"IMPORT io
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer
  thread::openStdIn()
  MUT count AS Integer = 0
  WHILE count < n
    LET l AS String = io::readLine()
    count = count + 1
  END WHILE
  RETURN count
END FUNC

FUNC main() AS Nothing
  RES t = thread::start(reader, 3)
  LET n AS Integer = thread::waitFor(t)
  LET first AS String = io::readLine()
  io::print("worker " & toString(n) & " main first " & first)
END FUNC
"#;
    let project = capped_project("rt_worker_stdin_below_cap", source);
    let exe = common::build_project(&project);
    let out = run_watched("main after worker", &exe, input(20));
    assert_eq!(out, format!("worker 3 main first {:099}\n", 0));
    let _ = std::fs::remove_dir_all(&project);
}

/// A `main` that reads everything itself is unchanged by the passive subscription
/// (the single-reader byte-identical contract).
#[test]
fn a_main_only_reader_reads_the_whole_stream_past_the_cap() {
    let source = r#"IMPORT io

FUNC main() AS Nothing
  MUT count AS Integer = 0
  MUT more AS Boolean = TRUE
  WHILE more
    LET l AS String = io::readLine() TRAP(e)
      more = FALSE
      RECOVER ""
    END TRAP
    IF more THEN
      count = count + 1
    END IF
  END WHILE
  io::print("main read " & toString(count) & " lines")
END FUNC
"#;
    let project = capped_project("rt_main_stdin_past_cap", source);
    let exe = common::build_project(&project);
    let out = run_watched("main-only reader", &exe, input(2000));
    assert_eq!(out, "main read 2000 lines\n");
    let _ = std::fs::remove_dir_all(&project);
}
