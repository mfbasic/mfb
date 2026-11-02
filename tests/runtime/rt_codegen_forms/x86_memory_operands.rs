//! plan-171-J — the x86 combine rules' forms (moved out of
//! `rt_codegen_forms.rs` unchanged by plan-188-B, which took that file past the
//! 1,000-line test-file budget).

use super::common::{build_ncode_opt, temp_project};
use super::{functions, ops};
use serde_json::Value;

/// plan-171-J: the x86 combine rules' forms.
const X86_MEMORY_OPERANDS: &str =
    include_str!("../../rt-behavior/collections/x86-memory-operand-forms/src/main.mfb");

/// Every op in the dump, across every function.
fn all_ops(ncode: &Value) -> Vec<String> {
    functions(ncode)
        .iter()
        .flat_map(|f| ops(f).map(str::to_string).collect::<Vec<_>>())
        .collect()
}

#[test]
fn x86_memory_operands() {
    let project = temp_project("x86_memory_operand_forms", X86_MEMORY_OPERANDS);
    for target in ["linux-x86_64", "windows-x86_64"] {
        let formed = all_ops(&build_ncode_opt(
            &project,
            target,
            "x86_memory_operand_forms",
            "1",
        ));
        let has = |op: &str| formed.iter().any(|o| o == op);
        assert!(has("add_mem"), "{target}: -O1 folds a reload into an add");
        assert!(
            formed.iter().any(|o| o.ends_with("_idx")),
            "{target}: -O1 forms a scaled-index access"
        );
        assert!(has("add_shift"), "{target}: -O1 forms a lea shift-add");
        let plain = all_ops(&build_ncode_opt(
            &project,
            target,
            "x86_memory_operand_forms",
            "0",
        ));
        assert!(
            !plain
                .iter()
                .any(|o| o.ends_with("_mem") || o.ends_with("_idx") || o == "add_shift"),
            "{target}: -O0 forms none"
        );
    }
    // The memory-operand forms are x86's alone.
    let aarch64 = all_ops(&build_ncode_opt(
        &project,
        "linux-aarch64",
        "x86_memory_operand_forms",
        "1",
    ));
    assert!(!aarch64.iter().any(|o| o.ends_with("_mem")));
    let _ = std::fs::remove_dir_all(&project);
}
