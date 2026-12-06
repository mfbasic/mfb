//! bug-2050: the `MFB_MOUSE_INJECT` test affordance of `term::enableMouse` and
//! `canvas::enableMouse` reads the environment under the runtime env lock.
//!
//! The runtime's one rule for the process environment is that every path that reads it
//! holds the lock `os::setEnv`/`os::unsetEnv` hold (`mfb spec stdlib os`, Concurrency):
//! musl's `setenv` frees the value string and the `environ` array a bare `getenv` and
//! the byte walk after it are reading. The affordance called `getenv` and walked the
//! value with no lock. The lock now covers the read AND the walk (the walk reads the
//! libc-owned value), so in each enabling member's emitted code the lock call comes
//! before `getenv` and the unlock after the last call the walk makes.
//!
//! The behaviour needs a musl box and a racing `setEnv`; this is the shape that makes it
//! hold on every POSIX target, checked on the code each target emits. Windows has no
//! affordance (its environment API is UTF-16) and takes no lock.

#[path = "../common/mod.rs"]
mod common;
use common::*;

const TERM_PROGRAM: &str = "IMPORT term\n\nFUNC main AS Integer\n  term::on()\n  \
term::enableMouse(TRUE)\n  term::off()\n  RETURN 0\nEND FUNC\n";

const CANVAS_PROGRAM: &str = "IMPORT app\nIMPORT canvas\n\nFUNC main AS Nothing\n  \
app::setMode(app::Mode.Canvas)\n  canvas::enableMouse(TRUE)\nEND FUNC\n";

/// The targets whose helper carries the affordance: every POSIX one.
const POSIX_TARGETS: &[&str] = &[
    "macos-aarch64",
    "linux-aarch64",
    "linux-x86_64",
    "linux-riscv64",
];

/// The POSIX targets with an app mode, which `canvas::` needs (riscv64 has none).
const POSIX_APP_TARGETS: &[&str] = &["macos-aarch64", "linux-aarch64", "linux-x86_64"];

/// Indices, in `function`'s instructions, of every call whose target names `needle`.
fn calls(function: &serde_json::Value, needle: &str) -> Vec<usize> {
    function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .enumerate()
        .filter(|(_, instruction)| {
            instruction["op"] == "bl"
                && instruction["target"]
                    .as_str()
                    .is_some_and(|target| target.contains(needle))
        })
        .map(|(index, _)| index)
        .collect()
}

fn assert_getenv_is_locked(dump: &serde_json::Value, helper: &str, target: &str) {
    let function = dump["functions"]
        .as_array()
        .expect("functions")
        .iter()
        .find(|function| function["name"] == helper)
        .unwrap_or_else(|| panic!("{target}: no `{helper}` in the dump"));
    let getenv = calls(function, "getenv");
    assert_eq!(getenv.len(), 1, "{target}: {helper} calls getenv once");
    let getenv = getenv[0];
    let locks = calls(function, "pthread_mutex_lock");
    let unlocks = calls(function, "pthread_mutex_unlock");
    assert_eq!(
        (locks.len(), unlocks.len()),
        (1, 1),
        "{target}: {helper} takes and releases the env lock once"
    );
    assert!(
        locks.iter().any(|lock| *lock < getenv),
        "{target}: {helper} calls getenv without the env lock held (locks at {locks:?}, \
         getenv at {getenv})"
    );
    // The value `getenv` returned is read by the walk after it, and the walk stamps each
    // event it decodes with the clock: the unlock comes after every clock call that
    // follows the read (the code past it, the disable arm, makes none), and there is
    // at least one, so the check is not vacuous.
    let clocks: Vec<usize> = calls(function, "clock_gettime")
        .into_iter()
        .filter(|call| *call > getenv)
        .collect();
    assert!(
        !clocks.is_empty(),
        "{target}: {helper} decodes the value without the clock the walk stamps events with"
    );
    let last_clock = *clocks.last().unwrap();
    assert!(
        unlocks.iter().any(|unlock| *unlock > last_clock),
        "{target}: {helper} releases the env lock before the walk of getenv's value ends \
         (unlocks at {unlocks:?}, getenv at {getenv}, clock calls after it at {clocks:?})"
    );
}

#[test]
fn term_enable_mouse_reads_its_inject_variable_under_the_env_lock() {
    for target in POSIX_TARGETS {
        let project = temp_project("bug2050_term", TERM_PROGRAM);
        let dump = build_ncode(&project, target, "bug2050_term");
        assert_getenv_is_locked(&dump, "runtime.term.enableMouse", target);
    }
}

#[test]
fn canvas_enable_mouse_reads_its_inject_variable_under_the_env_lock() {
    for target in POSIX_APP_TARGETS {
        let project = temp_project("bug2050_canvas", CANVAS_PROGRAM);
        let dump = build_ncode_app(&project, target, "bug2050_canvas");
        assert_getenv_is_locked(&dump, "runtime.canvas.enableMouse", target);
    }
}
