//! plan-188-A §4.4: [`expand`]'s sequences are exact. Each sequence is run by a
//! small interpreter over the ops it emits and compared with Rust's
//! `i64::wrapping_div` / `u64 /`; the census tests pin which divisors [`lower`]
//! resolves.

use std::collections::HashMap;

use super::{expand, lower, signed_magic, unsigned_magic, UnsignedMagic};
use crate::arch::aarch64::regmodel::Aarch64RegisterModel;
use crate::arch::ops::CodeOp;
use crate::codegen::engine::operand::Operand;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};

/// One instruction of an expansion over register slots (slot 0 is the
/// dividend, slot 1 the zero register).
enum Step {
    Imm(usize, u64),
    Copy(usize, usize),
    Binary(CodeOp, usize, usize, usize),
    Shift(CodeOp, usize, usize, u32),
}

/// A compiled expansion: its steps and the slot holding the quotient.
struct Program {
    steps: Vec<Step>,
    result: usize,
}

impl Program {
    fn run(&self, dividend: u64) -> u64 {
        let mut regs = vec![0u64; self.result + 1];
        regs[0] = dividend;
        for step in &self.steps {
            match *step {
                Step::Imm(dst, value) => regs[dst] = value,
                Step::Copy(dst, src) => regs[dst] = regs[src],
                Step::Binary(op, dst, lhs, rhs) => {
                    let (a, b) = (regs[lhs], regs[rhs]);
                    regs[dst] = match op {
                        CodeOp::Add => a.wrapping_add(b),
                        CodeOp::Sub => a.wrapping_sub(b),
                        CodeOp::SMulH => {
                            ((i128::from(a as i64) * i128::from(b as i64)) >> 64) as u64
                        }
                        CodeOp::UMulH => ((u128::from(a) * u128::from(b)) >> 64) as u64,
                        other => panic!("unexpected op {other:?}"),
                    };
                }
                Step::Shift(op, dst, src, shift) => {
                    assert!(shift < 64, "shift {shift} out of range");
                    regs[dst] = match op {
                        CodeOp::LsrImm => regs[src] >> shift,
                        CodeOp::AsrImm => ((regs[src] as i64) >> shift) as u64,
                        other => panic!("unexpected op {other:?}"),
                    };
                }
            }
        }
        regs[self.result]
    }
}

/// Expand `a / c` and compile it, or `None` when [`expand`] declines.
fn program(signed: bool, c: u64) -> Option<Program> {
    let mut next = 0;
    let mut mint = || {
        next += 1;
        Operand::from(format!("%t{next}"))
    };
    let dst = Operand::from("%dst");
    let origin = CodeInstruction::new("sdiv");
    let sequence = expand(signed, &dst, &Operand::from("%a"), c, &origin, &mut mint)?;
    let mut slots: HashMap<String, usize> = HashMap::new();
    slots.insert("%a".into(), 0);
    slots.insert("xzr".into(), 1);
    let mut slot = |name: String| {
        let fresh = slots.len();
        *slots.entry(name).or_insert(fresh)
    };
    let mut steps = Vec::new();
    for instruction in &sequence {
        let get = |field: &str| instruction.get(field).expect(field);
        let step = match instruction.op {
            CodeOp::MovImm => {
                let text = get("value");
                let value = text
                    .parse::<u64>()
                    .unwrap_or_else(|_| text.parse::<i64>().unwrap() as u64);
                Step::Imm(slot(get("dst")), value)
            }
            CodeOp::Mov => Step::Copy(slot(get("dst")), slot(get("src"))),
            CodeOp::Add | CodeOp::Sub | CodeOp::SMulH | CodeOp::UMulH => {
                let (lhs, rhs) = (slot(get("lhs")), slot(get("rhs")));
                Step::Binary(instruction.op, slot(get("dst")), lhs, rhs)
            }
            CodeOp::LsrImm | CodeOp::AsrImm => {
                let src = slot(get("src"));
                Step::Shift(
                    instruction.op,
                    slot(get("dst")),
                    src,
                    get("shift").parse().unwrap(),
                )
            }
            other => panic!("expand emitted {other:?}"),
        };
        assert!(
            crate::optimizer::opt2::plans::mark::removable_op(instruction.op),
            "{:?} is not a pure removable op",
            instruction.op
        );
        steps.push(step);
    }
    let result = slot("%dst".into());
    assert_eq!(result, slots.len() - 1, "dst must be written last");
    Some(Program { steps, result })
}

