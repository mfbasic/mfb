//! `__http_bodylessResponse` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' bug-986: the one rule for "this response has no body, whatever its framing
' headers say" (RFC 9112 §6.3 rules 1-2): a response to HEAD, or a 1xx, 204 or
' 304 status. `__http_frameComplete` (the response is complete at the end of
' its head) and `__http_decodeBody` (the body is empty) both ask it, so the
' drive's completion and the parsed body cannot disagree. `method` is the
' normalized verb `__http_startExchange` stored in `PendingState.method`.
' bug-1664: the server's writer asks it too (`__http_handleRequest`/`...SSL`,
' with the parsed request's method), so it never sends body bytes the client
' side of this package would discard.
' bug-1661: a 1xx other than 101 is interim and never reaches this test as a
' final response (`__http_finalHeadStart` walks past it); a 1xx is still bodyless.
FUNC __http_bodylessResponse(status AS Integer, method AS String) AS Boolean
  IF method = "HEAD" THEN
    RETURN TRUE
  END IF
  IF status >= 100 AND status <= 199 THEN
    RETURN TRUE
  END IF
  RETURN status = 204 OR status = 304
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_bodylessResponse", BODY));
}
