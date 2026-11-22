//! `__astrings_findMatches` — shared private helper for the `astrings` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"REM Non-overlapping left-to-right scalar start indices of `needle` in `text`.
REM bug-1505: the separators are found by the native `strings::split` (one linear pass,
REM leftmost and non-overlapping, the same matches `strings::replace` makes on the text
REM two lines before this is called), and each match's scalar start is the running scalar
REM length of the pieces and needles before it. The old scan tested
REM `strings::mid(text, pos, nlen) = needle` at EVERY position, and `mid` maps a scalar
REM index to a byte offset by scanning from byte 0, so it was O(n^2).
FUNC __astrings_findMatches(text AS String, needle AS String) AS List OF Integer
  MUT matches AS List OF Integer = []
  LET nlen AS Integer = __astrings_scalarCountStr(needle)
  IF nlen = 0 THEN
    RETURN matches
  END IF
  MUT pos AS Integer = 0
  MUT first AS Boolean = TRUE
  FOR EACH piece IN strings::split(text, needle)
    IF first THEN
      first = FALSE
    ELSE
      matches = collections::append(matches, pos)
      pos = pos + nlen
    END IF
    pos = pos + len(piece)
  NEXT
  RETURN matches
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("astrings_findMatches", BODY));
}
