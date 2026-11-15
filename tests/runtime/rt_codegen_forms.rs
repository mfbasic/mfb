//! plan-171: the instruction forms the native backends emit, read from the
//! `-ncode` dump of a program built for each target. Every plan-171 letter adds
//! the forms it teaches the backends here.
//!
//! plan-171-A — AArch64 load/store pairs. A frame saves its two bottom
//! callee-saved slots with one `stp` and restores them with one `ldp`; every
//! other save is a single `str`/`ldr` (bug-1113: a save/restore round trip
//! through a pair access loses store-to-load forwarding on Apple M2). x86-64
//! and riscv64 have no pair form and never receive one.
//!
//! plan-171-B — compare-and-branch forms. A compare with zero becomes `cbz`/
//! `cbnz` (and a sign test `tbz`/`tbnz #63`) on AArch64, a single-bit test
//! `tbz`/`tbnz` on every target; x86-64 and riscv64 never receive `cbz`. At
//! `-O0` the row forms nothing.
//!
//! plan-171-C — logical immediates. An `and`/`or`/`xor` with a constant the
//! target can encode is one `and_imm`/`orr_imm`/`eor_imm` (AArch64 bitmask
//! immediates, x86-64 sign-extended imm32, riscv64 12-bit signed); any other
//! constant stays a `mov_imm` and the register form. At `-O0` nothing combines.
//!
//! plan-171-E — if-conversion. At `-O3` an `IF` whose arms each assign one
//! integer value to the same variable is a compare and one `csel`/`cset` on
//! AArch64 and x86-64, with no branch; at `-O1` it keeps the branch, and on
//! riscv64 it keeps it at every level. An arm that calls or loads never
//! converts.
//!
//! plan-171-G — combined forms. On AArch64 at `-O1` an address computed and
//! then dereferenced folds into the access (register offset, or the constant
//! offset), and shift/multiply/mask/select pairs become one instruction; none
//! appears at `-O0` or on x86-64 and riscv64.
//!
//! plan-188-A — division by a constant. At `-O1` an Integer/Byte `/` or `MOD`
//! by a literal other than `0`/`-1` is a multiply-high and shifts with no
//! divide-by-zero or `MIN / -1` check, and the runtime's int-to-string digit
//! loop divides by 10 the same way; at `-O0` both keep `sdiv`/`udiv` and the
//! checks.
//!
//! plan-171-H — shared function exits. At `-O1` on AArch64 and x86-64 a
//! function's error exits that end alike keep one copy of the tail and every
//! other branches to it (`b shared_exit_N`, or the propagation test inverted
//! to it); its success exits keep their own epilogue, `fib`'s base case
//! included (Correction 11). At `-O0`, and on riscv64 at every level, each
//! exit keeps its own epilogue.
//!
//! plan-188-B — checked-operation fusion: `rt_codegen_forms/checked_op_fusion.rs`.
//! plan-189-B — flag reuse from arithmetic: `rt_codegen_forms/flag_reuse.rs`.
//!
//! plan-188-C — block layout (cold exits out of line): `rt_codegen_forms/cold_exits.rs`.
//!
//! plan-189-A — switch lowering strategies (sparse `MATCH`): `rt_codegen_forms/match_switch.rs`.
//! plan-189-F — non-adjacent load/store pairs: `rt_codegen_forms/distant_pairs.rs`.
//! plan-190-B — Boolean materialization elimination: `rt_codegen_forms/boolean_branches.rs`.
//!
//! plan-188-D — identical code folding. At `-O1` two functions with identical
//! finished code are one symbol in the dump on every target, and the program
//! prints the same as at `-O0`, where both symbols remain.

#[path = "../common/mod.rs"]
mod common;
use common::{build_ncode, build_ncode_opt, build_project_opt, temp_project};
use serde_json::Value;

#[path = "rt_codegen_forms/bitfield_inserts.rs"]
mod bitfield_inserts;
#[path = "rt_codegen_forms/boolean_branches.rs"]
mod boolean_branches;
#[path = "rt_codegen_forms/checked_op_fusion.rs"]
mod checked_op_fusion;
#[path = "rt_codegen_forms/cold_exits.rs"]
mod cold_exits;
#[path = "rt_codegen_forms/distant_pairs.rs"]
mod distant_pairs;
#[path = "rt_codegen_forms/flag_reuse.rs"]
mod flag_reuse;
#[path = "rt_codegen_forms/match_switch.rs"]
mod match_switch;
#[path = "rt_codegen_forms/x86_memory_operands.rs"]
mod x86_memory_operands;

/// The `tests/rt-behavior/functions/frame-pair-saves` program: `mix` keeps
/// seven values live across its calls, so its frame saves x21–x27 and `lr`.
const FRAME_PAIR_SAVES: &str =
    include_str!("../rt-behavior/functions/frame-pair-saves/src/main.mfb");

fn dump(target: &str) -> Value {
    let project = temp_project("frame_pair_saves", FRAME_PAIR_SAVES);
    let ncode = build_ncode(&project, target, "frame_pair_saves");
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn functions(ncode: &Value) -> &Vec<Value> {
    ncode["functions"].as_array().expect("functions")
}

fn field<'a>(instruction: &'a Value, key: &str) -> Option<&'a str> {
    instruction.get(key).and_then(Value::as_str)
}

fn ops<'a>(function: &'a Value) -> impl Iterator<Item = &'a str> {
    function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .filter_map(|instruction| field(instruction, "op"))
}

/// An integer callee-saved register a frame records (`x19`–`x28`, or `lr`).
fn integer_save(register: &str) -> bool {
    register == "lr" || register.starts_with('x')
}

