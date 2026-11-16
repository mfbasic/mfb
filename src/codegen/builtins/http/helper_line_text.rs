//! `__http_lineText` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' One head line: UTF-8 when it is valid UTF-8, else ISO-8859-1 -- each byte
' 0x00-0xFF is the scalar U+0000-U+00FF (the reading RFC 9110 §5.5 gives
' `obs-text` historically), so the value is kept, lossless, rather than lost.
FUNC __http_lineText(b AS List OF Byte) AS String
  RETURN toString(b)
  TRAP(e)
    MUT scalars AS List OF Scalar = []
    FOR EACH x IN b
      scalars = collections::append(scalars, toScalar(x))
    NEXT
    RETURN strings::fromScalars(scalars)
  END TRAP
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_lineText", BODY));
}
