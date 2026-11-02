//! bug-1142: a worker cancelled because the program is exiting ends quietly.
//!
//! Returning from `main` drops its `RES Thread` handles, and a drop cancels a worker
//! that is still running. A worker blocked in `thread::receive` then fails with
//! `ErrInterrupted` (7-705-0009), and every failed worker writes its report when it
//! fails (`mfb spec language error-model` §8.7). Whether that report reached stderr
//! before the process `_exit`ed was up to the scheduler: 9 to 13 of 40 stressed runs
//! of `native-resource-transfer-fail-usable-rt` printed it on riscv64.
//!
//! The exit now marks the thread table before its cleanups drop a handle
//! (`THREAD_TABLE_EXITING`, `CodeBuilder::emit_thread_exit_mark`), and a worker that
//! finishes after the mark does not report (`_mfb_rt_thread_finish`). The cases below
//! keep `main` busy after the drop — a list of 400 `Db` handles declared before the
//! thread closes after it — so the cancelled worker always reaches its report before
//! the process ends: without the mark every run prints it.
//!
//! The other half of the contract is unchanged and pinned here too: a worker that
//! fails on its own, or is cancelled by a drop while the program keeps running,
//! still reports.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// A closeable resource cheap enough to open by the hundred, and a worker entry that
/// waits for a message that never comes.
const PRELUDE: &str = "\
IMPORT collections
IMPORT io
IMPORT os
IMPORT thread

RESOURCE Db CLOSE BY sql::close

LINK \"sqlite3\" AS sql
  FUNC open(path AS String) AS RES Db
    SYMBOL \"sqlite3_open\"
    ABI (path CString, db OUT CPtr) AS status CInt32
    RETURN db
    SUCCESS_ON status = 0
  END FUNC
  FUNC close(db AS Db) AS Nothing
    SYMBOL \"sqlite3_close\"
    ABI (db CPtr) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC
END LINK

ISOLATED FUNC waitForever(t AS ThreadWorker OF String TO Integer, seed AS String) AS Integer
  LET s AS String = thread::receive(t, 60000)
  RETURN 0
END FUNC

FUNC openMany(n AS Integer) AS List OF RES Db
  MUT dbs AS List OF RES Db = []
  MUT i AS Integer = 0
  WHILE i < n
    RES d AS Db = sql::open(\":memory:\")
    dbs = collections::append(dbs, d)
    i = i + 1
  END WHILE
  RETURN dbs
END FUNC
";

fn project(name: &str, body: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("mfb_{name}_{}", common::unique_nonce()));
    fs::create_dir_all(root.join("src")).expect("create temp project");
    fs::write(
        root.join("project.json"),
        format!(
            "{{\"name\":\"{name}\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\
             \"kind\":\"executable\",\
             \"libraries\":{{\"sqlite3\":[\
             {{\"os\":\"macos\",\"type\":\"system\",\"source\":\"libsqlite3.dylib\"}},\
             {{\"os\":\"linux\",\"type\":\"system\",\"source\":\"libsqlite3.so.0\"}}]}},\
             \"sources\":[{{\"root\":\"src\",\"role\":\"main\",\"include\":[\"**/*.mfb\"]}}],\
             \"entry\":\"main\",\"targets\":[\"native\"]}}\n"
        ),
    )
    .expect("write project.json");
    fs::write(root.join("src/main.mfb"), format!("{PRELUDE}\n{body}")).expect("write source");
    root
}