fn frame_saves_pair_only_the_bottom_two(target: &str) {
    let ncode = dump(target);
    let mix = functions(&ncode)
        .iter()
        .find(|f| f["name"] == "mix")
        .unwrap_or_else(|| panic!("{target}: no `mix` in the dump"));
    let saved = mix["frame"]["calleeSaved"].as_array().expect("calleeSaved");
    assert_eq!(
        saved.len(),
        8,
        "{target}: mix saves x21–x27 and lr: {saved:?}"
    );

    // Every function — compiled or runtime helper: its prologue (the leading
    // run of `sp` stores after the entry label and allocation) pairs at most
    // the first two saved registers, and every `ldp` of two saved registers
    // restores exactly that pair.
    for function in functions(&ncode) {
        let saved: Vec<&str> = function["frame"]["calleeSaved"]
            .as_array()
            .expect("calleeSaved")
            .iter()
            .filter_map(Value::as_str)
            .filter(|r| integer_save(r))
            .collect();
        let name = &function["name"];
        let instructions = function["instructions"].as_array().expect("instructions");
        let both_saved = |i: &Value, a: &str, b: &str| {
            field(i, "base") == Some("sp")
                && field(i, a).is_some_and(|r| saved.contains(&r))
                && field(i, b).is_some_and(|r| saved.contains(&r))
        };
        let bottom = |i: &Value, a: &str, b: &str| {
            saved.len() >= 2 && field(i, a) == Some(saved[0]) && field(i, b) == Some(saved[1])
        };
        let prologue: Vec<&Value> = instructions
            .iter()
            .skip_while(|i| field(i, "op") == Some("label"))
            .skip_while(|i| field(i, "op") == Some("sub_sp"))
            .take_while(|i| matches!(field(i, "op"), Some("stp" | "str_u64" | "str_q")))
            .collect();
        for (index, save) in prologue.iter().enumerate() {
            if field(save, "op") == Some("stp") && both_saved(save, "src", "src2") {
                assert!(
                    index == 0 && bottom(save, "src", "src2"),
                    "{target}: {name} pairs a save above the bottom two: {save}"
                );
            }
        }
        for load in instructions
            .iter()
            .filter(|i| field(i, "op") == Some("ldp"))
        {
            if both_saved(load, "dst", "dst2") {
                assert!(
                    bottom(load, "dst", "dst2"),
                    "{target}: {name} restores a pair above the bottom two: {load}"
                );
            }
        }
    }

    // `mix`'s frame: x21/x22 paired, the six above single.
    let ops: Vec<&str> = ops(mix).collect();
    let count = |op: &str| ops.iter().filter(|o| **o == op).count();
    let rets = count("ret");
    assert_eq!(count("stp"), 1, "{target}: mix prologue");
    assert_eq!(count("ldp"), rets, "{target}: one bottom `ldp` per return");
    let single_saves = mix["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .filter(|i| {
            field(i, "op") == Some("str_u64")
                && field(i, "base") == Some("sp")
                && field(i, "src").is_some_and(|r| saved.iter().any(|s| s == r))
        })
        .count();
    assert_eq!(single_saves, 6, "{target}: mix saves x23–x27 and lr singly");
}

#[test]
fn frame_saves_pair_only_the_bottom_two_on_macos_aarch64() {
    frame_saves_pair_only_the_bottom_two("macos-aarch64");
}

#[test]
fn frame_saves_pair_only_the_bottom_two_on_linux_aarch64() {
    frame_saves_pair_only_the_bottom_two("linux-aarch64");
}

#[test]
fn no_pair_form_reaches_x86_64_or_riscv64() {
    for target in ["linux-x86_64", "linux-riscv64", "windows-x86_64"] {
        let ncode = dump(target);
        for function in functions(&ncode) {
            assert!(
                ops(function).all(|op| op != "stp" && op != "ldp"),
                "{target}: {} carries a pair",
                function["name"]
            );
        }
    }
}

/// The `tests/rt-behavior/control-flow/branch-zero-and-bit-tests` program.
const BRANCH_TESTS: &str =
    include_str!("../rt-behavior/control-flow/branch-zero-and-bit-tests/src/main.mfb");

fn branch_dump(target: &str, level: &str) -> Value {
    let project = temp_project("branch_zero_and_bit_tests", BRANCH_TESTS);
    let ncode = build_ncode_opt(&project, target, "branch_zero_and_bit_tests", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn function<'a>(ncode: &'a Value, name: &str, target: &str) -> &'a Value {
    functions(ncode)
        .iter()
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("{target}: no `{name}` in the dump"))
}

/// The bits `function`'s `tbz`/`tbnz` test, sorted.
fn tested_bits(function: &Value) -> Vec<u32> {
    let mut bits: Vec<u32> = function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .filter(|i| matches!(field(i, "op"), Some("tbz" | "tbnz")))
        .filter_map(|i| field(i, "bit").and_then(|b| b.parse().ok()))
        .collect();
    bits.sort_unstable();
    bits.dedup();
    bits
}

#[test]
fn compare_with_zero_and_bit_tests_use_the_aarch64_forms() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let ncode = branch_dump(target, "1");
        let zero = function(&ncode, "zeroTest", target);
        assert!(ops(zero).any(|op| op == "cbz"), "{target}: IF x = 0");
        assert!(ops(zero).any(|op| op == "cbnz"), "{target}: IF x <> 0");
        assert_eq!(tested_bits(zero), vec![63], "{target}: the sign tests");
        let bits = function(&ncode, "bitTests", target);
        // plan-171-C: bit 63's mask is a bitmask immediate, so `and_imm`
        // leaves no mask register live and the sign-bit test forms too.
        assert_eq!(
            tested_bits(bits),
            vec![0, 10, 11, 30, 31, 62, 63],
            "{target}"
        );
        assert_eq!(
            tested_bits(function(&ncode, "far", target)),
            vec![11],
            "{target}"
        );
    }
}

