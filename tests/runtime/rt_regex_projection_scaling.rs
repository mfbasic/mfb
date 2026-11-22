//! bug-1504: `regex::replace`, `regex::split` and `regex::findAllMatches` cost the matching
//! work plus time linear in the subject and the output.
//!
//! Each projected match sliced the subject with `strings::mid(value, start, len)`, and `mid`
//! maps a scalar start to a byte offset by scanning from byte 0, so a call with `m` matches over
//! an `n`-scalar subject cost O(m * n): 240,000 scalars and 80,000 matches took 7.3 s in
//! `replace` against 0.07 s in `count`, which walks the same match sequence and slices nothing.
//! The program runs all three on `"ab,"` repeated, and checks the results.
//! Wall time at `n` and `4n` repeats; see `common::scaling` for the measure.
//!
//! Exact results on edge inputs (groups, `$k`, `${name}`, zero-width matches, non-ASCII
//! subjects) are pinned by `tests/rt-behavior/regex/regex-projection-edges-rt`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 15_000;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT regex\nIMPORT collections\n\n\
         FUNC main() AS Nothing\n  \
         LET base AS String = strings::repeat(\"ab,\", {n})\n  \
         LET replaced AS String = regex::replace(base, \"a(b)\", \"$1\")\n  \
         LET parts AS List OF String = regex::split(base, \",\")\n  \
         LET found AS List OF regex::MatchInfo = regex::findAllMatches(base, \"a(b)\")\n  \
         LET last AS regex::MatchInfo = collections::get(found, len(found) - 1)\n  \
         io::print(toString(len(replaced)) & \" \" & toString(len(parts)) & \" \" & \
         toString(len(found)) & \" \" & last.text & \" \" & \
         collections::get(last.groups, 1).text)\n\
         END FUNC\n"
    )
}

fn expect(n: u64) -> String {
    // "ab," -> "b,": 2 scalars per repeat; split leaves an empty tail; one match per repeat.
    format!("{} {} {} ab b", 2 * n, n + 1, n)
}

#[test]
fn regex_projection_is_linear_in_the_subject() {
    common::scaling::assert_linear(
        "bug-1504",
        "b1504_regex_projection",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}
