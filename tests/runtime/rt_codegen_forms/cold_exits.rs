//! plan-188-C — block layout. At `-O1` no compiled function keeps an error
//! construction (`bl _mfb_make_error_result`) on the fall-through path of a
//! conditional branch: the Hot/cold splitting row moved every such block to the
//! function's cold tail and inverted the branch. At `-O0` the inline shape
//! (`b.cc L; …; bl _mfb_make_error_result; …; L:`) is still there.

use super::common::{build_ncode_opt, temp_project};
use super::{field, functions};
use serde_json::Value;

const CONTROL_FLOW_IF: &str =
    include_str!("../../rt-behavior/control-flow/control-flow-if/src/main.mfb");

/// The compiled (MIR-lowered) functions: the hand-written runtime helpers
/// never pass through the MIR seam, so the row cannot see them.
fn compiled(function: &Value) -> bool {
    let symbol = field(function, "symbol").unwrap_or_default();
    symbol.starts_with("_mfb_fn_") || symbol.starts_with("_mfb_ifn_")
}

/// Error constructions sitting between a conditional branch and its target
/// label, across the compiled functions of `ncode`.
fn inline_error_builds(ncode: &Value) -> usize {
    let mut inline = 0;
    for function in functions(ncode).iter().filter(|f| compiled(f)) {
        let instructions = function["instructions"].as_array().expect("instructions");
        for (index, branch) in instructions.iter().enumerate() {
            let op = field(branch, "op").unwrap_or_default();
            if !(op.starts_with("b.") || op == "cbz" || op == "cbnz") {
                continue;
            }
            let Some(target) = field(branch, "target") else {
                continue;
            };
            let run: Vec<&Value> = instructions[index + 1..]
                .iter()
                .take_while(|i| field(i, "op") != Some("label"))
                .collect();
            let lands = instructions
                .get(index + 1 + run.len())
                .is_some_and(|label| field(label, "name") == Some(target));
            if lands
                && run.iter().any(|i| {
                    field(i, "op") == Some("bl")
                        && field(i, "target") == Some("_mfb_make_error_result")
                })
            {
                inline += 1;
            }
        }
    }
    inline
}

#[test]
fn cold_exits() {
    let project = temp_project("control_flow_if", CONTROL_FLOW_IF);
    let at = |level: &str| build_ncode_opt(&project, "macos-aarch64", "control_flow_if", level);
    let (o0, o1) = (at("0"), at("1"));
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        inline_error_builds(&o0) > 0,
        "-O0 keeps the error construction inline"
    );
    assert_eq!(
        inline_error_builds(&o1),
        0,
        "-O1 moves every error construction off the fall-through path"
    );
}
