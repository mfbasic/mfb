//! bug-878: `toString(x AS Fixed, n)` is the exact Q32.32 value rounded half away
//! from zero at `n` places, for every `n` in 0..32, at run time and in the
//! constant fold alike. The renderer used to pre-round by `ceil(2^31 / 10^n)` raw
//! units, which pushed a value just below a midpoint over it (`1.005F` is stored
//! as 1.00499999988824..., yet printed `1.01`), and skipped rounding entirely at
//! 10 or more places, truncating the exact digits there.
//!
//! The oracle is exact integer arithmetic: a raw `r` is `r / 2^32`, so its
//! rendering at `n` places is `|r| * 10^n / 2^32` rounded half up, then signed.
//! Every value is written as the exact decimal of its raw, so the literal stores
//! that raw (`fixed_raw_from_decimal` is exact on an exact spelling).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use num_bigint::BigUint;
use std::process::Command;

const MASK: u64 = u32::MAX as u64;

/// The exact decimal spelling of a Q32.32 raw (32 fraction digits).
fn exact_text(raw: i64) -> String {
    oracle(raw, 32)
}

/// `raw / 2^32` rounded half away from zero at `places` fraction digits.
fn oracle(raw: i64, places: u32) -> String {
    let scaled = BigUint::from(raw.unsigned_abs()) * BigUint::from(10u32).pow(places);
    let half = BigUint::from(1u64 << 31);
    let rounded: BigUint = (scaled + half) >> 32u32;
    let mut digits = rounded.to_string();
    if digits.len() <= places as usize {
        digits = format!("{}{digits}", "0".repeat(places as usize + 1 - digits.len()));
    }
    let point = digits.len() - places as usize;
    let mut text = String::new();
    if raw < 0 {
        text.push('-');
    }
    text.push_str(&digits[..point]);
    if places > 0 {
        text.push('.');
        text.push_str(&digits[point..]);
    }
    text
}

/// The raw a decimal literal stores when it is not exact: nearest, ties away.
fn raw_of(whole: i64, numerator: u128, denominator: u128) -> i64 {
    let fraction = ((numerator << 33) / denominator).div_ceil(2) as i64;
    (whole << 32) + fraction
}

fn corpus() -> Vec<i64> {
    let mut raws = vec![
        raw_of(1, 5, 1000),   // 1.005F, just below its midpoint at 2 places
        raw_of(1, 15, 1000),  // 1.015F
        raw_of(2, 675, 1000), // 2.675F
        raw_of(0, 1, 10),     // 0.1F
        0x5555_5555,          // 1/3 rounded down: 0.33333333325572...
        1 << 31,              // 0.5, an exact tie at 0 places
        (2 << 32) + (1 << 31),
        -((2 << 32) + (1 << 31)),
        1 << 29, // 0.125, an exact tie at 2 places
        0,
        1,
        -1,
        i64::MAX,
        i64::MIN,
        i64::MIN + 1,
        (1 << 32) - 1, // 0.99999999976716935634613037109375: all 9s up to 9 places
        -((1 << 32) - 1),
    ];
    // A raw on either side of the decimal midpoint of the n-th place, for every
    // n the fraction can resolve.
    for n in 1..=12u32 {
        let unit = 10u128.pow(n);
        for k in [0u128, 1, unit / 3, unit - 1] {
            let midpoint = ((2 * k + 1) << 32) as u128; // (k + 1/2) * 2^32 * 2
            let at = midpoint.div_ceil(2 * unit) as u64;
            for f in [at.saturating_sub(1), at, at + 1] {
                if f <= MASK {
                    raws.push((3 << 32) + f as i64);
                    raws.push(-((3 << 32) + f as i64));
                }
            }
        }
    }
    let mut state = 0x878u64;
    for _ in 0..40 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        raws.push(state as i64);
    }
    raws
}

#[test]
fn fixed_to_string_rounds_the_exact_value_half_away_at_every_precision() {
    let raws = corpus();
    let mut body = String::new();
    for (i, raw) in raws.iter().enumerate() {
        let literal = exact_text(*raw);
        // The folded constant (default precision) beside the run-time render.
        body.push_str(&format!(
            "  LET x{i} AS Fixed = {literal}\n  io::print(\"f{i} \" & toString({literal}F))\n  renderAll(\"r{i}\", x{i})\n"
        ));
    }
    let source = format!(
        "IMPORT io

FUNC at(x AS Fixed, n AS Integer) AS String
  RETURN toString(x, n)
END FUNC

FUNC renderAll(tag AS String, x AS Fixed) AS Nothing
  FOR n = 0 TO 32
    io::print(tag & \" \" & toString(n) & \" \" & at(x, n))
  NEXT
END FUNC

FUNC main() AS Integer
{body}  RETURN 0
END FUNC
"
    );
    let project = common::temp_project("fixed_tostring_exact_rounding", &source);
    let exe = common::build_project(&project);
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    assert!(out.status.success(), "program failed");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = stdout.lines();
    let mut wrong = Vec::new();
    for (i, raw) in raws.iter().enumerate() {
        let folded = lines.next().expect("a folded line");
        let want = format!("f{i} {}", oracle(*raw, 2));
        if folded != want {
            wrong.push(format!(
                "raw {raw:#x} folded: got {folded:?}, want {want:?}"
            ));
        }
        for n in 0..=32u32 {
            let line = lines.next().expect("a run-time line");
            let want = format!("r{i} {n} {}", oracle(*raw, n));
            if line != want {
                wrong.push(format!("raw {raw:#x} at {n}: got {line:?}, want {want:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong renderings:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
