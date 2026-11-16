//! `__http_serializeHead` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' The status line + headers block. The reason phrase, `Content-Length` and
' `Connection` are always server-supplied (a handler-set framing header is
' dropped, §F.5.3): the phrase is derived from the status, never taken from
' `resp.reason` (bug-865).
' bug-506 / OS-55: nothing carrying a control byte is ever interpolated. The
' server substitutes a 500 for such a response before it gets here
' (`__http_checkResponse`); this FAIL is the fail-closed backstop for any other
' path, so a CR/LF/NUL in a reflected value can never split the response.
' bug-1664: `Content-Length` is the length of the content the response
' describes, so a reply to HEAD (whose body the writer withholds) and a 304
' keep it; a 1xx or 204 carries none (RFC 9110 §8.6 MUST NOT).
FUNC __http_serializeHead(resp AS Response) AS String
  LET crlf AS String = "\r\n"
  MUT head AS String = "HTTP/1.1 " & toString(resp.status) & " " & __http_reasonPhrase(resp.status) & crlf
  FOR EACH entry IN resp.headers
    IF __http_hasControlBytes(entry.key) OR __http_hasFieldControlBytes(entry.value) THEN
      FAIL error(errorCode::ErrInvalidArgument, "invalid header: control character")
    END IF
    LET lname AS String = strings::lower(entry.key)
    IF lname <> "content-length" AND lname <> "connection" THEN
      head = head & entry.key & ": " & entry.value & crlf
    END IF
  NEXT
  IF resp.status >= 200 AND resp.status <> 204 THEN
    head = head & "Content-Length: " & toString(len(resp.body)) & crlf
  END IF
  head = head & "Connection: close" & crlf
  head = head & crlf
  RETURN head
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_serializeHead", BODY));
}
