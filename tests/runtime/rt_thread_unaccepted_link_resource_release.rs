//! bug-1134: releasing a thread whose resource queue still holds a user-declared
//! `RESOURCE … CLOSE BY <LINK fn>` nobody accepted must close it, not jump through
//! a null pointer.
//!
//! The final release of a control block (`_mfb_rt_thread_block_release`) drops every
//! message still in a queue with the queue's drop function, run with the pinned arena
//! register on the BLOCK arena. For a resource record still open, that drop calls the
//! resource's close op. A user resource's close op is a `LINK` thunk, and a `LINK`
//! thunk loads its `dlsym`-resolved target from the writable globals region addressed
//! off the arena register (`ENTRY_GLOBALS_OFFSET + slot * 8`). The block arena's state
//! was only `ARENA_STATE_SIZE` bytes and its `LINK` slots were never filled, so the
//! close read a word past the allocation and branched to it: address 0, SIGSEGV.
//! Built-in resources (`fs::File`) close through a libc import and never touched the
//! slot, which is why `thread-resource-transfer-fail-leak` never saw it.
//!
//! It crashed whichever side released last. `native-resource-transfer-fail-usable-rt`
//! hit it only under load: `main` returns while its worker waits in `receive`, the drop
//! cancels the worker, and the program usually `_exit`s before the cancelled worker
//! reaches its release. On a loaded box the worker got there first (8 to 12 of 40 runs
//! on riscv64, 1 to 2 of 40 on aarch64), printed its `ErrInterrupted` report and
//! segfaulted. The cases below force each ordering, so they fail every run.
//!
//! `mfb spec threading queue-semantics` § Cleanup: on final release a resource's drop
//! closes a record that is still open, so a transfer nobody accepted does not leak its
//! OS handle.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// The program's `Db` resource, its `LINK` block, and a worker entry that waits for
/// one inbound message, never accepting the resource the parent transferred.
const PRELUDE: &str = "\
IMPORT io
IMPORT os
IMPORT thread

RESOURCE Db CLOSE BY sql::close THREAD_SENDABLE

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

/// Build and run `body` `runs` times; every run must exit 0 with `stdout` and an
/// empty stderr.
fn assert_runs_clean(name: &str, body: &str, stdout: &str, runs: usize) {
    let project = project(name, body);
    let exe = common::build_project(&project);
    let mut failures = Vec::new();
    for run in 0..runs {
        let output = Command::new(&exe).output().expect("run program");
        let out = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() || out != stdout || !err.is_empty() {
            failures.push(format!(
                "run {run}: want exit 0, stdout {stdout:?}, no stderr; got {}, stdout {out:?}, stderr {err:?}",
                common::exit_description(&output.status)
            ));
        }
    }
    let _ = fs::remove_dir_all(&project);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The handle side releases last: the worker gives up waiting and returns, `waitFor`
/// joins it, and the parent's drop at scope exit frees the block and closes the `Db`
/// still in the resource queue.
#[test]
fn the_parent_drop_closes_an_unaccepted_link_resource() {
    assert_runs_clean(
        "b1134_parent_releases",
        "\
ISOLATED FUNC waitOnce(t AS ThreadWorker OF String RES Db TO Integer, seed AS String) AS Integer
  LET s AS String = thread::receive(t, 50) TRAP(e)
    RECOVER \"none\"
  END TRAP
  RETURN 7
END FUNC

FUNC scenario AS Integer
  RES t AS Thread OF String RES Db TO Integer = thread::start(waitOnce, \"seed\", 1, 1)
  RES fill AS Db = sql::open(\":memory:\")
  thread::transfer(t, fill, 1000)
  RETURN thread::waitFor(t)
END FUNC

FUNC main AS Integer
  io::print(\"joined \" & toString(scenario()))
  RETURN 0
END FUNC
",
        "joined 7\n",
        3,
    );
}

/// The worker releases last: the parent drops the view of a worker blocked in
/// `receive`, then keeps running long enough for the cancelled worker to finish and
/// free the block itself. The worker traps its `ErrInterrupted`, so a clean run
/// writes nothing to stderr.
#[test]
fn the_cancelled_worker_closes_an_unaccepted_link_resource() {
    assert_runs_clean(
        "b1134_worker_releases",
        "\
ISOLATED FUNC waitForever(t AS ThreadWorker OF String RES Db TO Integer, seed AS String) AS Integer
  LET s AS String = thread::receive(t, 60000)
  RETURN 0
  TRAP(e)
    RETURN 1
  END TRAP
END FUNC

FUNC scenario AS Nothing
  RES t AS Thread OF String RES Db TO Integer = thread::start(waitForever, \"seed\", 1, 1)
  RES fill AS Db = sql::open(\":memory:\")
  thread::transfer(t, fill, 1000)
END FUNC

FUNC main AS Integer
  scenario()
  os::sleep(300)
  io::print(\"done\")
  RETURN 0
END FUNC
",
        "done\n",
        3,
    );
}