#[test]
fn bit_tests_use_test_or_bt_on_x86_64_and_no_cbz_reaches_it() {
    for target in ["linux-x86_64", "windows-x86_64"] {
        let ncode = branch_dump(target, "1");
        let bits = function(&ncode, "bitTests", target);
        // Bit 63's mask is no 32-bit immediate on x86, so it is a `mov_imm`
        // into a register, and the test forms only where that register is
        // dead after it (plan-171-I: with eleven registers the allocation
        // decides; windows-x86_64 forms it, linux-x86_64 does not).
        let mut tested = tested_bits(bits);
        tested.retain(|&bit| bit != 63);
        assert_eq!(tested, vec![0, 10, 11, 30, 31, 62], "{target}");
        for f in functions(&ncode) {
            assert!(
                ops(f).all(|op| op != "cbz" && op != "cbnz"),
                "{target}: {} carries a cbz",
                f["name"]
            );
        }
    }
}

#[test]
fn bit_tests_use_a_scratch_shift_or_mask_on_riscv64() {
    let ncode = branch_dump("linux-riscv64", "1");
    let bits = function(&ncode, "bitTests", "linux-riscv64");
    assert_eq!(tested_bits(bits), vec![0, 10, 11, 30, 31, 62]);
    for f in functions(&ncode) {
        for i in f["instructions"].as_array().expect("instructions") {
            let op = field(i, "op");
            assert!(!matches!(op, Some("cbz" | "cbnz")), "{}: cbz", f["name"]);
            if matches!(op, Some("tbz" | "tbnz")) {
                assert!(field(i, "scratch").is_some(), "{}: {i}", f["name"]);
            }
        }
    }
}

#[test]
fn at_o0_no_compare_and_branch_form_is_formed() {
    for target in ["macos-aarch64", "linux-x86_64", "linux-riscv64"] {
        let ncode = branch_dump(target, "0");
        for f in functions(&ncode) {
            assert!(
                ops(f).all(|op| !matches!(op, "cbz" | "cbnz" | "tbz" | "tbnz")),
                "{target}: {} at -O0",
                f["name"]
            );
        }
    }
}

/// The `tests/rt-behavior/bits/logical-immediates` program.
const LOGICAL_IMMEDIATES: &str =
    include_str!("../rt-behavior/bits/logical-immediates/src/main.mfb");

fn logical_dump(target: &str, level: &str) -> Value {
    let project = temp_project("logical_immediates", LOGICAL_IMMEDIATES);
    let ncode = build_ncode_opt(&project, target, "logical_immediates", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

/// The constants `function` applies with `op_imm` (`and_imm`, …), and those it
/// applies by loading them (`mov_imm m` then `op` reading `m`), each sorted.
fn applied_constants(function: &Value, op: &str) -> (Vec<u64>, Vec<u64>) {
    let instructions = function["instructions"].as_array().expect("instructions");
    let immediate = format!("{op}_imm");
    let (mut inline, mut loaded) = (Vec::new(), Vec::new());
    for (at, i) in instructions.iter().enumerate() {
        if field(i, "op") == Some(immediate.as_str()) {
            inline.push(field(i, "imm").and_then(|v| v.parse().ok()).expect("imm"));
        } else if field(i, "op") == Some(op) {
            let operands = [field(i, "lhs"), field(i, "rhs")];
            let load =
                instructions[..at].iter().rev().take(8).find(|m| {
                    field(m, "op") == Some("mov_imm") && operands.contains(&field(m, "dst"))
                });
            if let Some(load) = load {
                loaded.push(
                    field(load, "value")
                        .and_then(|v| v.parse().ok())
                        .expect("value"),
                );
            }
        }
    }
    inline.sort_unstable();
    loaded.sort_unstable();
    (inline, loaded)
}

/// `andMasks`' constants, as the 64-bit patterns the dump spells.
const AND_255: u64 = 255;
const AND_2047: u64 = 2047;
const AND_2048: u64 = 2048;
const AND_MINUS_2048: u64 = (-2048i64) as u64;
const AND_I32_MAX: u64 = 0x7fff_ffff;
const AND_U32_MAX: u64 = 0xffff_ffff;
const AND_FIVES: u64 = 0x5555_5555_5555_5555;
const AND_F0: u64 = 0xf0f0_f0f0_f0f0_f0f0;
const AND_IRREGULAR: u64 = 0x1_2345_6789;

fn sorted(mut values: Vec<u64>) -> Vec<u64> {
    values.sort_unstable();
    values
}

#[test]
fn aarch64_applies_every_bitmask_immediate_inline() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let ncode = logical_dump(target, "1");
        let masks = function(&ncode, "andMasks", target);
        assert_eq!(
            applied_constants(masks, "and"),
            (
                sorted(vec![
                    AND_255,
                    AND_2047,
                    AND_2048,
                    AND_MINUS_2048,
                    AND_I32_MAX,
                    AND_U32_MAX,
                    AND_FIVES,
                    AND_F0
                ]),
                sorted(vec![0, AND_IRREGULAR])
            ),
            "{target}"
        );
        // `x XOR -1` has no bitmask encoding (all ones).
        let xor = function(&ncode, "xorMasks", target);
        assert!(
            applied_constants(xor, "eor").1.contains(&u64::MAX),
            "{target}"
        );
    }
}

#[test]
fn x86_64_applies_every_sign_extended_imm32_inline() {
    for target in ["linux-x86_64", "windows-x86_64"] {
        let ncode = logical_dump(target, "1");
        let masks = function(&ncode, "andMasks", target);
        assert_eq!(
            applied_constants(masks, "and"),
            (
                sorted(vec![
                    0,
                    AND_255,
                    AND_2047,
                    AND_2048,
                    AND_MINUS_2048,
                    AND_I32_MAX
                ]),
                sorted(vec![AND_U32_MAX, AND_FIVES, AND_F0, AND_IRREGULAR])
            ),
            "{target}"
        );
        let xor = function(&ncode, "xorMasks", target);
        assert!(
            applied_constants(xor, "eor").0.contains(&u64::MAX),
            "{target}"
        );
    }
}

