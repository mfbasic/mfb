//! bug-1503: `encoding::htmlEscape` and `encoding::htmlUnescape` run in time linear in the
//! text length.
//!
//! Both read the text one scalar at a time with `strings::mid(text, i, 1)`, and `mid` maps a
//! scalar index to a byte offset by scanning from byte 0, so the whole call was O(n^2): 256,000
//! characters took over a minute. The program round-trips a text that carries references,
//! markup characters and non-ASCII scalars, so both codecs and the `&...;` body scan run.
//! Wall time at `n` and `4n` repeats; see `common::scaling` for the measure.
//!
//! The exact results and error codes on small inputs are pinned by the
//! `tests/rt-behavior/encoding/html-codec-edges-rt` fixture.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 1_500;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT encoding\n\n\
         FUNC main() AS Nothing\n  \
         LET text AS String = strings::repeat(\"a&lt;\\u{{E9}}&amp;\", {n})\n  \
         LET plain AS String = encoding::htmlUnescape(text)\n  \
         LET again AS String = encoding::htmlEscape(plain)\n  \
         io::print(toString(len(plain)) & \" \" & toString(len(again)) & \" \" & \
         toString(again = text))\n\
         END FUNC\n"
    )
}

fn expect(n: u64) -> String {
    // `a<é&` is 4 scalars per repeat; `a&lt;é&amp;` is 11.
    format!("{} {} TRUE", 4 * n, 11 * n)
}

#[test]
fn the_html_codecs_are_linear_in_the_text_length() {
    common::scaling::assert_linear(
        "bug-1503",
        "b1503_html_codec",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}
