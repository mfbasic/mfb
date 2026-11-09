//! `http::done` — descriptor entry (source-backed, body `__http_done`).

use crate::codegen::registry::{Body, Implementation, RegistryFunction, RegistryPackage};
use crate::types::ParameterType;

const INTRO: &str = r#"Report whether an HTTP stream's response is complete."#;

const DESC: &str = r#"`done` returns `TRUE` when the exchange has finished and no further `http::pump`
is needed — the drive loop's exit condition. It is `TRUE` when any of three things
holds: a transport error was captured (`state.err <> 0`); the peer closed the
connection (`state.closed`, the `Connection: close` terminator); or the bytes
accumulated so far already form a complete response frame (Content-Length
satisfied, or the final `chunked` chunk seen). The frame check is an early-out, so
a well-framed reply completes before the peer's EOF is observed. A response that
has no body — the reply to a `HEAD` request (`state.method`), or a `1xx`, `204`
or `304` status — is complete as soon as its head has arrived, whatever its
`Content-Length` or `Transfer-Encoding` say.

`done` is a pure predicate over `stream.state`: it neither reads the socket nor
mutates STATE. Call it at the top of the drive loop; once it is `TRUE`, call
`http::finish` to obtain the `http::Response`.

Checking whether the accumulated bytes already frame a complete response reads
the `Content-Length`/`Transfer-Encoding` header values: a malformed header map
can raise `ErrIndexOutOfRange`, `ErrInvalidArgument`, or `ErrNotFound`.
`ErrOutOfMemory` means the program ran out of memory."#;

const EX: &str = r#"```
IMPORT net
IMPORT http

FUNC main() AS Nothing
  RES s AS http::Stream STATE http::PendingState = http::startRead(net::toUrl("http://example.com/"))
  WHILE http::done(s) = FALSE
    IF http::ready(s) THEN
      http::pump(s)
    END IF
  END WHILE
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"' `TRUE` iff the response is complete: a failure, clean EOF, or a fully-framed
' response (Content-Length satisfied / final chunk — an early-out before EOF).
FUNC __http_done(s AS Stream STATE PendingState) AS Boolean
  IF s.state.err <> 0 THEN
    RETURN TRUE
  END IF
  IF s.state.closed THEN
    RETURN TRUE
  END IF
  RETURN __http_frameComplete(s.state.raw, s.state.method)
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "done",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Stream STATE PendingState"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![super::req("stream", "The bound stream from `http::startRead`. `done` only reads its state. The stream stays open; it is closed when its binding leaves scope.", &[], ParameterType::named("Stream"))],
            return_type: ParameterType::Boolean,
            errors: vec!["ErrIndexOutOfRange", "ErrInvalidArgument", "ErrNotFound", "ErrOutOfMemory"],
            body: Body::mfb(BODY, "__http_done"),
        }],
    });
}