#[test]
fn riscv64_applies_every_twelve_bit_immediate_inline() {
    let ncode = logical_dump("linux-riscv64", "1");
    let masks = function(&ncode, "andMasks", "linux-riscv64");
    assert_eq!(
        applied_constants(masks, "and"),
        (
            sorted(vec![0, AND_255, AND_2047, AND_MINUS_2048]),
            sorted(vec![
                AND_2048,
                AND_I32_MAX,
                AND_U32_MAX,
                AND_FIVES,
                AND_F0,
                AND_IRREGULAR
            ])
        )
    );
    let xor = function(&ncode, "xorMasks", "linux-riscv64");
    assert!(applied_constants(xor, "eor").0.contains(&u64::MAX));
}

#[test]
fn at_o0_no_logical_immediate_is_formed() {
    for target in ["macos-aarch64", "linux-x86_64", "linux-riscv64"] {
        let ncode = logical_dump(target, "0");
        for f in functions(&ncode) {
            assert!(
                ops(f).all(|op| !matches!(op, "and_imm" | "orr_imm" | "eor_imm")),
                "{target}: {} at -O0",
                f["name"]
            );
        }
    }
}

/// The `tests/rt-behavior/operators/integer-compare-values` program.
const COMPARE_VALUES: &str =
    include_str!("../rt-behavior/operators/integer-compare-values/src/main.mfb");
/// The `tests/rt-behavior/math/min-max-abs-clamp-select` program.
const MIN_MAX_SELECT: &str =
    include_str!("../rt-behavior/math/min-max-abs-clamp-select/src/main.mfb");

fn select_dumps(target: &str) -> (Value, Value) {
    let compare = temp_project("integer_compare_values", COMPARE_VALUES);
    let math = temp_project("min_max_abs_clamp_select", MIN_MAX_SELECT);
    let dumps = (
        build_ncode(&compare, target, "integer_compare_values"),
        build_ncode(&math, target, "min_max_abs_clamp_select"),
    );
    let _ = std::fs::remove_dir_all(&compare);
    let _ = std::fs::remove_dir_all(&math);
    dumps
}

/// Whether `op` is a conditional branch on any target.
fn conditional_branch(op: &str) -> bool {
    (op.starts_with("b.") || op.starts_with("x86.j"))
        || matches!(op, "rv.br" | "cbz" | "cbnz" | "tbz" | "tbnz")
}

/// The ops from `function`'s first instruction that `starts` to its first `ret`.
fn body_from<'a>(function: &'a Value, starts: &dyn Fn(&str) -> bool) -> Vec<&'a str> {
    let all: Vec<&str> = ops(function).collect();
    let first = all.iter().position(|op| starts(op)).unwrap_or(all.len());
    let ret = all[first..]
        .iter()
        .position(|op| *op == "ret")
        .map_or(all.len(), |offset| first + offset);
    all[first..ret].to_vec()
}

#[test]
fn integer_comparison_values_and_min_max_select_without_a_branch() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let (compare, math) = select_dumps(target);
        // Six stored comparisons, six `cmp; cset` pairs (x86-64 encodes each
        // `cset` as `setcc; movzx`, `csel` as `cmovcc`: encode/tests).
        let ints: Vec<&str> = ops(function(&compare, "ints", target)).collect();
        let pairs = ints
            .windows(2)
            .filter(|w| w[0] == "cmp" && w[1] == "cset")
            .count();
        assert_eq!(pairs, 6, "{target}: {ints:?}");
        for name in ["smaller", "larger"] {
            let body = body_from(function(&math, name, target), &|op| op == "csel");
            assert!(!body.is_empty(), "{target}: {name} has a csel");
            assert!(
                !body.iter().any(|op| conditional_branch(op)),
                "{target}: {name} branches after its select: {body:?}"
            );
        }
    }
}

/// plan-171-D Correction 12: `b = TRUE` / `b <> FALSE` compares the Boolean
/// with an immediate — four `cmp_imm; cset` pairs and no `mov_imm` of a
/// Boolean literal — as `x = 0` does for an Integer (Correction 5). It was
/// `mov z, #0; cmp b, z; cset`, the shape of csv's `done = FALSE` scan loop.
#[test]
fn boolean_literal_compares_use_the_immediate_form() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let (compare, _) = select_dumps(target);
        let f = function(&compare, "boolLiterals", target);
        let ins = f["instructions"].as_array().expect("instructions");
        let pairs: Vec<Option<&str>> = ins
            .windows(2)
            .filter(|w| field(&w[0], "op") == Some("cmp_imm") && field(&w[1], "op") == Some("cset"))
            .map(|w| field(&w[0], "rhs"))
            .collect();
        assert_eq!(
            pairs,
            vec![Some("1"), Some("0"), Some("1"), Some("0")],
            "{target}"
        );
        assert!(
            !ins.iter()
                .any(|i| field(i, "op") == Some("mov_imm") && field(i, "type") == Some("Boolean")),
            "{target}: a Boolean literal was materialized: {:?}",
            ops(f).collect::<Vec<_>>()
        );
    }
}

#[test]
fn riscv64_sets_with_slt_and_selects_with_a_mask() {
    let (compare, math) = select_dumps("linux-riscv64");
    for f in functions(&compare).iter().chain(functions(&math)) {
        assert!(
            ops(f).all(|op| op != "cset" && op != "csel"),
            "{}: riscv64 never encodes cset/csel",
            f["name"]
        );
    }
    let ints: Vec<&str> = ops(function(&compare, "ints", "linux-riscv64")).collect();
    assert!(
        ints.iter().filter(|op| **op == "rv.slt").count() >= 4,
        "{ints:?}"
    );
    for name in ["smaller", "larger"] {
        let body = body_from(function(&math, name, "linux-riscv64"), &|op| op == "rv.slt");
        assert!(!body.is_empty(), "{name} sets its condition with slt");
        assert!(
            !body.iter().any(|op| conditional_branch(op)),
            "{name} branches after its select: {body:?}"
        );
    }
}

