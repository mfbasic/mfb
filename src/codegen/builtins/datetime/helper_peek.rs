//! `__datetime_peek` — shared private helper for the `datetime` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' A bounded fixed-count slice of the scalar list `value`: the `count` scalars from
' `start` as a String when the input actually has that many left, and `""` when it
' does not (bug-306 S1).
'
' Truncated or malformed input is a STRUCTURAL problem and this module documents
' those as ErrInvalidFormat (77050003). Returning `""` lets each caller reach its
' own mismatch path and report the documented code, instead of leaking an
' internal-looking index error to the caller.
'
' bug-1782: `value` is the text's `strings::toScalars` list, decoded once by the
' caller. `strings::mid(text, i, n)` maps a scalar index to a byte offset by scanning
' from byte 0 on every call, so reading a text through it is O(n^2). `count` is a
' token width (at most nine), so the copy below is constant work.
FUNC __datetime_peek(value AS List OF Scalar, start AS Integer, count AS Integer) AS String
  IF start < 0 OR count <= 0 THEN
    RETURN ""
  END IF
  IF start + count > len(value) THEN
    RETURN ""
  END IF
  MUT out AS String = ""
  MUT k AS Integer = 0
  WHILE k < count
    out = out & strings::fromScalars([collections::get(value, start + k)])
    k = k + 1
  END WHILE
  RETURN out
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("datetime_peek", BODY));
}
