//! The capability check looks inside every statement shape for runtime calls.
//!
//! A backend that does not implement a runtime call must refuse the program, and
//! a call hidden in a `DO ... LOOP UNTIL` body or condition, or in the code of
//! `os::exit`, is as much a call as one at the top of `main`. A walker that skips a
//! statement shape lets such a program through to a lowering that aborts.

use super::*;
use crate::target::BackendCapabilities;
use crate::testutil::{nir_for_src, CodeTarget};

const NOTHING_IMPLEMENTED: BackendCapabilities = BackendCapabilities { runtime_calls: &[] };

fn refusal_for(statements: &str) -> String {
    let source =
        format!("IMPORT io\nIMPORT os\n\nFUNC main AS Integer\n{statements}  RETURN 0\nEND FUNC\n");
    let module = nir_for_src(
        &source,
        CodeTarget::LinuxX86_64,
        crate::target::NativeBuildMode::Console,
    )
    .expect("the program lowers to NIR");
    validate_capabilities(&module, &NOTHING_IMPLEMENTED)
        .expect_err("a backend that implements nothing refuses the program")
}

#[test]
fn a_runtime_call_in_a_do_until_body_is_found() {
    assert_eq!(
        refusal_for("  DO\n    io::print(\"x\")\n  LOOP UNTIL TRUE\n"),
        "native backend does not support runtime call 'io.print'"
    );
}

#[test]
fn a_runtime_call_in_a_do_until_condition_is_found() {
    assert_eq!(
        refusal_for("  DO\n  LOOP UNTIL io::isOutputTerminal()\n"),
        "native backend does not support runtime call 'io.isOutputTerminal'"
    );
}

#[test]
fn a_runtime_call_in_the_exit_code_of_os_exit_is_found() {
    assert_eq!(
        refusal_for("  os::exit(len(io::readLine()))\n"),
        "native backend does not support runtime call 'io.readLine'"
    );
}

/// bug-1508: a `CASE` value is evaluated when its arm is tried, so a call that only a value
/// holds is as much a call as one in the arm's body (the body's `io.print` is reached
/// second, so the first refusal names the value's call).
#[test]
fn a_runtime_call_in_a_case_value_is_found() {
    assert_eq!(
        refusal_for(
            "  LET n = 3\n  MATCH n\n    CASE 1, len(io::readLine()) : io::print(\"x\")\n    CASE ELSE : io::print(\"y\")\n  END MATCH\n"
        ),
        "native backend does not support runtime call 'io.readLine'"
    );
}