/// Whether instruction `k` of `ins` is a `cset R` that the next instruction
/// tests against zero to branch (`cbz`/`cbnz`/`tbz`/`tbnz R`, or
/// `cmp_imm R, 0; b.eq|b.ne`) — a compare that should have been its own branch.
fn set_then_branch(ins: &[Value], k: usize) -> bool {
    if field(&ins[k], "op") != Some("cset") {
        return false;
    }
    let register = field(&ins[k], "dst");
    let Some(next) = ins.get(k + 1) else {
        return false;
    };
    match field(next, "op") {
        Some("cbz" | "cbnz" | "tbz" | "tbnz") => field(next, "register") == register,
        Some("cmp_imm") => {
            field(next, "lhs") == register
                && field(next, "rhs") == Some("0")
                && matches!(
                    ins.get(k + 2).and_then(|b| field(b, "op")),
                    Some("b.eq" | "b.ne")
                )
        }
        _ => false,
    }
}

#[test]
fn loop_conditions_branch_on_the_compare_without_a_select() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
        "linux-riscv64",
    ] {
        let (compare, _) = select_dumps(target);
        let count_to: Vec<&str> = ops(function(&compare, "countTo", target)).collect();
        assert!(
            !count_to
                .iter()
                .any(|op| matches!(*op, "cset" | "rv.slt" | "rv.sltu")),
            "{target}: WHILE i < n / UNTIL i >= m materialize no comparison: {count_to:?}"
        );
        for f in functions(&compare) {
            let ins = f["instructions"].as_array().expect("instructions");
            assert!(
                !(0..ins.len()).any(|k| set_then_branch(ins, k)),
                "{target}: {} tests a cset it just set",
                f["name"]
            );
        }
    }
}

/// The `tests/rt-behavior/control-flow/if-select-shapes` program.
const IF_SELECT_SHAPES: &str =
    include_str!("../rt-behavior/control-flow/if-select-shapes/src/main.mfb");

/// The functions of `if-select-shapes` whose every `IF` is one-move arms.
const CONVERTED: [&str; 9] = [
    "smaller",
    "larger",
    "sign",
    "bigFlag",
    "smallFlag",
    "equalFlag",
    "capped",
    "unlessEqual",
    "byteMax",
];

fn if_select_dump(target: &str, level: &str) -> Value {
    let project = temp_project("if_select_shapes", IF_SELECT_SHAPES);
    let ncode = build_ncode_opt(&project, target, "if_select_shapes", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

fn selects(function: &Value) -> usize {
    ops(function)
        .filter(|op| matches!(*op, "csel" | "cset"))
        .count()
}

#[test]
fn one_move_ifs_become_selects_at_o3() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "windows-x86_64",
    ] {
        let ncode = if_select_dump(target, "3");
        for name in CONVERTED {
            let f = function(&ncode, name, target);
            assert_eq!(
                selects(f),
                1,
                "{target}: {name}: {:?}",
                ops(f).collect::<Vec<_>>()
            );
            // A non-leaf frame opens with the stack check's branch (plan-171-D
            // Correction 6): nothing after the select branches.
            let body = body_from(f, &|op| op == "csel" || op == "cset");
            assert!(
                !body.iter().any(|op| conditional_branch(op)),
                "{target}: {name} branches after its select: {body:?}"
            );
        }
        // The running minimum: its `IF` is a select; the loop keeps its exit.
        let min = function(&ncode, "minimumOf", target);
        assert_eq!(selects(min), 1, "{target}: minimumOf");
        // `append`'s inline capacity `max` (`b.hi; b.eq` for `hs`) selects too.
        let grown = function(&ncode, "grown", target);
        assert!(selects(grown) >= 1, "{target}: grown");
        // An arm that calls or loads (and may raise) keeps the branch.
        for name in ["withCall", "withLoad"] {
            let f = function(&ncode, name, target);
            assert_eq!(selects(f), 0, "{target}: {name}");
        }
        // A Boolean constant arm is one move since bug-1301 (constant folding
        // reads `mov_imm t, TRUE; mov found, t` by its bits, leaving
        // `mov_imm found, TRUE`), so it selects like the Integer arms.
        let below = function(&ncode, "isBelow", target);
        assert_eq!(selects(below), 1, "{target}: isBelow");
    }
}

#[test]
fn ifs_keep_their_branch_below_o3_and_on_riscv64() {
    for (target, level) in [
        ("macos-aarch64", "1"),
        ("linux-x86_64", "2"),
        ("linux-riscv64", "3"),
    ] {
        let ncode = if_select_dump(target, level);
        for name in CONVERTED {
            let f = function(&ncode, name, target);
            assert!(
                ops(f).any(conditional_branch),
                "{target} -O{level}: {name} lost its branch: {:?}",
                ops(f).collect::<Vec<_>>()
            );
            assert_eq!(selects(f), 0, "{target} -O{level}: {name}");
        }
    }
}

/// plan-171-F: the `tests/rt-behavior/control-flow/match-jump-table` program.
const MATCH_TABLES: &str =
    include_str!("../rt-behavior/control-flow/match-jump-table/src/main.mfb");

