//! bug-1527: `mfb test` killed by a signal aimed at the `mfb` process alone.
//!
//! The driver it started used to be orphaned (reparented to pid 1, still spinning) and
//! its `$TMPDIR/mfb-test-<pid>-<nanos>` directory was never removed, contradicting `mfb
//! spec architecture flows`. Now SIGTERM, SIGHUP, SIGALRM and SIGINT terminate and reap
//! the driver, remove the directory, and end `mfb test` BY that signal, so the caller
//! sees the kill (a shell reports 128 + signal).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;
use common::{mfb_exe, temp_project, unique_nonce};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SPINNER: &str = r#"IMPORT io

FUNC spin(n AS Integer) AS Integer
  MUT i = 0
  MUT s = 0
  DO WHILE i < n
    i = i + 1
    s = (s + i) MOD 7
  LOOP
  RETURN s
END FUNC

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "g"
    TCASE "quick"
      expectInteger(1 + 1, 2)
    END TCASE
    TCASE "slow"
      expectInteger(spin(9223372036854775807), 0)
    END TCASE
  END TGROUP
END TESTING
"#;

/// The pids of processes whose command line runs something under `scratch`.
fn processes_under(scratch: &Path) -> Vec<i32> {
    let listing = Command::new("ps")
        .args(["-axo", "pid=,command="])
        .output()
        .expect("run ps");
    let needle = scratch.to_string_lossy().into_owned();
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter(|line| line.contains(&needle))
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .collect()
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only probes for existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn wait_for<T>(what: &str, timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills whatever still runs under the scratch directory when a case ends, so a
/// failing assertion never leaves a spinning driver behind.
struct Reaper(PathBuf);

impl Drop for Reaper {
    fn drop(&mut self) {
        for pid in processes_under(&self.0) {
            // SAFETY: SIGKILL to a process this test started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

fn killed_by(signal: i32, name: &str) {
    let scratch: PathBuf = std::env::temp_dir().join(format!("bug1527_{name}_{}", unique_nonce()));
    fs::create_dir_all(&scratch).unwrap();
    let _reaper = Reaper(scratch.clone());
    let project = temp_project(&format!("bug1527_{name}"), SPINNER);
    let mut mfb = Command::new(mfb_exe())
        .arg("test")
        .arg(&project)
        .env("TMPDIR", &scratch)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn mfb test");
    // The first case printed: the driver is running its endless second case.
    let mut lines = BufReader::new(mfb.stdout.take().unwrap()).lines();
    wait_for(
        "the first case to pass",
        Duration::from_secs(300),
        || match lines.next() {
            Some(Ok(line)) if line.contains("[P] quick") => Some(()),
            Some(_) => None,
            None => panic!("mfb test ended before the driver ran"),
        },
    );
    let drivers = processes_under(&scratch);
    assert_eq!(drivers.len(), 1, "expected one running driver: {drivers:?}");

    // SAFETY: a plain signal to the `mfb` pid alone, as a CI timeout would send.
    assert_eq!(unsafe { libc::kill(mfb.id() as i32, signal) }, 0);

    let status = wait_for("mfb test to end", Duration::from_secs(30), || {
        mfb.try_wait().unwrap()
    });
    assert_eq!(
        status.signal(),
        Some(signal),
        "mfb test must end by the signal it was sent: {status:?}"
    );
    wait_for("the driver to be gone", Duration::from_secs(10), || {
        (!alive(drivers[0])).then_some(())
    });
    assert!(
        processes_under(&scratch).is_empty(),
        "a driver survived `mfb test`"
    );
    let leftovers: Vec<_> = fs::read_dir(&scratch).unwrap().flatten().collect();
    assert!(
        leftovers.is_empty(),
        "the temp directory was left behind: {leftovers:?}"
    );
    let _ = fs::remove_dir_all(&scratch);
    let _ = fs::remove_dir_all(&project);
}

#[test]
fn sigterm_reaps_the_driver_and_removes_the_temp_dir() {
    killed_by(libc::SIGTERM, "term");
}

#[test]
fn sighup_reaps_the_driver_and_removes_the_temp_dir() {
    killed_by(libc::SIGHUP, "hup");
}

#[test]
fn sigalrm_reaps_the_driver_and_removes_the_temp_dir() {
    killed_by(libc::SIGALRM, "alrm");
}

#[test]
fn sigint_reaps_the_driver_and_removes_the_temp_dir() {
    killed_by(libc::SIGINT, "int");
}

/// A signal as soon as the temp directory exists lands while the driver is still being
/// built (no driver to terminate yet) or just after it started: either way `mfb test`
/// ends by the signal and leaves nothing behind.
#[test]
fn sigterm_as_soon_as_the_temp_dir_exists_leaves_nothing_behind() {
    let scratch: PathBuf = std::env::temp_dir().join(format!("bug1527_build_{}", unique_nonce()));
    fs::create_dir_all(&scratch).unwrap();
    let _reaper = Reaper(scratch.clone());
    let project = temp_project("bug1527_build", SPINNER);
    let mut mfb = Command::new(mfb_exe())
        .arg("test")
        .arg(&project)
        .env("TMPDIR", &scratch)
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn mfb test");
    wait_for("the temp directory", Duration::from_secs(300), || {
        fs::read_dir(&scratch).unwrap().flatten().next().map(|_| ())
    });
    // SAFETY: a plain SIGTERM to the `mfb` pid alone.
    assert_eq!(unsafe { libc::kill(mfb.id() as i32, libc::SIGTERM) }, 0);
    let status = wait_for("mfb test to end", Duration::from_secs(30), || {
        mfb.try_wait().unwrap()
    });
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    wait_for("the driver to be gone", Duration::from_secs(10), || {
        processes_under(&scratch).is_empty().then_some(())
    });
    assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
    let _ = fs::remove_dir_all(&scratch);
    let _ = fs::remove_dir_all(&project);
}
