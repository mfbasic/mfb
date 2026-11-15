//! plan-190-A — pre/post-index addressing. From `-O1` on AArch64 the row
//! "Pre/post-index addressing formation" folds a copy loop's address step into
//! the load beside it, never into a store (Correction 4); at `-O0` it is off,
//! and x86-64, riscv64 and Windows never receive a writeback access. The fixture's output at every
//! level is `rt_regalloc_levels_agree`'s.

use super::common::{mfb_exe, temp_project};
use serde_json::Value;
use std::process::Command;

const WRITEBACK_ADDRESSING: &str =
    include_str!("../../rt-behavior/memory/writeback-addressing/src/main.mfb");

/// One `-v -ncode` build of the fixture: the row's `-v` fire count (0 when the
/// row is not reported) and the dump's `_mfb_fn_main` and whole instruction list.
fn build(target: &str, level: &str) -> (u64, Vec<Value>, Vec<Value>) {
    let name = format!("writeback_{}_{level}", target.replace('-', "_"));
    let project = temp_project(&name, WRITEBACK_ADDRESSING);
    let output = Command::new(mfb_exe())
        .args(["build", "-v", "-ncode", "-O", level, "-target", target])
        .arg(&project)
        .output()
        .expect("run mfb build -v -ncode");
    let dump = std::fs::read_to_string(project.join(format!("{name}.ncode")));
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        output.status.success(),
        "-O{level} {target} build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let fired = text
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("Pre/post-index addressing formation: ")
        })
        .map(|count| count.trim().parse().expect("a count"))
        .unwrap_or(0);
    let dump: Value = serde_json::from_str(&dump.expect("read the -ncode dump")).expect("json");
    let functions = dump["functions"].as_array().expect("functions");
    let main = functions
        .iter()
        .find(|f| f["symbol"] == "_mfb_fn_main")
        .expect("_mfb_fn_main")["instructions"]
        .as_array()
        .expect("instructions")
        .clone();
    let all = functions
        .iter()
        .flat_map(|f| f["instructions"].as_array().expect("instructions").clone())
        .collect();
    (fired, main, all)
}

fn text<'a>(instruction: &'a Value, key: &str) -> &'a str {
    instruction[key].as_str().unwrap_or("")
}

/// Whether `instruction` is a writeback access through anything but `sp`: a
/// single `*_wb`, or a pre/post pair through another base.
fn writes_back_a_body_base(instruction: &Value) -> bool {
    let op = text(instruction, "op");
    op.ends_with("_wb")
        || (matches!(op, "stp" | "ldp")
            && text(instruction, "addressing") != "offset"
            && text(instruction, "base") != "sp")
}

#[test]
fn copy_steps_fold_into_their_accesses_on_aarch64_only() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let (fired, main, _) = build(target, "1");
        assert!(fired > 0, "{target} -O1: the row folded nothing");
        let has = |op: &str, mode: &str, offset: &dyn Fn(i64) -> bool| {
            main.iter().any(|i| {
                text(i, "op") == op
                    && text(i, "addressing") == mode
                    && offset(text(i, "offset").parse().expect("offset"))
            })
        };
        assert!(
            has("ldr_u8_wb", "post", &|o| o == 1),
            "{target}: the byte copy's load is post-indexed"
        );
        assert!(
            has("ldr_u64_wb", "post", &|o| o == 8),
            "{target}: the word copy's load is post-indexed"
        );
        assert!(
            ["ldr_u64_wb", "ldr_u8_wb"]
                .iter()
                .any(|op| has(op, "pre", &|o| o < 0)),
            "{target}: the backward copy's loads are pre-indexed downwards"
        );
        assert!(
            !main.iter().any(|i| {
                let op = text(i, "op");
                (op.starts_with("str") && op.ends_with("_wb"))
                    || (op == "stp" && text(i, "base") != "sp" && text(i, "addressing") != "offset")
            }),
            "{target}: no store writes its base back (Correction 4)"
        );
        let (fired, _, all) = build(target, "0");
        assert_eq!(fired, 0, "{target} -O0: the row is Level 1");
        assert!(
            !all.iter().any(writes_back_a_body_base),
            "{target} -O0: no writeback access"
        );
    }
    for target in ["linux-x86_64", "linux-riscv64", "windows-x86_64"] {
        let (fired, _, all) = build(target, "1");
        assert_eq!(fired, 0, "{target}: the row is AArch64 only");
        assert!(
            !all.iter().any(writes_back_a_body_base),
            "{target}: no writeback access"
        );
    }
}