/// plan-171-F — jump tables. Every dense `MATCH` (an enum, Integer keys with
/// holes, a negative and a far-from-zero minimum, a union, a key in two arms)
/// dispatches through exactly one `br_table` behind its bounds check on every
/// target; the guarded and the sparse match take no table (the sparse one is
/// plan-189-A's search at `-O1`, `rt_codegen_forms/match_switch.rs`).
#[test]
fn dense_matches_dispatch_through_a_jump_table_on_every_target() {
    let dense = ["colorName", "small", "signed", "high", "area", "firstWins"];
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "linux-riscv64",
        "windows-x86_64",
    ] {
        let project = temp_project("match_jump_table", MATCH_TABLES);
        let ncode = build_ncode(&project, target, "match_jump_table");
        let _ = std::fs::remove_dir_all(&project);
        for name in dense {
            let tables = ops(function(&ncode, name, target))
                .filter(|op| *op == "br_table")
                .count();
            assert_eq!(tables, 1, "{target}: {name} dispatches through one table");
        }
        for name in ["guarded", "sparse"] {
            assert!(
                ops(function(&ncode, name, target)).all(|op| op != "br_table"),
                "{target}: {name} takes no table"
            );
        }
    }
}

/// plan-171-G: the combine row's fixtures.
const INDEXED_ACCESS: &str =
    include_str!("../rt-behavior/collections/indexed-access-forms/src/main.mfb");
const BITFIELD_EXTRACT: &str =
    include_str!("../rt-behavior/bits/bitfield-extract-forms/src/main.mfb");
const MULTIPLY_ADD: &str = include_str!("../rt-behavior/math/multiply-add-forms/src/main.mfb");

/// The combined forms (`opt2::combine`), AArch64 only.
const COMBINED_OPS: &[&str] = &[
    "ldr_u64_idx",
    "ldr_u32_idx",
    "ldr_u16_idx",
    "ldr_u8_idx",
    "ldr_d_idx",
    "str_u64_idx",
    "str_u32_idx",
    "str_u16_idx",
    "str_u8_idx",
    "str_d_idx",
    "add_shift",
    "sub_shift",
    "madd",
    "ubfx",
    "sbfx",
    "ubfiz",
    "sbfiz",
    "csinc",
    "csneg",
    // plan-189-D: the bit-field insert row (`opt2::bitinsert`).
    "bfi",
    "bfxil",
];

/// plan-171-J: the combined forms the x86-64 rule set (`CombineRules::X86`)
/// never produces: everything but the indexed accesses and `add_shift`.
const AARCH64_ONLY_OPS: &[&str] = &[
    "sub_shift",
    "madd",
    "ubfx",
    "sbfx",
    "ubfiz",
    "sbfiz",
    "csinc",
    "csneg",
    "bfi",
    "bfxil",
];

/// The combined forms `target` may never carry: all of them on riscv64, the
/// AArch64-only ones on x86-64 (plan-171-J).
fn foreign_ops(target: &str) -> &'static [&'static str] {
    if target.contains("x86_64") {
        AARCH64_ONLY_OPS
    } else {
        COMBINED_OPS
    }
}

fn combined_dump(name: &str, source: &str, target: &str, level: &str) -> Value {
    let project = temp_project(name, source);
    let ncode = build_ncode_opt(&project, target, name, level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

/// How many instructions of the whole dump are `op`.
fn op_count(ncode: &Value, op: &str) -> usize {
    functions(ncode)
        .iter()
        .map(|function| ops(function).filter(|o| *o == op).count())
        .sum()
}

/// `add_imm t, b, #k` directly followed by a load or store through `t` — the
/// shape the offset fold (R1) removes.
fn unfolded_offsets(function: &Value) -> usize {
    let instructions = function["instructions"].as_array().expect("instructions");
    instructions
        .windows(2)
        .filter(|pair| {
            field(&pair[0], "op") == Some("add_imm")
                && field(&pair[1], "op")
                    .is_some_and(|op| op.starts_with("ldr") || op.starts_with("str"))
                && field(&pair[1], "base") == field(&pair[0], "dst")
        })
        .count()
}

/// plan-171-G — addressing. At `-O1` on AArch64 the indexed-access fixture
/// reads and writes through register offsets, and `bump`'s globals load and
/// store at `[base, #offset]` with no address computed first; at `-O0` and on
/// riscv64 no combined form appears, and on x86-64 only its own (plan-171-J).
#[test]
fn indexed_access_forms_fold_the_address_into_the_access_on_aarch64() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let o1 = combined_dump("indexed_access_forms", INDEXED_ACCESS, target, "1");
        let o0 = combined_dump("indexed_access_forms", INDEXED_ACCESS, target, "0");
        assert!(
            op_count(&o1, "ldr_u64_idx") > 0,
            "{target}: a register-offset load"
        );
        assert!(
            op_count(&o1, "str_u64_idx") > 0,
            "{target}: a register-offset store"
        );
        assert!(
            unfolded_offsets(function(&o0, "bump", target)) > 0,
            "{target}: -O0 computes bump's global addresses"
        );
        assert_eq!(
            unfolded_offsets(function(&o1, "bump", target)),
            0,
            "{target}: -O1 folds bump's global offsets"
        );
        for op in COMBINED_OPS {
            assert_eq!(op_count(&o0, op), 0, "{target}: no {op} at -O0");
        }
    }
    for target in ["linux-x86_64", "linux-riscv64"] {
        let o1 = combined_dump("indexed_access_forms", INDEXED_ACCESS, target, "1");
        for op in foreign_ops(target) {
            assert_eq!(op_count(&o1, op), 0, "{target}: {op} is not this target's");
        }
    }
}

