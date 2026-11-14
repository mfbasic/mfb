//! bug-1491: a field read is accepted only on a type that has fields (a record,
//! `Error`/`ErrorLoc`, a `MapEntry`, a resource); every other known type is
//! rejected at the read with the located `TYPE_FIELD_ACCESS_REQUIRES_RECORD`.
//!
//! Before the fix `TypeEnv::check_member_access` rejected types from a list and let
//! everything else through as a silent `Unknown`: a `Thread`/`ThreadWorker` handle
//! or a `FUNC` value read as `t.output` reported nothing at the read. In a binding
//! the only report was the `Unknown` it left (`TYPE_UNKNOWN_VALUE`), as a builtin
//! argument it was the argument mismatch, and in a comparison nothing at all until
//! native lowering failed with `native code field access target ... is not a record
//! or variant`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

fn build_log(name: &str, source: &str) -> (bool, String) {
    let project = common::temp_project(name, source);
    let out = Command::new(common::mfb_exe())
        .arg("build")
        .arg(&project)
        .output()
        .expect("run mfb build");
    let _ = std::fs::remove_dir_all(&project);
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

const HEADER: &str = "IMPORT io\nIMPORT thread\n\nISOLATED FUNC work(w AS ThreadWorker OF Nothing TO Integer, n AS Integer) AS Integer\n";

fn thread_program(worker_body: &str, main_body: &str) -> String {
    format!(
        "{HEADER}{worker_body}  RETURN n\nEND FUNC\n\nFUNC twice(x AS Integer) AS Integer\n  RETURN x * 2\nEND FUNC\n\nFUNC main AS Integer\n  RES t AS Thread OF Nothing TO Integer = thread::start(work, 1)\n  LET f AS FUNC(Integer) AS Integer = twice\n{main_body}  RETURN 0\nEND FUNC\n"
    )
}

/// One bad read per position (binding, comparison, builtin argument) on a parent
/// `Thread` handle, a `ThreadWorker` handle and a `FUNC` value: each is the
/// located root diagnostic at its line, and nothing reaches native lowering.
#[test]
fn a_field_read_on_a_fieldless_type_is_rejected_at_the_read() {
    for (name, worker_body, main_body, line) in [
        (
            "thread_let",
            "",
            "  LET missing AS Integer = t.output\n  io::print(toString(missing))\n",
            15,
        ),
        (
            "thread_cmp",
            "",
            "  IF t.output = 1 THEN\n    io::print(\"eq\")\n  END IF\n",
            15,
        ),
        ("thread_arg", "", "  io::print(toString(t.output))\n", 15),
        (
            "worker_let",
            "  LET q AS Integer = w.inbox\n  io::print(toString(q))\n",
            "",
            5,
        ),
        (
            "func_cmp",
            "",
            "  IF f.arity = 1 THEN\n    io::print(\"f\")\n  END IF\n",
            15,
        ),
    ] {
        let (ok, log) = build_log(name, &thread_program(worker_body, main_body));
        assert!(!ok, "{name}: the build must fail:\n{log}");
        assert!(
            log.contains(&format!("main.mfb:{line} error["))
                && log.contains("TYPE_FIELD_ACCESS_REQUIRES_RECORD"),
            "{name}: expected the located field-access diagnostic at line {line}, got:\n{log}"
        );
        assert!(
            !log.contains("while lowering") && !log.contains("native code"),
            "{name}: nothing may reach lowering:\n{log}"
        );
    }
}

/// The thread's removed `result` field keeps its own, more precise rule.
#[test]
fn a_thread_result_read_keeps_its_removed_field_rule() {
    let (ok, log) = build_log(
        "thread_result",
        &thread_program(
            "",
            "  LET r AS Integer = t.result\n  io::print(toString(r))\n",
        ),
    );
    assert!(!ok, "the build must fail:\n{log}");
    assert!(
        log.contains("main.mfb:15 error[") && log.contains("TYPE_THREAD_RESULT_REMOVED"),
        "{log}"
    );
    assert!(!log.contains("TYPE_FIELD_ACCESS_REQUIRES_RECORD"), "{log}");
}

/// Field-bearing types still read: a record field, an `Error`'s fields inside a
/// `TRAP`, and a map loop's `MapEntry`.
#[test]
fn a_field_read_on_a_field_bearing_type_still_builds() {
    let source = "IMPORT io\n\nTYPE Point\n  x AS Integer\nEND TYPE\n\nFUNC main AS Integer\n  LET p AS Point = Point[x := 3]\n  io::print(toString(p.x))\n  LET m AS Map OF String TO Integer = Map OF String TO Integer { \"a\" := 1 }\n  FOR EACH e IN m\n    io::print(e.key)\n  NEXT\n  LET v AS Integer = toInteger(\"x\") TRAP(err)\n    io::print(err.message)\n    RETURN 0\n  END TRAP\n  RETURN v\nEND FUNC\n";
    let (ok, log) = build_log("field_bearing", source);
    assert!(ok, "field-bearing reads must build:\n{log}");
}
