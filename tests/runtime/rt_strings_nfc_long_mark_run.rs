//! bug-1648: `strings::normalizeNfc` orders one long run of combining marks in time linear
//! (times a log factor) in its length.
//!
//! The canonical-ordering stage was an adjacent-swap sort that stepped back one position
//! after each swap, so a run whose classes alternate (`U+0315` ccc 232, `U+0300` ccc 230)
//! cost 1 + 2 + ... + n swaps: 16,000 pairs took ~0.4 s and every doubling cost 4x. The
//! program normalizes `"a"` followed by `n` such pairs. The run sorts to all the grave
//! accents then all the commas, and the first grave composes with `a` to `U+00E0`, so the
//! result is one scalar shorter than the input. Wall time at `n` and `4n` pairs; see
//! `common::scaling` for the measure. Exact orderings, blocking and composition are pinned
//! by `tests/rt-behavior/strings/nfc-blocked-composition-rt` and the NormalizationTest
//! conformance run.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 16_000;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT collections\n\n\
         FUNC main() AS Nothing\n  \
         LET s AS String = \"a\" & strings::repeat(\"\\u{{315}}\\u{{300}}\", {n})\n  \
         LET r AS String = strings::normalizeNfc(s)\n  \
         LET first AS Integer = toInteger(collections::get(strings::toScalars(r), 0))\n  \
         LET last AS Integer = toInteger(collections::get(strings::toScalars(r), len(r) - 1))\n  \
         io::print(\"in=\" & toString(len(s)) & \" out=\" & toString(len(r)) & \" first=\" & toString(first) & \" last=\" & toString(last))\n\
         END FUNC\n"
    )
}

fn expect(n: u64) -> String {
    // 0xE0 = a-grave, 0x315 = 789 is the class-232 mark every run ends with.
    format!("in={} out={} first=224 last=789", 2 * n + 1, 2 * n)
}

#[test]
fn normalize_nfc_orders_a_long_mark_run_in_near_linear_time() {
    common::scaling::assert_linear(
        "bug-1648",
        "b1648_nfc_mark_run",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}
