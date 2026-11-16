//! `__http_headText` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-1666: the client's decode of a RESPONSE head (`raw` between the head's
' first byte and its CRLF CRLF). The head is bytes until it is decoded line by
' line (`__http_lineText`), so a byte that is not UTF-8 -- RFC 9110 §5.5
' `obs-text` (0x80-0xFF) in a field value -- changes only the line that holds
' it; the status line and every other field decode as UTF-8 as before. Never
' raises and never returns "" for a non-empty head.
FUNC __http_headText(raw AS List OF Byte) AS String
  LET crlf AS List OF Byte = strings::toBytes("\r\n")
  MUT lines AS List OF String = []
  MUT start AS Integer = 0
  MUT eol AS Integer = __http_indexOfBytes(raw, crlf, 0)
  WHILE eol >= 0
    lines = collections::append(lines, __http_lineText(__http_byteSlice(raw, start, eol)))
    start = eol + 2
    eol = __http_indexOfBytes(raw, crlf, start)
  END WHILE
  lines = collections::append(lines, __http_lineText(__http_byteSlice(raw, start, len(raw))))
  RETURN strings::join(lines, "\r\n")
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_headText", BODY));
}
