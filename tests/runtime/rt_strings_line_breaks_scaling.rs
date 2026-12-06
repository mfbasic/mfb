//! bug-1502: `strings::lineBreaks` runs in time linear in the text length.
//!
//! `__strings_lbUnits` built its unit table through `units = __strings_lbPush(units, ...)`,
//! and `__strings_lbPush` appended to its list PARAMETER. A parameter cannot reuse the
//! caller's buffer, so every unit copied the whole table so far: O(n^2) bytes, 80,000 scalars
//! took ~30 s. The program runs two texts, one with a break opportunity at every scalar
//! (`a` + CJK ideograph) and one with spaces and punctuation, and checks the counts.
//! Wall time at `n` and `4n` repeats; see `common::scaling` for the measure.
//!
//! bug-2420: a run of regional indicators too. LB30a asks, at every position inside the run,
//! whether an even number of indicators precede it; counting them back from each position
//! cost O(r^2) for a run of `r` (80,000 indicators took 10.7 s). The run parity is now carried
//! through the verdict loop, so `n` indicators give `n / 2` breaks (one after each pair, the
//! last being the end of text) in linear time.
//!
//! Exact breaks on edge inputs are pinned by `tests/rt-behavior/strings/line-breaks-valid`,
//! `tests/rt-behavior/strings/line-breaks-edges-rt` and the UAX #14 conformance run
//! (`tests/runtime/rt_strings_line_breaks.rs`).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 3_000;
/// Indicators in the regional-indicator run at the small size (bug-2420); `4 * RI_N` at the large.
const RI_N: u64 = 10_000;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\n\n\
         FUNC main() AS Nothing\n  \
         LET cjk AS List OF strings::LineBreak = strings::lineBreaks(strings::repeat(\"a\\u{{4E00}}\", {n}))\n  \
         LET prose AS List OF strings::LineBreak = strings::lineBreaks(strings::repeat(\"ab, \", {n}))\n  \
         io::print(toString(len(cjk)) & \" \" & toString(len(prose)) & \" \" & \
         toString(collections::get(cjk, len(cjk) - 1).index))\n\
         END FUNC\n"
    )
    .replace("IMPORT strings\n", "IMPORT strings\nIMPORT collections\n")
}

fn expect(n: u64) -> String {
    // A break before every scalar of `a<ideograph>` repeated, and one after each space.
    format!("{} {} {}", 2 * n, n, 2 * n)
}

#[test]
fn line_breaks_is_linear_in_the_text_length() {
    common::scaling::assert_linear(
        "bug-1502",
        "b1502_line_breaks",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}

fn ri_program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT collections\n\n\
         FUNC main() AS Nothing\n  \
         LET ri AS List OF strings::LineBreak = strings::lineBreaks(strings::repeat(\"\\u{{1F1E6}}\", {n}))\n  \
         io::print(toString(len(ri)) & \" \" & toString(collections::get(ri, 0).index) & \" \" & \
         toString(collections::get(ri, len(ri) - 1).index))\n\
         END FUNC\n"
    )
}

fn ri_expect(n: u64) -> String {
    // A break after every pair of indicators (the last is the end of text): the first is at
    // scalar 2, the last at `n`.
    format!("{} 2 {}", n / 2, n)
}

#[test]
fn line_breaks_is_linear_in_a_regional_indicator_run() {
    common::scaling::assert_linear(
        "bug-2420",
        "b2420_line_breaks_ri",
        RI_N,
        SCALE,
        MAX_RATIO,
        &ri_program,
        &ri_expect,
    );
}