/// A fixed-seed 64-bit LCG (Knuth MMIX constants).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        // The high half has the better period; mix it into the low.
        self.0 ^ (self.0 >> 29)
    }
}

/// 512 dividends: `0`, `±1`, `MIN`, `MAX`, `MIN+1`, `MAX-1`, every `±2^k` and
/// `±2^k ± 1`, then fixed-seed random values.
fn dividends() -> Vec<u64> {
    let mut out: Vec<u64> = vec![
        0,
        1,
        u64::MAX,
        i64::MIN as u64,
        i64::MAX as u64,
        (i64::MIN + 1) as u64,
        (i64::MAX - 1) as u64,
    ];
    for k in 0..64 {
        let p = 1u64 << k;
        for v in [
            p,
            p.wrapping_neg(),
            p.wrapping_add(1),
            p - 1,
            1u64.wrapping_sub(p),
            0u64.wrapping_sub(p).wrapping_sub(1),
        ] {
            out.push(v);
        }
    }
    let mut rng = Lcg(0x188a);
    while out.len() < 512 {
        out.push(rng.next());
    }
    out
}

fn check_signed(d: i64, dividends: &[u64]) {
    let Some(program) = program(true, d as u64) else {
        panic!("signed {d} declined");
    };
    for &n in dividends {
        let expected = (n as i64).wrapping_div(d) as u64;
        assert_eq!(program.run(n), expected, "{} / {d}", n as i64);
    }
}

fn check_unsigned(d: u64, dividends: &[u64]) {
    let Some(program) = program(false, d) else {
        panic!("unsigned {d} declined");
    };
    for &n in dividends {
        assert_eq!(program.run(n), n / d, "{n} / {d} (unsigned)");
    }
}

fn signed_excluded(d: i64) -> bool {
    matches!(d, 0 | -1 | i64::MIN)
}

#[test]
fn every_small_divisor_is_exact() {
    let dividends = dividends();
    for d in -4096i64..=4096 {
        if signed_excluded(d) {
            assert!(program(true, d as u64).is_none(), "signed {d} must decline");
        } else {
            check_signed(d, &dividends);
        }
        if d > 0 {
            check_unsigned(d as u64, &dividends);
        }
    }
    assert!(program(false, 0).is_none());
}

/// The interesting divisor families plus random ones, signed and unsigned.
fn wide_divisors() -> Vec<u64> {
    let mut out = Vec::new();
    for k in 0..64 {
        let p = 1u64 << k;
        out.extend([
            p,
            p.wrapping_neg(),
            p.wrapping_add(1),
            p - 1,
            1u64.wrapping_sub(p),
            0u64.wrapping_sub(p).wrapping_sub(1),
        ]);
    }
    let mut ten = 1u64;
    for _ in 0..=18 {
        out.extend([ten, ten.wrapping_neg()]);
        ten *= 10;
    }
    out.extend([
        1_000_000_007,
        (-1_000_000_007i64) as u64,
        i64::MAX as u64,
        (i64::MIN + 1) as u64,
        (i64::MAX - 1) as u64,
        u64::MAX - 1,
        (1 << 63) + 1,
    ]);
    let mut rng = Lcg(0xd1_0188);
    for _ in 0..20_000 {
        let raw = rng.next();
        // Vary the magnitude: a random 64-bit value is almost always huge.
        out.push(raw >> (rng.next() % 64));
        out.push((raw >> (rng.next() % 64)).wrapping_neg());
    }
    out
}

#[test]
fn wide_divisors_are_exact() {
    let dividends = dividends();
    for d in wide_divisors() {
        let signed = d as i64;
        if signed_excluded(signed) {
            assert!(program(true, d).is_none(), "signed {signed} must decline");
        } else {
            check_signed(signed, &dividends);
        }
        if d == 0 || d >= 1 << 63 {
            assert!(program(false, d).is_none(), "unsigned {d} must decline");
        } else {
            check_unsigned(d, &dividends);
        }
    }
}

#[test]
fn known_magic_numbers() {
    // Hacker's Delight table 10-2 (64-bit): 7 → 0x4924…925, shift 1; and the
    // classic unsigned 10 → 0xcccc…cccd, shift 3.
    let seven = signed_magic(7);
    assert_eq!(seven.multiplier as u64, 0x4924_9249_2492_4925);
    assert_eq!(seven.shift, 1);
    assert_eq!(
        unsigned_magic(10),
        UnsignedMagic {
            multiplier: 0xcccc_cccc_cccc_cccd,
            shift: 3,
            add: false
        }
    );
    // 7 needs the 65-bit multiplier.
    assert!(unsigned_magic(7).add);
}

