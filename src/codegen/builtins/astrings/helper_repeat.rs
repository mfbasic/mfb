//! `__astrings_repeat` — shared private helper for the `astrings` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"FUNC __astrings_repeat(a AS AttributedString, times AS Integer) AS AttributedString
  LET text AS String = toString(a)
  LET newText AS String = strings::repeat(text, times)
  LET n AS Integer = astrings::scalarLen(a)
  LET spans AS List OF AttrSpan = astrings::readSpans(a)
  REM bug-1005: one pass per span written (copy-major), so no spans means no passes.
  LET per AS Integer = len(spans)
  LET total AS Integer = per * times
  MUT out AS List OF AttrSpan = []
  MUT i AS Integer = 0
  WHILE i < total
    LET offset AS Integer = (i / per) * n
    LET s AS AttrSpan = collections::get(spans, i MOD per)
    out = collections::append(out, AttrSpan[s.start + offset, s.endIndex + offset, s.seq, s.class, s.member, s.text, s.number, s.origin + offset])
    i = i + 1
  END WHILE
  RETURN __astrings_assemble(newText, out)
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("astrings_repeat", BODY));
}
