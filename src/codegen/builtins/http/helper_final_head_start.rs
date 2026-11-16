//! `__http_finalHeadStart` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' The byte offset in `raw` where the FINAL response's head starts: the client's
' one frame walk past interim responses (RFC 9110 §15.2: a client MUST parse one
' or more 1xx responses before the final one). A complete head whose status is
' 1xx other than 101 is interim: it has no body (RFC 9112 §6.3 rule 1), so the
' walk continues at the byte after its CRLF CRLF. 101 ends HTTP/1.1 on the
' connection, so it is final. A head whose CRLF CRLF has not arrived stops the
' walk at its own start, interim or not: `__http_frameComplete` then reports the
' frame incomplete and `__http_parseResponse` parses that unterminated head.
' Both ask this helper, so the drive's completion and the parsed response
' always name the same head. `__http_statusOfHead` never raises.
FUNC __http_finalHeadStart(raw AS List OF Byte) AS Integer
  LET separator AS List OF Byte = strings::toBytes("\r\n\r\n")
  MUT start AS Integer = 0
  WHILE TRUE
    LET he AS Integer = __http_indexOfBytes(raw, separator, start)
    IF he < 0 THEN
      RETURN start
    END IF
    LET status AS Integer = __http_statusOfHead(__http_bytesToText(__http_byteSlice(raw, start, he)))
    IF status < 100 OR status > 199 OR status = 101 THEN
      RETURN start
    END IF
    start = he + 4
  END WHILE
  RETURN start
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_finalHeadStart", BODY));
}
