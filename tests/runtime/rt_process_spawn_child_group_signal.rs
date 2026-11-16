//! Regression test for bug-1613: a process-group SIGINT that caught a
//! `process::spawn` child between `fork` and `exec` ran MFBASIC's own signal
//! handler inside the child, whose teardown drained the child's copy of the
//! parent's buffered standard output, so the parent's pending output appeared
//! twice.
//!
//! Ctrl-C at a terminal (and `kill -INT -<pgid>`, and a service manager's stop)
//! signals every process in the group, including a child that has not exec'ed
//! yet. A forked child must never run the parent's handler: the parent blocks the
//! handled signals around `fork`, the child puts their default dispositions back
//! before it unblocks them, so a signal reaching it before `exec` kills only the
//! child. The parent's output is printed once and the program exits 130.
//!
//! The race is timing-dependent (before the fix: 3/30 runs on macOS, 8-9/12 on
//! Linux), so the test runs the group signal 30 times.

#[path = "../common/mod.rs"]
mod common;

#[cfg(unix)]
#[test]
fn a_group_sigint_never_runs_the_parent_handler_in_a_spawn_child() {
    use std::collections::HashSet;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let source = r#"IMPORT io
IMPORT os
IMPORT process
IMPORT thread

ISOLATED FUNC spawner(t AS ThreadWorker OF Nothing TO Integer, k AS Integer) AS Integer
  MUT i AS Integer = 0
  WHILE TRUE
    RES c = process::spawn(["true"])
    LET rc AS Integer = process::waitFor(c)
    i = i + 1
  END WHILE
  RETURN i
END FUNC

FUNC main AS Integer
  io::setBuffered(TRUE)
  io::print("ready")
  io::flush()
  RES a AS Thread OF Nothing TO Integer = thread::start(spawner, 0)
  RES b AS Thread OF Nothing TO Integer = thread::start(spawner, 1)
  MUT i AS Integer = 0
  WHILE TRUE
    io::print("line " & toString(i))
    i = i + 1
    os::sleep(1)
  END WHILE
  RETURN 0
END FUNC
"#;
    let project = common::temp_project("bug1613_spawn_group_sigint", source);
    let executable = common::build_project(&project);
    let out_path = project.join("captured.txt");
    let mut failures = Vec::new();
    for run in 0..30u64 {
        let out = std::fs::File::create(&out_path).expect("create the capture file");
        let mut child = Command::new(&executable)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::null())
            // Its own process group, so the signal below reaches the program and
            // every child it has forked, exactly as a terminal's Ctrl-C does.
            .process_group(0)
            .spawn()
            .expect("spawn the program");
        let printed_ready = || {
            let mut head = [0u8; 6];
            std::fs::File::open(&out_path)
                .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head))
                .map(|()| &head == b"ready\n")
                .unwrap_or(false)
        };
        let ready_deadline = Instant::now() + Duration::from_secs(20);
        while !printed_ready() {
            assert!(
                Instant::now() < ready_deadline,
                "run {run}: the program never printed ready"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(100 + (run * 37) % 9 * 50));
        let group = child.id() as libc::pid_t;
        // SAFETY: `kill` on the process group of a child this test owns and has
        // not reaped (the group id is the child's pid).
        let sent = unsafe { libc::kill(-group, libc::SIGINT) };
        assert_eq!(sent, 0, "run {run}: kill(-pgid, SIGINT) failed");
        let status = child.wait().expect("wait for the program");
        let captured = std::fs::read_to_string(&out_path).expect("read the capture file");
        let mut seen = HashSet::new();
        let duplicated = captured
            .lines()
            .filter(|line| line.starts_with("line "))
            .filter(|line| !seen.insert(*line))
            .count();
        if status.code() != Some(130) {
            failures.push(format!(
                "run {run}: exit {:?} signal {:?}",
                status.code(),
                status.signal()
            ));
        }
        if duplicated != 0 {
            failures.push(format!(
                "run {run}: {duplicated} of {} lines printed twice",
                seen.len()
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "a group SIGINT must print the parent's buffered output once and exit 130:\n{}",
        failures.join("\n")
    );
}
