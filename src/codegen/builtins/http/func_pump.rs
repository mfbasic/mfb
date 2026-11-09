//! `http::pump` — descriptor entry (source-backed, body `__http_pump`).

use crate::codegen::registry::{Body, Implementation, RegistryFunction, RegistryPackage};
use crate::types::ParameterType;

const INTRO: &str =
    r#"Perform one non-blocking read on an HTTP stream, accumulating the response."#;

const DESC: &str = r#"`pump` does one non-blocking read of whatever bytes are available on `stream` and
appends them to `stream.state.raw`. It is internally gated on readiness (it calls
the same probe as `http::ready`), so it never blocks: when no bytes are available
it returns immediately having done nothing. A read that returns zero bytes marks
the stream `state.closed = TRUE` (the peer closed, the `Connection: close`
terminator); a transport failure is captured in `state.err` rather than raised,
so the drive loop stays simple and the error surfaces from `http::finish`.

Each call reads at most one 64 KiB chunk, so a large reply is accumulated across
several `pump` calls — the point of the cooperative API. If the accumulated
`state.raw` exceeds the internal 64 MiB response cap, `state.err` is set to the
overflow code and the exchange ends. `pump` advances the stream's STATE in place
and returns `Nothing`.

The drive loop has no deadline of its own: `pump` and `http::ready` return at
once, and a peer that accepts the request and never answers leaves `http::done`
`FALSE` for as long as the loop keeps asking. The caller owns that deadline.
Read a clock such as `datetime::monotonicNanos` in the loop and stop when it
passes, as the example does. Only the blocking `http::read`/`http::write` bound
the wait themselves.

A transport failure during the read is recorded into `stream`'s STATE for
`http::finish` to raise later; `pump` itself raises only what its internal
readiness probe (the same one `http::ready` makes) raises: `ErrInvalidArgument`
for a bad argument, `ErrNetworkFailed` for a socket-level failure,
`ErrResourceClosed`/`ErrResourceMoved` for a moved or already-closed resource,
`ErrTimeout` for an expired deadline, and `ErrTlsFailed` for an HTTPS record
failure, plus `ErrOutOfMemory` while growing the accumulated bytes."#;

const EX: &str = r#"Fetch from a server the program starts itself, and give up after five seconds:

```
IMPORT datetime
IMPORT http
IMPORT net
IMPORT tcp
IMPORT io

FUNC hello(req AS http::Request) AS http::Response
  RETURN http::ok("hello from a local server")
END FUNC

FUNC main AS Integer
  RES server AS tcp::Listener = http::server(0, "127.0.0.1")
  LET url = net::toUrl("http://127.0.0.1:" & toString(tcp::localAddress(server).port) & "/")
  RES s AS http::Stream STATE http::PendingState = http::startRead(url)
  ' startRead has already sent the request, so the server can answer it now.
  http::handleRequest(server, [http::route("/", hello)])
  LET deadline = datetime::monotonicNanos() + 5000000000
  WHILE http::done(s) = FALSE
    IF datetime::monotonicNanos() > deadline THEN
      io::print("no reply within 5 seconds")
      RETURN 1
    END IF
    IF http::ready(s) THEN
      http::pump(s)
    END IF
  END WHILE
  io::print(toString(len(s.state.raw)) & " bytes accumulated")
  RETURN 0
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"' One non-blocking read of available bytes (gated on readiness so it never
' blocks), appended to `s.state.raw`. The MATCH only CALLS a top-level read helper
' and assigns into the pre-declared `r` — no `<call> TRAP` binding inside the CASE
' (Correction D3). A 0-byte read sets `closed`; a transport failure sets `err`.
FUNC __http_pump(s AS Stream STATE PendingState) AS Nothing
  IF __http_ready(s) = FALSE THEN
    RETURN
  END IF
  MUT r AS __http_PumpRead = __http_PumpRead[[], FALSE, 0]
  MATCH s
    CASE tcp::Socket(p)
      r = __http_readNet(p, 65536)
    CASE tls::Socket(t)
      r = __http_readTls(t, 65536)
  END MATCH
  IF r.closed THEN
    s.state.closed = TRUE
  END IF
  IF r.err <> 0 THEN
    s.state.err = r.err
  END IF
  IF len(r.bytes) > 0 THEN
    s.state.raw = collections::append(s.state.raw, r.bytes)
  END IF
  IF len(s.state.raw) > __HTTP_MAX_RESPONSE THEN
    s.state.err = 77050010
  END IF
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "pump",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Stream STATE PendingState"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![super::req("stream", "The bound stream from `http::startRead`. `pump` updates the stream in place. The stream stays open; it is closed when its binding leaves scope.", &[], ParameterType::named("Stream"))],
            return_type: ParameterType::Nothing,
            errors: vec!["ErrInvalidArgument", "ErrNetworkFailed", "ErrOutOfMemory", "ErrResourceClosed", "ErrResourceMoved", "ErrTimeout", "ErrTlsFailed"],
            body: Body::mfb(BODY, "__http_pump"),
        }],
    });
}
