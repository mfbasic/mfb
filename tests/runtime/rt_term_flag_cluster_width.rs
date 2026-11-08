//! bug-1117: a pair of regional indicators (a flag) is one two-column cell.
//!
//! Terminals draw `🇯🇵` as a two-column glyph, but every measuring and stamping
//! path took a cluster's width from its base scalar, and a regional indicator's
//! own width is 1: `term::measureText("🇯🇵")` was `1`, and the `|` after the flag
//! in `drawText`/`io::write` was stamped on the flag's second column, so the rest
//! of the row shifted one column against the terminal. One cell-cluster function
//! now serves every path; a lone indicator keeps width 1. A control character is
//! its own cell there too, so `"\r\n"` measures 2, as `drawText` advances 2.

#[path = "../common/mod.rs"]
mod common;
use common::*;

const PROGRAM: &str = "IMPORT io\nIMPORT term\n\nFUNC main AS Integer\n  term::on()\n  \
LET flag AS Integer = term::measureText(\"\\u{1F1EF}\\u{1F1F5}\")\n  \
LET lone AS Integer = term::measureText(\"\\u{1F1EF}\")\n  \
LET three AS Integer = term::measureText(\"\\u{1F1EF}\\u{1F1F5}\\u{1F1FA}\")\n  \
LET crlf AS Integer = term::measureText(\"\\r\\n\")\n  \
term::clear()\n  \
term::drawText(0, 0, \"\\u{1F1EF}\\u{1F1F5}|\")\n  term::drawText(0, 3, \"X\")\n  \
term::moveTo(1, 0)\n  io::write(\"\\u{1F1FA}\\u{1F1F8}|\")\n  term::drawText(1, 3, \"Y\")\n  \
term::drawGlyph(2, 0, 127471)\n  term::drawText(2, 1, \"Z\")\n  \
term::sync()\n  term::off()\n  \
io::print(\"flag=\" & toString(flag) & \" lone=\" & toString(lone) & \" three=\" & \
toString(three) & \" crlf=\" & toString(crlf))\n  RETURN 0\nEND FUNC\n";

/// The presented text with the styling and cursor sequences between cells dropped.
fn visible(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let mut text = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            text.push(c);
        }
    }
    text
}

#[test]
fn a_flag_measures_and_stamps_two_columns() {
    let exe = build_project(&temp_project("bug1117_flag_cluster", PROGRAM));
    let bytes = run_under_pty_bytes(&exe);
    let text = visible(&bytes);
    assert!(
        text.contains("flag=2 lone=1 three=3 crlf=2"),
        "a flag measures 2, a lone indicator 1, a third indicator starts a new \
         cluster, and CR LF are two cells: {text:?}"
    );
    for (row, line) in [
        ("drawText", "\u{1F1EF}\u{1F1F5}|X"),
        ("io::write", "\u{1F1FA}\u{1F1F8}|Y"),
    ] {
        assert!(
            text.contains(line),
            "{row}: the `|` after a flag is in the flag's third column, so the \
             cell drawn at column 3 follows it directly: {text:?}"
        );
    }
    assert!(
        text.contains("\u{1F1EF}Z"),
        "drawGlyph: a lone regional indicator keeps width 1: {text:?}"
    );
}
