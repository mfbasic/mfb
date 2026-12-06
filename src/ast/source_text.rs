//! The one place `.mfb` source text is read from disk (bug-1898).
//!
//! Every consumer that turns a source file into text — the build and test front end
//! (`parse_project`), `mfb fmt` and `mfb doc` on a single file — reads through
//! [`read_source_file`], so what each of them sees is the same text.

use std::fs;
use std::io;
use std::path::Path;

/// The UTF-8 byte-order mark. Editors on Windows write it at the start of a file; it
/// is an encoding signature, not part of the program text.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// `source` without ONE leading byte-order mark. A U+FEFF anywhere else (or a second
/// one straight after the first) is left in place: the lexer still reports it as an
/// unexpected character. Dropping the mark here, before any offset, line or column is
/// computed, leaves the numbering of the rest of the file exactly as written.
pub(super) fn strip_leading_bom(source: &str) -> &str {
    source.strip_prefix(BYTE_ORDER_MARK).unwrap_or(source)
}

/// Read the `.mfb` file at `path` as text, minus one leading byte-order mark.
pub fn read_source_file(path: &Path) -> io::Result<String> {
    let mut text = fs::read_to_string(path)?;
    let mark = text.len() - strip_leading_bom(&text).len();
    text.drain(..mark);
    Ok(text)
}
