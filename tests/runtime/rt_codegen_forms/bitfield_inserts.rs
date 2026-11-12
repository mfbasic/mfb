//! plan-189-D — bit-field inserts. At `-O1` on AArch64 each insert function of
//! `tests/rt-behavior/bits/bitfield-insert-forms` is one `bfi`/`bfxil` (with
//! at most a copy), and so is the arena's size-class computation in every
//! program; at `-O0`, and on x86-64 and riscv64 at any level, neither op
//! appears. The program prints the same at every level (and what the base
//! compiler printed, which the fixture's `build.log` golden pins).

use super::common::{build_ncode_opt, build_project_opt, temp_project};
use super::{function, functions, ops};
use serde_json::Value;

const BITFIELD_INSERT: &str =
    include_str!("../../rt-behavior/bits/bitfield-insert-forms/src/main.mfb");

/// Each insert function and the op it must become.
const INSERTS: &[(&str, &str)] = &[
    ("byteAt8", "bfi"),
    ("lowHalf", "bfxil"),
    ("topFrom12", "bfi"),
    ("highWord", "bfi"),
    ("lowFromMiddle", "bfxil"),
    ("lowFromTop", "bfxil"),
    ("utf8Pair", "bfi"),
];

fn insert_dump(target: &str, level: &str) -> Value {
    let project = temp_project("bitfield_insert_forms", BITFIELD_INSERT);
    let ncode = build_ncode_opt(&project, target, "bitfield_insert_forms", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn inserts(ncode: &Value) -> usize {
    functions(ncode)
        .iter()
        .map(|f| ops(f).filter(|op| matches!(*op, "bfi" | "bfxil")).count())
        .sum()
}

#[test]
fn field_inserts_are_one_bfi_or_bfxil_on_aarch64_only() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let o1 = insert_dump(target, "1");
        for (name, op) in INSERTS {
            let body = function(&o1, name, target);
            assert_eq!(
                ops(body).filter(|o| o == op).count(),
                1,
                "{target}: {name} is one {op}"
            );
            // `utf8Pair`'s mask clears more than the field, so it stays.
            let kept = usize::from(*name == "utf8Pair");
            assert_eq!(
                ops(body).filter(|o| *o == "and_imm").count(),
                kept,
                "{target}: {name}'s and_imm"
            );
            for gone in ["lsl_imm", "lsr_imm", "ubfx", "ubfiz", "orr", "eor"] {
                assert_eq!(
                    ops(body).filter(|o| *o == gone).count(),
                    0,
                    "{target}: {name} keeps no {gone}"
                );
            }
        }
        let sweep = function(&o1, "runtime.arena_sweep", target);
        assert!(
            ops(sweep).any(|op| op == "bfi"),
            "{target}: the arena's size class is a bfi"
        );
        assert_eq!(
            inserts(&insert_dump(target, "0")),
            0,
            "{target}: none at -O0"
        );
    }
    for target in ["linux-x86_64", "linux-riscv64", "windows-x86_64"] {
        assert_eq!(
            inserts(&insert_dump(target, "1")),
            0,
            "{target}: AArch64 only"
        );
    }
}

#[test]
fn field_inserts_print_the_same_at_every_level() {
    let project = temp_project("bitfield_insert_forms", BITFIELD_INSERT);
    let mut outputs = Vec::new();
    for level in ["0", "1", "2", "3"] {
        let exe = build_project_opt(&project, level);
        let output = std::process::Command::new(&exe)
            .output()
            .expect("run bitfield_insert_forms");
        assert!(output.status.success(), "-O{level} exits 0");
        outputs.push(String::from_utf8(output.stdout).expect("utf8"));
    }
    let _ = std::fs::remove_dir_all(&project);
    assert_eq!(outputs[0].lines().count(), 100);
    assert_eq!(outputs[0], outputs[1], "-O1 prints what -O0 does");
    assert_eq!(outputs[0], outputs[2], "-O2 prints what -O0 does");
    assert_eq!(outputs[0], outputs[3], "-O3 prints what -O0 does");
}
