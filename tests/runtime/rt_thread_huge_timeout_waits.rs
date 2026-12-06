//! bug-1630: a thread wait with a huge positive `timeoutMs` keeps waiting.
//!
//! The thread runtime turns `timeoutMs` into the absolute deadline `now + ms` for
//! `pthread_cond_timedwait`, and Darwin reduces `deadline - now` to a 64-bit nanosecond
//! count: a timeout of 18446744073710 ms (about 2^64 ns) or 9223372036854776 ms
//! (2^64 ns x 500) wrapped to almost nothing, so a worker's `os::sleep` returned, a
//! `thread::receive` raised `ErrTimeout` and a `thread::poll` answered `FALSE` at once,
//! and a poll of 4611686018427387904 ms did too. The runtime now clamps the distance to
//! 4611686018427 ms (2^62 ns), so every row below must still be blocked after a wait.
//!
//! "Still blocked" is the PASS here, so the wait is the one deadline-shaped thing the
//! test does, and it goes through `common::cpu_deadline` like every other bounded wait on
//! a launched child (bug-2540): a blocked child spends no CPU, so the backstop is the end
//! of the wait. The program prints `ready` just before it enters the wait; the test reads
//! that line first, so a slow start (a cold binary on a saturated host) is not mistaken
//! for a wait that did not happen.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use common::cpu_deadline::{wait_within, ChildWait};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

const PROGRAM: &str = r#"IMPORT io
IMPORT os
IMPORT thread

ISOLATED FUNC sleeper(w AS ThreadWorker OF Integer TO Integer, ms AS Integer) AS Integer
  io::print("ready")
  os::sleep(ms)
  RETURN 1
END FUNC

ISOLATED FUNC quiet(w AS ThreadWorker OF Integer TO Integer, ms AS Integer) AS Integer
  os::sleep(600000)
  RETURN 1
END FUNC

FUNC main AS Integer
  LET ms AS Integer = toInteger(os::getEnvOr("MS", "0"))
  LET mode AS String = os::getEnvOr("MODE", "sleep")
  IF mode = "sleep" THEN
    RES t AS Thread OF Integer TO Integer = thread::start(sleeper, ms)
    io::print("worker woke " & toString(thread::waitFor(t)))
  ELSE
    RES t AS Thread OF Integer TO Integer = thread::start(quiet, ms)
    io::print("ready")
    IF mode = "receive" THEN
      io::print("received " & toString(thread::receive(t, ms)))
    ELSE
      io::print("polled " & toString(thread::poll(t, ms)))
    END IF
  END IF
  RETURN 0
  TRAP(e)
    io::print("trapped " & toString(e.code))
    RETURN 1
  END TRAP
END FUNC
"#;

/// The two values that wrapped on Darwin, and `2^62` ms, which a poll wrapped on.
const HUGE: [&str; 3] = ["18446744073710", "9223372036854776", "4611686018427387904"];

fn assert_still_blocked(executable: &std::path::Path, mode: &str, ms: &str) {
    if common::remote::remote().is_some() {
        eprintln!("skipped: the wait is watched on this host");
        return;
    }
    let mut child = Command::new(executable)
        .env("MODE", mode)
        .env("MS", ms)
        .stdout(Stdio::piped())
        .spawn()
        .expect("launch the probe");
    let mut stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut first = String::new();
    stdout.read_line(&mut first).expect("read the first line");
    assert_eq!(
        first.trim(),
        "ready",
        "{mode} {ms}: the probe never reached its wait"
    );
    let waited = wait_within(
        &mut child,
        Duration::from_secs(60),
        Duration::from_millis(1500),
    );
    match waited {
        ChildWait::Stuck { .. } => {}
        other => {
            let mut rest = String::new();
            let _ = std::io::Read::read_to_string(&mut stdout, &mut rest);
            panic!(
                "{mode} {ms}: the wait ended at once ({other:?}); the probe then printed {rest:?}"
            );
        }
    }
}

#[test]
fn huge_thread_timeouts_keep_waiting() {
    let project = common::temp_project("thread_huge_timeout_waits", PROGRAM);
    let executable = common::build_project(&project);
    for mode in ["sleep", "receive", "poll"] {
        for ms in HUGE {
            assert_still_blocked(&executable, mode, ms);
        }
    }
    let _ = std::fs::remove_dir_all(&project);
}
