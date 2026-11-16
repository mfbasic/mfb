//! Regression test for bug-1612: a SIGINT that lands just after a buffered
//! standard-output drain's `write` wrote that block a second time.
//!
//! With `io::setBuffered(TRUE)` the drain wrote the pending bytes and only then
//! recorded the buffer as empty. A signal delivered on the `write`'s return (the
//! common case: a signal that arrives during the syscall is delivered as it
//! returns) ran the SIGINT handler, whose `_mfb_shutdown` drained the same block
//! again, so the output ended with about 4 KiB repeated. Every byte the program
//! wrote must reach standard output at most once: the numbered lines after
//! `ready` run 0, 1, 2, ... with no repeat (the output may stop anywhere, even
//! mid-line), and the run exits 130.
//!
//! The race is timing-dependent; before the fix it hit about one run in three on
//! macOS and more often on Linux, so 30 runs at spread delays make the RED run
//! all but certain while a correct drain passes every time.

#[path = "../common/mod.rs"]
mod common;

#[cfg(unix)]
#[test]
fn sigint_during_buffered_output_never_repeats_a_drained_block() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let source = r#"IMPORT io

FUNC main AS Integer
  io::setBuffered(TRUE)
  io::print("ready")
  io::flush()
  MUT i AS Integer = 0
  WHILE TRUE
    io::print("line " & toString(i) & " ................................................................")
    i = i + 1
  END WHILE
  RETURN 0
END FUNC
"#;
    let project = common::temp_project("bug1612_buffered_sigint", source);
    let executable = common::build_project(&project);
    let out_path = project.join("captured.txt");
    let mut failures = Vec::new();
    for run in 0..30u64 {
        let out = std::fs::File::create(&out_path).expect("create the capture file");
        let mut child = Command::new(&executable)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the program");
        let ready_deadline = Instant::now() + Duration::from_secs(20);
        let printed_ready = || {
            let mut head = [0u8; 6];
            std::fs::File::open(&out_path)
                .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head))
                .map(|()| &head == b"ready\n")
                .unwrap_or(false)
        };
        while !printed_ready() {
            assert!(
                Instant::now() < ready_deadline,
                "run {run}: the program never printed ready"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(10 + (run * 37) % 9 * 10));
        // SAFETY: `kill` on the pid of a child this test owns and has not reaped.
        let sent = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
        assert_eq!(sent, 0, "run {run}: kill(SIGINT) failed");
        let status = child.wait().expect("wait for the program");
        let captured = std::fs::read(&out_path).expect("read the capture file");
        let text = String::from_utf8_lossy(&captured);
        let mut lines = text.split('\n');
        assert_eq!(lines.next(), Some("ready"), "run {run}: no ready line");
        let mut expected = 0u64;
        let mut problem = None;
        for line in lines {
            // The last line may be cut anywhere; only a complete numbered line
            // is checked.
            let mut words = line.split(' ');
            let (Some("line"), Some(number), Some(_)) = (words.next(), words.next(), words.next())
            else {
                continue;
            };
            match number.parse::<u64>() {
                Ok(n) if n == expected => expected += 1,
                Ok(n) => {
                    problem = Some(format!("got line {n}, wanted {expected}"));
                    break;
                }
                Err(_) => {
                    problem = Some(format!("unparsable line {line:?}"));
                    break;
                }
            }
        }
        if status.code() != Some(130) {
            failures.push(format!(
                "run {run}: exit {:?} signal {:?}",
                status.code(),
                status.signal()
            ));
        }
        if let Some(problem) = problem {
            failures.push(format!("run {run}: {problem}"));
        }
    }
    assert!(
        failures.is_empty(),
        "a SIGINT during buffered output must never write a drained block twice \
         and must exit 130:\n{}",
        failures.join("\n")
    );
}