/// Build `body` and run it `runs` times, handing every run's output to `check`
/// (which returns a failure description, or `None`).
fn run_each(name: &str, body: &str, runs: usize, check: impl Fn(&Output) -> Option<String>) {
    let project = project(name, body);
    let exe = common::build_project(&project);
    let failures: Vec<String> = (0..runs)
        .filter_map(|run| {
            let output = Command::new(&exe).output().expect("run program");
            check(&output).map(|failure| format!("run {run}: {failure}"))
        })
        .collect();
    let _ = fs::remove_dir_all(&project);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every run exits `code` with exactly `stdout` and nothing on stderr.
fn quiet(code: i32, stdout: &'static str) -> impl Fn(&Output) -> Option<String> {
    move |output| {
        let out = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        (output.status.code() != Some(code) || out != stdout || !err.is_empty()).then(|| {
            format!(
                "want exit {code}, stdout {stdout:?}, no stderr; got {}, stdout {out:?}, stderr {err:?}",
                common::exit_description(&output.status)
            )
        })
    }
}

/// Every run exits 0 with `stdout`, and stderr carries one worker report with `code`.
fn reports(stdout: &'static str, code: &'static str) -> impl Fn(&Output) -> Option<String> {
    move |output| {
        let out = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        let reported = err.matches("Thread:   0x").count() == 1
            && err.contains(&format!("Error:    {code}\n"));
        (!output.status.success() || out != stdout || !reported).then(|| {
            format!(
                "want exit 0, stdout {stdout:?}, one worker report of {code}; got {}, \
                 stdout {out:?}, stderr {err:?}",
                common::exit_description(&output.status)
            )
        })
    }
}

/// `main` returns while its worker waits in `receive`. The drop at `main`'s exit
/// cancels the worker, and the 400 closes after it give the worker every chance to
/// reach its report: it must not write one.
#[test]
fn returning_from_main_cancels_a_waiting_worker_silently() {
    run_each(
        "b1142_main_returns",
        "\
FUNC main AS Integer
  LET slow AS List OF RES Db = openMany(400)
  RES t AS Thread OF String TO Integer = thread::start(waitForever, \"seed\", 1, 1)
  os::sleep(20)
  io::print(\"done\")
  RETURN 0
END FUNC
",
        10,
        quiet(0, "done\n"),
    );
}

/// The same through `main`'s error exit: the program's own failure is reported (by
/// the main thread, `Thread:   0x00000000`), the cancelled worker's is not.
#[test]
fn main_failing_cancels_a_waiting_worker_silently() {
    run_each(
        "b1142_main_fails",
        "\
FUNC main AS Integer
  LET slow AS List OF RES Db = openMany(400)
  RES t AS Thread OF String TO Integer = thread::start(waitForever, \"seed\", 1, 1)
  os::sleep(20)
  FAIL error(77, \"main gives up\")
  RETURN 0
END FUNC
",
        10,
        |output| {
            let err = String::from_utf8_lossy(&output.stderr);
            (output.status.code() != Some(255)
                || err.matches("Thread:   0x").count() != 1
                || !err.contains("Thread:   0x00000000\n")
                || !err.contains("main gives up"))
            .then(|| {
                format!(
                    "want exit 255 and only main's report; got {}, stderr {err:?}",
                    common::exit_description(&output.status)
                )
            })
        },
    );
}

/// `os::exit` from below `main`: every frame's cleanups run on the way out, `main`'s
/// drop cancels the worker, and the process ends with the code, quietly.
#[test]
fn os_exit_cancels_a_waiting_worker_silently() {
    run_each(
        "b1142_os_exit",
        "\
FUNC leave AS Nothing
  io::print(\"leaving\")
  os::exit(3)
END FUNC

FUNC main AS Integer
  LET slow AS List OF RES Db = openMany(400)
  RES t AS Thread OF String TO Integer = thread::start(waitForever, \"seed\", 1, 1)
  os::sleep(20)
  leave()
  RETURN 0
END FUNC
",
        10,
        quiet(3, "leaving\n"),
    );
}

/// A worker that fails on its own while the program runs still reports, at once.
#[test]
fn a_worker_failing_before_exit_still_reports() {
    run_each(
        "b1142_worker_fails",
        "\
ISOLATED FUNC failFast(t AS ThreadWorker OF String TO Integer, seed AS String) AS Integer
  FAIL error(77, \"worker gives up\")
  RETURN 0
END FUNC

FUNC main AS Integer
  RES t AS Thread OF String TO Integer = thread::start(failFast, \"seed\", 1, 1)
  os::sleep(300)
  io::print(\"done\")
  RETURN 0
END FUNC
",
        3,
        reports("done\n", "77"),
    );
}

/// A drop that is not the program's exit — a helper's scope end — still cancels
/// with a report: only the exit is silent.
#[test]
fn a_worker_cancelled_by_a_drop_before_exit_still_reports() {
    run_each(
        "b1142_drop_before_exit",
        "\
FUNC scenario AS Nothing
  RES t AS Thread OF String TO Integer = thread::start(waitForever, \"seed\", 1, 1)
  os::sleep(20)
END FUNC

FUNC main AS Integer
  scenario()
  os::sleep(300)
  io::print(\"done\")
  RETURN 0
END FUNC
",
        3,
        reports("done\n", "7-705-0009"),
    );
}
