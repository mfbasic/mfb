//! bug-1505: `astrings::toMarkdown` and `strings::replace` on an `AttributedString` run in
//! time linear in the text length.
//!
//! `toMarkdown` resolved the style of every scalar with `__astrings_mdStateAt(a, i)`, which
//! called `astrings::getAttributes(a, i)`, which recomputed `astrings::scalarLen(a)` and
//! `astrings::readSpans(a)` on every call, so the render was O(n^2) even with one span (160,000
//! scalars took 81 s). `strings::replace` located its matches with `__astrings_findMatches`,
//! which tested `strings::mid(text, pos, nlen) = needle` at every scalar position and so
//! scanned from byte 0 each time (54 s at 160,000 scalars), although the plain `strings::replace`
//! it also calls had already found them natively. The program runs both on one text; the second
//! half uses many matches and many spans so a per-match or per-span copy shows too.
//! Wall time at `n` and `4n` repeats; see `common::scaling` for the measure.
//!
//! Exact output on edge inputs is pinned by
//! `tests/rt-behavior/astrings/astrings-linear-edges-rt`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 5_000;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT astrings\n\n\
         FUNC main() AS Nothing\n  \
         LET base AS String = strings::repeat(\"\\u{{E9}},\", {n})\n  \
         LET bold AS AttributedString = astrings::addAttribute(astrings::fromString(base), 0, 1000, astrings::bold())\n  \
         LET md AS String = astrings::toMarkdown(bold)\n  \
         LET replaced AS AttributedString = strings::replace(astrings::fromString(base), \",\", \";\")\n  \
         LET kept AS AttributedString = strings::replace(bold, \",\", \";\")\n  \
         io::print(toString(len(md)) & \" \" & toString(len(toString(replaced))) & \" \" & \
         toString(len(astrings::toMarkdown(kept))))\n\
         END FUNC\n"
    )
}

fn expect(n: u64) -> String {
    // `\u{E9},` is 2 scalars. One bold span over scalars 0..=1000 adds `**` twice to the
    // 2n-scalar text. Replacing every `,` by `;` keeps the length; in `kept` the 500 commas
    // inside the span leave it as 501 one-scalar bold runs, each `**\u{E9}**` (4 markers).
    format!("{} {} {}", 2 * n + 4, 2 * n, 2 * n + 4 * 501)
}

#[test]
fn markdown_and_attributed_replace_are_linear_in_the_text() {
    common::scaling::assert_linear(
        "bug-1505",
        "b1505_astrings_linear",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}
