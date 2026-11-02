//! plan-188-B — checked-operation fusion. At `-O2` on AArch64 and x86-64 the
//! unsigned-wrap check of a size addition (`add|add_imm d; cmp d, X; b.lo L`)
//! is the add's own carry: `adds|adds_imm d` and the backend's carry branch
//! (`b.hs` on AArch64, `b.lo` = `jb` on x86-64), with no compare. At `-O1` the
//! compare stays; riscv64 has no flags and never receives either op. The
//! emulator (`common::ncode_emu`) runs the fused form exactly as the compare.

use super::common::ncode_emu::{Externals, Machine};
use super::common::{build_ncode_opt, temp_project};
use super::{field, functions};
use serde_json::{json, Value};

const APPEND_GROWTH: &str =
    include_str!("../../rt-behavior/collections/append-growth-levels/src/main.mfb");

/// `(unfused wrap checks, fused checks)` over every function of the dump.
fn wrap_checks(ncode: &Value, carry_branch: &str) -> (usize, usize) {
    let (mut unfused, mut fused) = (0, 0);
    for function in functions(ncode) {
        let ins = function["instructions"].as_array().expect("instructions");
        for window in ins.windows(3) {
            let op = |k: usize| field(&window[k], "op").unwrap_or("");
            let dst = field(&window[0], "dst");
            if matches!(op(0), "add" | "add_imm")
                && op(1) == "cmp"
                && op(2) == "b.lo"
                && field(&window[1], "lhs") == dst
            {
                let compared = field(&window[1], "rhs");
                let operands = ["lhs", "rhs", "src"].map(|name| field(&window[0], name));
                if compared != dst && operands.contains(&compared) {
                    unfused += 1;
                }
            }
        }
        for pair in ins.windows(2) {
            if matches!(field(&pair[0], "op"), Some("adds" | "adds_imm"))
                && field(&pair[1], "op") == Some(carry_branch)
            {
                fused += 1;
            }
        }
    }
    (unfused, fused)
}

#[test]
fn checked_op_fusion_forms_the_carry_check_at_o2_only() {
    let project = temp_project("append_growth_levels", APPEND_GROWTH);
    for (target, carry_branch) in [
        ("macos-aarch64", "b.hs"),
        ("linux-aarch64", "b.hs"),
        ("linux-x86_64", "b.lo"),
        ("windows-x86_64", "b.lo"),
    ] {
        let at_two = build_ncode_opt(&project, target, "append_growth_levels", "2");
        let (unfused, fused) = wrap_checks(&at_two, carry_branch);
        assert_eq!(
            unfused, 0,
            "{target}: -O2 leaves no compare-based wrap check"
        );
        assert!(fused > 0, "{target}: -O2 fuses the append's size check");
        // `collections::append` is lowered inline: `main`'s growth checks are
        // among them.
        let main = functions(&at_two)
            .iter()
            .filter(|f| field(f, "symbol") == Some("_mfb_fn_main"))
            .map(|f| wrap_checks(&json!({ "functions": [f] }), carry_branch).1)
            .sum::<usize>();
        assert!(
            main > 0,
            "{target}: main's inline append size checks are fused"
        );
        let at_one = build_ncode_opt(&project, target, "append_growth_levels", "1");
        let (unfused, fused) = wrap_checks(&at_one, carry_branch);
        assert!(unfused > 0, "{target}: -O1 keeps add; cmp; b.lo");
        assert_eq!(
            at_one.to_string().matches("\"adds_imm\"").count(),
            0,
            "{target}: -O1 forms no adds_imm ({fused} adds + carry pairs are other code)"
        );
    }
    let riscv = build_ncode_opt(&project, "linux-riscv64", "append_growth_levels", "2");
    let text = riscv.to_string();
    assert!(!text.contains("\"adds_imm\"") && !text.contains("\"b.hs\""));
    let _ = std::fs::remove_dir_all(&project);
}

struct NoExternals;

