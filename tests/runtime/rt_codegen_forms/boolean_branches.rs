//! plan-190-B — Boolean materialization elimination. At `-O1` the fixture
//! `tests/rt-behavior/control-flow/boolean-branch-threading`'s `andChain`
//! (`IF a < b AND b < c`), `keyCheck` (`IF collections::hasKey(m, k)`) and
//! `floatLess` (`IF x < y` on Float) put no Boolean in a register on any
//! target: no `cset`, no riscv64 `slt`/`sltu`, no Boolean `mov_imm` — each
//! path branches straight to the test's outcome. At `-O0` each function still
//! materializes its Boolean.

use super::common::{build_ncode_opt, temp_project};
use super::{field, function};
use serde_json::Value;

const BOOLEAN_BRANCHES: &str =
    include_str!("../../rt-behavior/control-flow/boolean-branch-threading/src/main.mfb");

const THREADED: &[&str] = &["andChain", "keyCheck", "floatLess"];

fn boolean_dump(target: &str, level: &str) -> Value {
    let project = temp_project("boolean_branch_threading", BOOLEAN_BRANCHES);
    let ncode = build_ncode_opt(&project, target, "boolean_branch_threading", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

/// The instructions of `function` that put a Boolean in a register.
fn materializations(function: &Value) -> Vec<String> {
    function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .filter(|instruction| {
            let op = field(instruction, "op").unwrap_or_default();
            matches!(op, "cset" | "rv.slt" | "rv.sltu")
                || (op == "mov_imm" && field(instruction, "type") == Some("Boolean"))
        })
        .map(Value::to_string)
        .collect()
}

#[test]
fn boolean_joins_branch_without_materializing_on_every_target() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
        "linux-riscv64",
    ] {
        let o1 = boolean_dump(target, "1");
        let o0 = boolean_dump(target, "0");
        for name in THREADED {
            let threaded = materializations(function(&o1, name, target));
            assert!(
                threaded.is_empty(),
                "{target}: -O1 {name} materializes its Boolean: {threaded:?}"
            );
            assert!(
                !materializations(function(&o0, name, target)).is_empty(),
                "{target}: -O0 {name} keeps its Boolean"
            );
        }
    }
}
