//! `__http_statusLineStatus` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-1667: the status of a response head's first line, or -1 when it is not a status
' line. The grammar is RFC 9112 §4:
'   status-line = HTTP-version SP status-code [ SP reason-phrase ]
' with `status-code = 3DIGIT` held to 100..599 (no other status heads a valid response)
' and a reason phrase free of control bytes (HTAB aside). The control-byte rule is also
' the one rule for a bare-LF response: it has no CRLF CRLF, so its whole message arrives
' as one "line" and the first LF lands in the reason, which fails here.
' It never raises, so the frame walk (`__http_statusOfHead`, which must not raise) and
' the parse (`__http_parseStatusLine`) read one grammar and cannot disagree about a head.
FUNC __http_statusLineStatus(line AS String) AS Integer
  LET firstSpace AS Integer = __http_indexOf(line, " ", 0)
  IF firstSpace < 0 THEN
    RETURN -1
  END IF
  IF __http_isHttpVersion(__http_slice(line, 0, firstSpace)) = FALSE THEN
    RETURN -1
  END IF
  LET afterVersion AS String = __http_slice(line, firstSpace + 1, len(line))
  LET secondSpace AS Integer = __http_indexOf(afterVersion, " ", 0)
  MUT statusText AS String = afterVersion
  MUT reason AS String = ""
  IF secondSpace >= 0 THEN
    statusText = __http_slice(afterVersion, 0, secondSpace)
    reason = __http_slice(afterVersion, secondSpace + 1, len(afterVersion))
  END IF
  IF len(statusText) <> 3 OR len(strings::toBytes(statusText)) <> 3 OR __http_hasFieldControlBytes(reason) THEN
    RETURN -1
  END IF
  LET status AS Integer = __http_decToInt(statusText) TRAP(e)
    RECOVER -1
  END TRAP
  IF status < 100 OR status > 599 THEN
    RETURN -1
  END IF
  RETURN status
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_statusLineStatus", BODY));
}