// ---- the MIR row's census ----------------------------------------------

fn ci(op: &str, fields: &[(&'static str, &str)]) -> CodeInstruction {
    fields
        .iter()
        .fold(CodeInstruction::new(op), |inst, (k, v)| {
            inst.physical_field(k, v)
        })
}
fn mov_imm(dst: &str, value: &str) -> CodeInstruction {
    CodeInstruction::new("mov_imm")
        .physical_field("dst", dst)
        .field("type", "Integer")
        .field("value", value)
}
fn run_lower(mut stream: Vec<CodeInstruction>, level: u8) -> (Vec<CodeInstruction>, u64) {
    let lowered = with_opt_level(OptLevel(level), || {
        lower(&mut stream, &Aarch64RegisterModel)
    });
    (stream, lowered)
}
fn ops(stream: &[CodeInstruction]) -> Vec<CodeOp> {
    stream.iter().map(|i| i.op).collect()
}
fn divide(divisor: &str) -> CodeInstruction {
    ci("sdiv", &[("dst", "%v9"), ("lhs", "%v0"), ("rhs", divisor)])
}

#[test]
fn a_single_def_constant_divisor_is_lowered() {
    let (out, lowered) = run_lower(vec![mov_imm("%v1", "10"), divide("%v1")], 1);
    assert_eq!(lowered, 1);
    assert!(!ops(&out).contains(&CodeOp::SDiv), "{:?}", ops(&out));
    assert!(ops(&out).contains(&CodeOp::SMulH));
    assert_eq!(out.last().unwrap().get("dst").as_deref(), Some("%v9"));
}

#[test]
fn a_two_def_divisor_is_not_resolved() {
    let stream = vec![mov_imm("%v1", "10"), mov_imm("%v1", "3"), divide("%v1")];
    let (out, lowered) = run_lower(stream, 1);
    assert_eq!(lowered, 0);
    assert!(ops(&out).contains(&CodeOp::SDiv));
}

#[test]
fn a_mov_chain_of_three_resolves() {
    let stream = vec![
        mov_imm("%v1", "1000000007"),
        ci("mov", &[("dst", "%v2"), ("src", "%v1")]),
        ci("mov", &[("dst", "%v3"), ("src", "%v2")]),
        ci("mov", &[("dst", "%v4"), ("src", "%v3")]),
        ci("udiv", &[("dst", "%v9"), ("lhs", "%v0"), ("rhs", "%v4")]),
    ];
    let (out, lowered) = run_lower(stream, 1);
    assert_eq!(lowered, 1);
    assert!(ops(&out).contains(&CodeOp::UMulH));
    assert!(!ops(&out).contains(&CodeOp::UDiv));
}

#[test]
fn a_chain_through_a_two_def_link_does_not_resolve() {
    let stream = vec![
        mov_imm("%v1", "7"),
        ci("mov", &[("dst", "%v2"), ("src", "%v1")]),
        ci("add_imm", &[("dst", "%v2"), ("src", "%v2"), ("imm", "1")]),
        ci("mov", &[("dst", "%v3"), ("src", "%v2")]),
        divide("%v3"),
    ];
    let (_, lowered) = run_lower(stream, 1);
    assert_eq!(lowered, 0);
}

#[test]
fn a_physical_divisor_is_not_resolved() {
    let (_, lowered) = run_lower(vec![mov_imm("x3", "10"), divide("x3")], 1);
    assert_eq!(lowered, 0);
}

#[test]
fn excluded_constants_keep_the_division() {
    for value in ["0", "-1", "-9223372036854775808"] {
        let (out, lowered) = run_lower(vec![mov_imm("%v1", value), divide("%v1")], 1);
        assert_eq!(lowered, 0, "{value}");
        assert!(ops(&out).contains(&CodeOp::SDiv));
    }
}

#[test]
fn level_zero_leaves_the_stream_untouched() {
    let stream = || vec![mov_imm("%v1", "10"), divide("%v1")];
    let (out, lowered) = run_lower(stream(), 0);
    assert_eq!(lowered, 0);
    assert_eq!(ops(&out), ops(&stream()));
}
