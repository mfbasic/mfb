//! bug-2130: combining must not cost `variables x joins`.
//!
//! The shape of a function of `n` inlined `len` loops, each followed by a fallible
//! statement whose error exit branches to a shared cleanup pad (bug-1035): `n` masks,
//! each defined before its loop and read inside it (so upward-exposed there), and a
//! chain of `n` pads that are joins (an exit and the pad before). A mask is live in no
//! pad, yet the overlay used to give each of the `n` masks a phi at each of the `n`
//! joins in its iterated dominance frontier.

use super::{ci, label, logic, mov_imm, ret, store};
use crate::arch::aarch64::backend::AARCH64_BACKEND;
use crate::codegen::engine::mir::Backend;
use crate::codegen::engine::types::CodeInstruction;
use crate::optimizer::{with_opt_level, OptLevel};
use std::time::{Duration, Instant};

fn binds_with_error_exits(binds: usize) -> Vec<CodeInstruction> {
    let mut stream = vec![ci(
        "ldr_u64",
        &[("dst", "%v1"), ("base", "sp"), ("offset", "0")],
    )];
    for bind in 0..binds {
        let mask = format!("%v{}", 10 + 2 * bind);
        let masked = format!("%v{}", 11 + 2 * bind);
        stream.extend([
            mov_imm(&mask, "255"),
            label(&format!("loop{bind}")),
            logic("and", &masked, "%v1", &mask),
            store(&masked, "8"),
            ci("cmp_imm", &[("lhs", "%v1"), ("rhs", "0")]),
            ci("b.eq", &[("target", &format!("pad{}", bind + 1))]),
        ]);
    }
    stream.push(ret());
    for pad in (0..=binds).rev() {
        stream.push(label(&format!("pad{pad}")));
        stream.push(store("%v1", "16"));
    }
    stream.push(ret());
    stream
}

fn time_combine(binds: usize) -> (Duration, u64) {
    (0..3)
        .map(|_| {
            let mut stream = binds_with_error_exits(binds);
            let start = Instant::now();
            let combined = with_opt_level(OptLevel(1), || {
                super::super::combine(&mut stream, AARCH64_BACKEND.register_model(), &|value| {
                    AARCH64_BACKEND.logical_immediate_encodable(value)
                })
            });
            (start.elapsed(), combined)
        })
        .min()
        .unwrap()
}

#[test]
fn combining_costs_the_same_per_mask_whatever_the_joins() {
    let (small, small_combined) = time_combine(500);
    let (large, large_combined) = time_combine(2000);
    assert_eq!(small_combined, 500, "every mask combines");
    assert_eq!(large_combined, 2000, "every mask combines");
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("500 binds: {small:?}; 2000 binds: {large:?}; x{ratio:.1}");
    assert!(
        ratio < 8.0,
        "500 binds took {small:?}, 2000 took {large:?}: x{ratio:.1} for x4 the binds. \
         Linear is x4; x16 is quadratic."
    );
}
