//! `__http_buildResponse` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' Parse + dispatch, mapping framing errors to 400/413 (the head caps' 431 is
' the frame scan's, answered before a request gets here). 404/500 are handled
' by `dispatch`, so this never fails — the accept loop is crash-proof (§F.5.1).
' bug-506 / OS-55: the handler's response is checked for control bytes before
' it is returned, so a reflected CR/LF/NUL is a 500, never a split response.
' bug-1664: the response travels with the request's normalized method, so the
' writer can ask `__http_bodylessResponse` (a reply to HEAD carries no body
' bytes); a request that did not parse answers with method "".
FUNC __http_buildResponse(raw AS List OF Byte, routes AS List OF Route) AS __http_Served
  MUT parseErr AS Integer = 0
  MUT req AS Request = __http_emptyRequest()
  req = __http_parseRequest(raw) TRAP(e)
    parseErr = e.code
    RECOVER __http_emptyRequest()
  END TRAP
  IF parseErr = errorCode::ErrOverflow THEN
    RETURN __http_Served[__http_status(413, "Payload Too Large"), ""]
  END IF
  IF parseErr <> 0 THEN
    RETURN __http_Served[__http_status(400, "Bad Request"), ""]
  END IF
  RETURN __http_Served[__http_checkResponse(__http_dispatch(req, routes)), req.method]
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_buildResponse", BODY));
}
