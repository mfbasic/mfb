//! `__astrings_isWinner` — shared private helper for the `astrings` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"REM Whether `s` is the winning span for its (class, member) among `covering`:
REM no covering span of its class+member has a higher origin (the start it was
REM added at, which a flank or clipped piece keeps: bug-1646) or an equal origin
REM and a higher seq (later insertion). One span per (class, member) wins.
FUNC __astrings_isWinner(s AS AttrSpan, covering AS List OF AttrSpan) AS Boolean
  FOR EACH t IN covering
    IF t.class = s.class AND t.member = s.member THEN
      IF t.origin > s.origin THEN
        RETURN FALSE
      END IF
      IF t.origin = s.origin AND t.seq > s.seq THEN
        RETURN FALSE
      END IF
    END IF
  NEXT
  RETURN TRUE
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("astrings_isWinner", BODY));
}