impl Externals for NoExternals {
    fn call(&mut self, _machine: &mut Machine, _name: &str) -> Option<u64> {
        None
    }
}

fn op(fields: &[(&str, &str)]) -> Value {
    Value::Object(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
            .collect(),
    )
}

/// One function `f(a, b)` returning 1 when the checked sum `a + b` (or
/// `a + 16`) wraps, else 0, as `check` spells it.
fn check_dump(target: &str, check: Vec<Value>) -> Value {
    let ret = if target.contains("x86") { "rax" } else { "x0" };
    let mut instructions = check;
    instructions.extend([
        op(&[("op", "mov_imm"), ("dst", ret), ("value", "0")]),
        op(&[("op", "ret")]),
        op(&[("op", "label"), ("name", "over")]),
        op(&[("op", "mov_imm"), ("dst", ret), ("value", "1")]),
        op(&[("op", "ret")]),
    ]);
    json!({
        "target": target,
        "dataObjects": [],
        "functions": [{ "symbol": "f", "instructions": instructions }],
    })
}

/// The fused and the compare form branch alike over a seeded random sweep of
/// operands, the carry boundary included, for both ABIs' carry branch.
#[test]
fn checked_op_fusion_emulates_like_the_compare() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut cases: Vec<(u64, u64)> = vec![
        (u64::MAX, 0),
        (u64::MAX, 1),
        (u64::MAX - 15, 15),
        (u64::MAX - 15, 16),
        (u64::MAX - 16, 16),
        (1 << 63, 1 << 63),
        ((1 << 63) - 1, 1 << 63),
        (0, 0),
    ];
    cases.extend((0..2000).map(|k| {
        let a = next();
        // Half the cases land within ±2 of the wrap.
        let b = if k % 2 == 0 {
            next()
        } else {
            0u64.wrapping_sub(a)
                .wrapping_add(next() % 5)
                .wrapping_sub(2)
        };
        (a, b)
    }));
    for (target, a, b, carry) in [
        ("macos-aarch64", "x0", "x1", "b.hs"),
        ("linux-x86_64", "rdi", "rsi", "b.lo"),
    ] {
        let reg = |dst: &str, lhs: &str, rhs: &str, name: &str| {
            vec![op(&[
                ("op", name),
                ("dst", dst),
                ("lhs", lhs),
                ("rhs", rhs),
            ])]
        };
        let compare = {
            let mut v = reg("x9", a, b, "add");
            v.push(op(&[("op", "cmp"), ("lhs", "x9"), ("rhs", b)]));
            v.push(op(&[("op", "b.lo"), ("target", "over")]));
            check_dump(target, v)
        };
        let fused = {
            let mut v = reg("x9", a, b, "adds");
            v.push(op(&[("op", carry), ("target", "over")]));
            check_dump(target, v)
        };
        let compare_imm = check_dump(
            target,
            vec![
                op(&[("op", "add_imm"), ("dst", "x9"), ("src", a), ("imm", "16")]),
                op(&[("op", "cmp"), ("lhs", "x9"), ("rhs", a)]),
                op(&[("op", "b.lo"), ("target", "over")]),
            ],
        );
        let fused_imm = check_dump(
            target,
            vec![
                op(&[("op", "adds_imm"), ("dst", "x9"), ("src", a), ("imm", "16")]),
                op(&[("op", carry), ("target", "over")]),
            ],
        );
        let run =
            |dump: &Value, x: u64, y: u64| Machine::new(dump).call("f", &[x, y], &mut NoExternals);
        for &(x, y) in &cases {
            let expected = u64::from(x.checked_add(y).is_none());
            assert_eq!(run(&compare, x, y), expected, "{target} cmp {x} {y}");
            assert_eq!(run(&fused, x, y), expected, "{target} adds {x} {y}");
            let expected = u64::from(x.checked_add(16).is_none());
            assert_eq!(run(&compare_imm, x, y), expected, "{target} cmp_imm {x}");
            assert_eq!(run(&fused_imm, x, y), expected, "{target} adds_imm {x}");
        }
    }
}
