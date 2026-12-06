//! `__http_isHttpVersion` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-1667 / bug-1668: `HTTP-version = "HTTP/" DIGIT "." DIGIT` (RFC 9112 §2.3), the one
' rule the client's status line and the server's request line hold their version token
' to. ASCII only: eight scalars AND eight bytes, so `__http_charAt` (which cannot raise,
' and is never asked past the end) reads each one as a byte.
FUNC __http_isHttpVersion(token AS String) AS Boolean
  IF len(token) <> 8 OR len(strings::toBytes(token)) <> 8 OR strings::startsWith(token, "HTTP/") = FALSE THEN
    RETURN FALSE
  END IF
  LET major AS String = __http_charAt(token, 5)
  LET minor AS String = __http_charAt(token, 7)
  RETURN major >= "0" AND major <= "9" AND __http_charAt(token, 6) = "." AND minor >= "0" AND minor <= "9"
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_isHttpVersion", BODY));
}
