//! bug-1782: `datetime::format`, `datetime::parse` and `datetime::parseIso` run in time
//! linear in the pattern/value length.
//!
//! All three read their text one scalar at a time with `strings::mid(text, i, 1)`, and
//! `mid` maps a scalar index to a byte offset by scanning from byte 0, so the walk was
//! O(n^2): a 160,000-character pattern took 2 to 8 s. The program drives every shape the
//! bug names: a quoted literal and repeated fields through `format`, the same two through
//! `parse` (the repeated-field pattern also reads month names and weekday names, the
//! helpers that used to lower and re-scan the whole value per token), and a long fraction
//! through `parseIso`. Wall time at `n` and `4n`; see `common::scaling` for the measure.
//!
//! The exact results and error codes on small inputs stay pinned by the datetime
//! `rt-behavior` fixtures (`datetime-format-valid`, `datetime-parse-*`).

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

const N: u64 = 40_000;
const SCALE: u64 = 4;
const MAX_RATIO: f64 = 8.0;

fn program(n: u64) -> String {
    let fields = n / 11;
    let names = n / 8;
    format!(
        "IMPORT io\nIMPORT strings\nIMPORT datetime\n\n\
         FUNC main() AS Nothing\n  \
         LET t AS datetime::DateTime = datetime::inZone(datetime::fromMillis(1709618828000), datetime::utc())\n  \
         LET lit AS String = strings::repeat(\"a\", {n})\n  \
         io::print(toString(len(datetime::format(t, \"yyyy'\" & lit & \"'MM\"))))\n  \
         io::print(toString(len(datetime::format(t, strings::repeat(\"yyyy-MM-dd \", {fields})))))\n  \
         io::print(datetime::toIso(datetime::parse(\"2024\" & lit & \"03\", \"yyyy'\" & lit & \"'MM\")))\n  \
         io::print(datetime::toIso(datetime::parse(strings::repeat(\"2024-03-05 \", {fields}), strings::repeat(\"yyyy-MM-dd \", {fields}))))\n  \
         io::print(datetime::toIso(datetime::parse(strings::repeat(\"Tue Mar \", {names}), strings::repeat(\"EEE MMM \", {names}))))\n  \
         io::print(datetime::toIso(datetime::parseIso(\"2024-03-05T06:07:08.\" & strings::repeat(\"1\", {n}) & \"Z\")))\n\
         END FUNC\n"
    )
}

fn expect(n: u64) -> String {
    format!(
        "{}\n{}\n2024-03-01T00:00:00.000Z\n2024-03-05T00:00:00.000Z\n\
         1970-03-01T00:00:00.000Z\n2024-03-05T06:07:08.111Z",
        n + 6,
        11 * (n / 11)
    )
}

#[test]
fn the_datetime_text_members_are_linear_in_the_text_length() {
    common::scaling::assert_linear(
        "bug-1782",
        "b1782_datetime_text",
        N,
        SCALE,
        MAX_RATIO,
        &program,
        &expect,
    );
}
