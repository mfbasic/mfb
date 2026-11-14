//! bug-1620: once `process::waitFor` (or an `isRunning` that saw the exit) has
//! reaped a child, its pid belongs to no one the program owns — the kernel may
//! hand it to an unrelated process. `process::signal` on such a handle must not
//! call `kill` at all: it is a successful no-op, exactly as the scope drop
//! (`process.__drop`) already skips its `kill` when `PROC_REAPED` is set.
//!
//! The oracle is a `kill` interposer (`DYLD_INSERT_LIBRARIES` / `LD_PRELOAD`)
//! that logs every call the program makes to stderr. A live-child control proves
//! the interposer sees the program's `kill`. Unix-only: Windows terminates
//! through the retained process HANDLE and has no loader-level symbol preload.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Build a `kill` interposer that logs `[kill] <pid> <sig>` to stderr.
fn build_kill_interposer(root: &Path) -> PathBuf {
    let source = root.join("kill_log.c");
    fs::write(
        &source,
        r#"
#include <signal.h>
#include <stdio.h>
#include <unistd.h>
#if !defined(__APPLE__)
#include <sys/syscall.h>
#endif

static void mfb_log(pid_t pid, int sig) {
  char buf[96];
  int n = snprintf(buf, sizeof buf, "[kill] %d %d\n", (int)pid, sig);
  if (n > 0) {
    (void)write(2, buf, (size_t)n);
  }
}

#if defined(__APPLE__)
static int mfb_kill(pid_t pid, int sig) {
  mfb_log(pid, sig);
  return kill(pid, sig);
}
typedef struct {
  const void *replacement;
  const void *replacee;
} interpose_t;
__attribute__((used)) static const interpose_t interposers[] __attribute__((section("__DATA,__interpose"))) = {
  { (const void *)mfb_kill, (const void *)kill }
};
#else
int kill(pid_t pid, int sig) {
  mfb_log(pid, sig);
  return (int)syscall(SYS_kill, pid, sig);
}
#endif
"#,
    )
    .expect("write kill interposer source");
    let library = if cfg!(target_os = "macos") {
        root.join("libkill_log.dylib")
    } else {
        root.join("libkill_log.so")
    };
    let mut command = Command::new("cc");
    if cfg!(target_os = "macos") {
        command.args(["-dynamiclib", "-o"]);
    } else {
        command.args(["-shared", "-fPIC", "-o"]);
    }
    let output = command
        .arg(&library)
        .arg(&source)
        .output()
        .expect("compile kill interposer");
    assert!(
        output.status.success(),
        "interposer build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    library
}

/// A live child is signalled (the control: the interposer must log it), then a
/// reaped child is signalled with every bucket (each must be a no-op success).
const PROGRAM: &str = r#"IMPORT io
IMPORT process

FUNC main() AS Nothing
  RES live = process::shell("sleep 30")
  io::print("live " & toString(process::pid(live)))
  process::signal(live, process::Signal.Terminate)
  io::print("live exit " & toString(process::waitFor(live)))
  RES gone = process::shell("exit 0")
  io::print("gone " & toString(process::pid(gone)))
  io::print("gone exit " & toString(process::waitFor(gone)))
  process::signal(gone, process::Signal.Terminate)
  process::signal(gone, process::Signal.Kill)
  process::signal(gone, process::Signal.Error)
  process::signal(gone, process::Signal.None)
  io::print("signalled a reaped child without error")
  RES polled = process::shell("exit 0")
  io::print("polled " & toString(process::pid(polled)))
  WHILE process::isRunning(polled)
  END WHILE
  process::signal(polled, process::Signal.Kill)
  io::print("signalled an isRunning-reaped child without error")
END FUNC
"#;

#[test]
fn signal_on_a_reaped_child_makes_no_kill_call() {
    let project = common::temp_project("process_signal_after_reap", PROGRAM);
    let executable = common::build_project(&project);
    let interposer = build_kill_interposer(&project);
    let mut envs = Vec::new();
    if cfg!(target_os = "macos") {
        envs.push(("DYLD_INSERT_LIBRARIES", interposer.display().to_string()));
        envs.push(("DYLD_FORCE_FLAT_NAMESPACE", "1".to_string()));
    } else {
        envs.push(("LD_PRELOAD", interposer.display().to_string()));
    }
    let (status, stdout, stderr) = common::run_capture_with_env(&executable, &envs);
    let _ = fs::remove_dir_all(&project);
    assert_eq!(
        status, 0,
        "program failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let pid_of = |tag: &str| -> String {
        stdout
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{tag} ")))
            .unwrap_or_else(|| panic!("no `{tag} <pid>` line:\n{stdout}"))
            .to_string()
    };
    let live = pid_of("live");
    let gone = pid_of("gone");
    let polled = pid_of("polled");
    let kills: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("[kill] "))
        .collect();
    assert!(
        kills.contains(&format!("[kill] {live} 15").as_str()),
        "control: the live child's SIGTERM must reach the interposer; stderr:\n{stderr}"
    );
    for reaped in [&gone, &polled] {
        let hits: Vec<&&str> = kills
            .iter()
            .filter(|line| line.starts_with(&format!("[kill] {reaped} ")))
            .collect();
        assert!(
            hits.is_empty(),
            "a reaped child's pid {reaped} must never be signalled; got {hits:?}\nstdout:\n{stdout}"
        );
    }
    assert!(
        stdout.contains("signalled a reaped child without error")
            && stdout.contains("signalled an isRunning-reaped child without error"),
        "stdout:\n{stdout}"
    );
}