/// plan-171-G — arithmetic, bitfield and select forms. At `-O1` on AArch64 the
/// fixtures carry `add_shift`, `madd`, `ubfx`, `csinc` and `csneg`; at `-O0`
/// and on riscv64 none, and on x86-64 none of the AArch64-only ones
/// (plan-171-J).
#[test]
fn arithmetic_bitfield_and_select_forms_on_aarch64_only() {
    for target in ["macos-aarch64", "linux-aarch64"] {
        let bitfield = combined_dump("bitfield_extract_forms", BITFIELD_EXTRACT, target, "1");
        let arith = combined_dump("multiply_add_forms", MULTIPLY_ADD, target, "1");
        assert!(op_count(&bitfield, "ubfx") > 0, "{target}: ubfx");
        for op in ["add_shift", "madd", "csinc", "csneg"] {
            assert!(op_count(&arith, op) > 0, "{target}: {op}");
        }
        for (name, source) in [
            ("bitfield_extract_forms", BITFIELD_EXTRACT),
            ("multiply_add_forms", MULTIPLY_ADD),
        ] {
            let o0 = combined_dump(name, source, target, "0");
            for op in COMBINED_OPS {
                assert_eq!(op_count(&o0, op), 0, "{target}: {name} has no {op} at -O0");
            }
        }
    }
    for target in ["linux-x86_64", "linux-riscv64"] {
        for (name, source) in [
            ("bitfield_extract_forms", BITFIELD_EXTRACT),
            ("multiply_add_forms", MULTIPLY_ADD),
        ] {
            let o1 = combined_dump(name, source, target, "1");
            for op in foreign_ops(target) {
                assert_eq!(
                    op_count(&o1, op),
                    0,
                    "{target}: {name}: {op} is not this target's"
                );
            }
        }
    }
}

/// plan-188-A: the `tests/rt-behavior/arithmetic/integer-div-by-constant`
/// program — 15 literal divisors, each by `/` and by `MOD`, plus a Byte pair:
/// 32 user divisions. At `-O1` its leaf functions are inlined into `main`.
const DIV_BY_CONSTANT: &str =
    include_str!("../rt-behavior/arithmetic/integer-div-by-constant/src/main.mfb");

fn labels<'a>(function: &'a Value) -> impl Iterator<Item = &'a str> {
    function["instructions"]
        .as_array()
        .expect("instructions")
        .iter()
        .filter(|instruction| field(instruction, "op") == Some("label"))
        .filter_map(|instruction| field(instruction, "name"))
}

#[test]
fn division_by_constant() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "linux-riscv64",
        "windows-x86_64",
    ] {
        for level in ["0", "1"] {
            let project = temp_project("integer_div_by_constant", DIV_BY_CONSTANT);
            let ncode = build_ncode_opt(&project, target, "integer_div_by_constant", level);
            let _ = std::fs::remove_dir_all(&project);
            let user: Vec<&Value> = functions(&ncode)
                .iter()
                .filter(|f| !f["name"].as_str().unwrap_or("").starts_with("runtime."))
                .collect();
            let count = |op: &str| -> usize {
                user.iter()
                    .map(|f| ops(f).filter(|o| *o == op).count())
                    .sum()
            };
            let checks: usize = user
                .iter()
                .map(|f| {
                    labels(f)
                        .filter(|name| name.starts_with("div_not_min"))
                        .count()
                })
                .sum();
            let to_string = function(&ncode, "runtime.intToString", target);
            let digit_divisions = ops(to_string).filter(|op| *op == "udiv").count();
            if level == "0" {
                assert_eq!(
                    count("sdiv"),
                    32,
                    "{target} -O0: the user divisions stay sdiv"
                );
                assert_eq!(checks, 32, "{target} -O0: each keeps its MIN / -1 check");
                assert_eq!(count("smulh"), 0, "{target} -O0");
                assert_eq!(
                    digit_divisions, 1,
                    "{target} -O0: intToString divides by 10"
                );
            } else {
                assert_eq!(count("sdiv"), 0, "{target} -O1: no user sdiv is left");
                assert_eq!(checks, 0, "{target} -O1: no MIN / -1 check is left");
                assert!(
                    count("smulh") > 0,
                    "{target} -O1: the user divisions multiply"
                );
                assert_eq!(digit_divisions, 0, "{target} -O1: intToString");
                assert!(
                    ops(to_string).any(|op| op == "umulh"),
                    "{target} -O1: intToString multiplies by the reciprocal of 10"
                );
            }
        }
    }
}

/// plan-188-D: the `tests/rt-behavior/functions/identical-bodies` program.
const IDENTICAL_BODIES: &str =
    include_str!("../rt-behavior/functions/identical-bodies/src/main.mfb");

#[test]
fn identical_code_folding() {
    for target in [
        "macos-aarch64",
        "linux-aarch64",
        "linux-x86_64",
        "linux-riscv64",
        "windows-x86_64",
    ] {
        for (level, expected) in [("0", 2), ("1", 1)] {
            let project = temp_project("identical_bodies", IDENTICAL_BODIES);
            let ncode = build_ncode_opt(&project, target, "identical_bodies", level);
            let _ = std::fs::remove_dir_all(&project);
            let twins = functions(&ncode)
                .iter()
                .filter(|f| matches!(f["name"].as_str(), Some("verdict" | "ruling")))
                .count();
            assert_eq!(
                twins, expected,
                "{target} -O{level}: verdict/ruling symbols"
            );
        }
    }
    let output = |level: &str| {
        let project = temp_project("identical_bodies", IDENTICAL_BODIES);
        let exe = build_project_opt(&project, level);
        let run = std::process::Command::new(&exe).output().expect("run");
        let _ = std::fs::remove_dir_all(&project);
        assert!(run.status.success(), "-O{level}: {run:?}");
        String::from_utf8(run.stdout).expect("utf8")
    };
    let folded = output("1");
    assert_eq!(folded, "yes no\nyes no\nyes no\nyes no\n");
    assert_eq!(folded, output("0"));
}

/// The `tests/rt-behavior/functions/many-exits` program: `pick` has eight
/// `RETURN`s on eight paths, `risky` raises from six sites and returns from
/// six.
const MANY_EXITS: &str = include_str!("../rt-behavior/functions/many-exits/src/main.mfb");

fn many_exits_dump(target: &str, level: &str) -> Value {
    let project = temp_project("many_exits", MANY_EXITS);
    let ncode = build_ncode_opt(&project, target, "many_exits", level);
    let _ = std::fs::remove_dir_all(&project);
    ncode
}

