//! `__http_isToken` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-1668: TRUE when `s` is a non-empty RFC 9110 §5.6.2 `token` (`1*tchar`): ASCII
' letters and digits and `!#$%&'*+-.^_`|~`. A request method is one; a space, a control
' byte, a delimiter or a non-ASCII byte is not.
FUNC __http_isToken(s AS String) AS Boolean
  IF s = "" THEN
    RETURN FALSE
  END IF
  FOR EACH b IN strings::toBytes(s)
    LET v AS Integer = toInteger(b)
    LET ok AS Boolean = (v >= 48 AND v <= 57) OR (v >= 65 AND v <= 90) OR (v >= 97 AND v <= 122) OR v = 33 OR (v >= 35 AND v <= 39) OR v = 42 OR v = 43 OR v = 45 OR v = 46 OR (v >= 94 AND v <= 96) OR v = 124 OR v = 126
    IF ok = FALSE THEN
      RETURN FALSE
    END IF
  NEXT
  RETURN TRUE
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_isToken", BODY));
}