/// `function`'s `ret`s, its `b`s to a shared exit, and its conditional
/// branches to one (an inverted propagation test).
fn exits(function: &Value) -> (usize, usize, usize) {
    let instructions = function["instructions"].as_array().expect("instructions");
    let count = |keep: &dyn Fn(&Value) -> bool| instructions.iter().filter(|i| keep(i)).count();
    let shared = |i: &Value| field(i, "target").is_some_and(|t| t.starts_with("shared_exit_"));
    (
        count(&|i| field(i, "op") == Some("ret")),
        count(&|i| field(i, "op") == Some("b") && shared(i)),
        count(&|i| field(i, "op") != Some("b") && shared(i)),
    )
}

const SHARING_TARGETS: [&str; 4] = [
    "macos-aarch64",
    "linux-aarch64",
    "linux-x86_64",
    "windows-x86_64",
];

#[test]
fn shared_exits() {
    for target in SHARING_TARGETS {
        let shared = many_exits_dump(target, "1");
        assert_eq!(
            exits(function(&shared, "pick", target)),
            (8, 0, 0),
            "{target}: -O1 keeps each of `pick`'s success exits"
        );
        let (rets, branches, _) = exits(function(&shared, "risky", target));
        assert_eq!(rets, 6, "{target}: `risky`'s raises share their exit");
        assert!(branches >= 6, "{target}: {branches} branches to it");
        let unshared = many_exits_dump(target, "0");
        assert_eq!(
            exits(function(&unshared, "pick", target)),
            (8, 0, 0),
            "{target}: -O0 keeps every epilogue"
        );
        assert_eq!(exits(function(&unshared, "risky", target)).1, 0);
    }
    let riscv = many_exits_dump("linux-riscv64", "1");
    for f in functions(&riscv) {
        let (_, branches, tests) = exits(f);
        assert_eq!(
            branches + tests,
            0,
            "linux-riscv64: {} shares an exit",
            f["name"]
        );
    }
}

const FIB: &str = "IMPORT io

FUNC fib(n AS Integer) AS Integer
  IF n < 2 THEN RETURN n
  RETURN fib(n - 1) + fib(n - 2)
END FUNC

FUNC main AS Integer
  io::print(toString(fib(20)))
  RETURN 0
END FUNC
";

/// `fib`'s base case runs on every other call: its `RETURN` keeps its own
/// epilogue (a `b` to a shared copy cost `fib(35)` 21 %, plan-171-H
/// Correction 11), as does the last `RETURN`; each recursive call's failure
/// test branches out of line (to the shared exit, or through the call's
/// bug-838 cold exit that loads its location), so the path that goes on falls
/// through.
#[test]
fn fib_keeps_its_returns_and_branches_to_the_shared_exit_on_failure() {
    let project = temp_project("fib_exits", FIB);
    for target in SHARING_TARGETS {
        let ncode = build_ncode_opt(&project, target, "fib_exits", "1");
        let fib = function(&ncode, "fib", target);
        let instructions = fib["instructions"].as_array().expect("instructions");
        let ops: Vec<&str> = instructions.iter().filter_map(|i| field(i, "op")).collect();
        let label_at = |prefix: &str| {
            instructions.iter().position(|i| {
                field(i, "op") == Some("label")
                    && field(i, "name").is_some_and(|name| name.starts_with(prefix))
            })
        };
        // The base case: from the `IF`'s branch to its `else` label.
        let test = instructions
            .iter()
            .position(|i| field(i, "target").is_some_and(|t| t.starts_with("if_else_")))
            .expect("the IF's branch");
        let base = &ops[test + 1..label_at("if_else_").expect("the else label")];
        assert_eq!(base.last(), Some(&"ret"), "{target}: base case {base:?}");
        assert!(!base.contains(&"b"), "{target}: base case {base:?}");
        // A call's failure test is a conditional branch out of line: to the
        // shared exit, or (bug-838) to the call's own cold exit, which loads
        // the call's location and then reaches the shared exit.
        let failure_test = |i: &Value| {
            field(i, "op") != Some("b")
                && field(i, "target")
                    .is_some_and(|t| t.starts_with("shared_exit_") || t.starts_with("cold_exit_"))
        };
        // The last return: from the second call's failure test to the next
        // label. (Not from its `call_ok` label: since plan-188-C the success
        // test is inverted to the moved error exit, the label has no
        // reference, and block merging drops it.)
        let last = instructions
            .iter()
            .rposition(failure_test)
            .expect("the second call's failure test");
        // The path that goes on runs to its `ret` with no `b`; it may fall
        // through a label (bug-838: the shared error exit's epilogue merges
        // with the last return's own, and is placed under it).
        let next = (last + 1..ops.len())
            .find(|&k| ops[k] == "ret" || ops[k] == "b")
            .expect("a later ret or b");
        let tail = &ops[last + 1..=next];
        assert_eq!(tail.last(), Some(&"ret"), "{target}: last return {tail:?}");
        assert!(!tail.contains(&"b"), "{target}: last return {tail:?}");
        let tests = instructions.iter().filter(|i| failure_test(i)).count();
        assert_eq!(
            tests, 2,
            "{target}: both calls' failure tests branch out of line"
        );
        // Each cold exit reaches the shared exit: it ends in a `b` to it or
        // falls through into its label.
        for (k, i) in instructions.iter().enumerate() {
            let is_cold = field(i, "op") == Some("label")
                && field(i, "name").is_some_and(|name| name.starts_with("cold_exit_"));
            if !is_cold {
                continue;
            }
            let end = (k + 1..instructions.len())
                .find(|&j| field(&instructions[j], "op") == Some("label") || ops[j] == "b")
                .expect("the cold exit's end");
            let reaches = field(&instructions[end], "target")
                .or_else(|| field(&instructions[end], "name"))
                .is_some_and(|t| t.starts_with("shared_exit_") || t.starts_with("cold_exit_"));
            assert!(
                reaches,
                "{target}: cold exit at {k} reaches the shared exit"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&project);
}
