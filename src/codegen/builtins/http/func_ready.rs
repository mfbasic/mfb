//! `http::ready` — descriptor entry (source-backed, body `__http_ready`).

use crate::codegen::registry::{Body, Implementation, RegistryFunction, RegistryPackage};
use crate::types::ParameterType;

const INTRO: &str = r#"Report whether an HTTP stream has data available to read without blocking."#;

const DESC: &str = r#"`ready` returns `TRUE` when a non-blocking read of `stream` would return bytes or
observe end-of-stream right now, and `FALSE` when it would have to wait. It is a
pure readiness probe with a zero timeout — it never blocks and never reads
bytes — layered on the scalar `tcp::poll`/`tls::poll` of the active transport
variant. Use it to gate `http::pump` so a cooperative drive loop only reads when
progress is possible and otherwise does the caller's own work.

`ready` does not itself advance the exchange or change `stream`'s STATE; it only
reports readiness. A closed peer reads as ready (the terminating zero-byte read is
available), so a loop gated on `ready` still reaches `http::done`.

`ready` raises whatever the underlying readiness poll raises: a bad argument
raises `ErrInvalidArgument`; a socket-level failure raises `ErrNetworkFailed`; a
moved or already-closed resource raises `ErrResourceClosed`/`ErrResourceMoved`; a
deadline expiring raises `ErrTimeout`; and an HTTPS record failure raises
`ErrTlsFailed`. `ErrOutOfMemory` means the program ran out of memory."#;

const EX: &str = r#"Drive a request to a server the program starts itself, polling `ready` before
each `pump`, and give up after five seconds:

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
  io::print("reply complete")
  RETURN 0
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"' `TRUE` iff a non-blocking read would return bytes or EOF now.
FUNC __http_ready(s AS Stream STATE PendingState) AS Boolean
  MATCH s
    CASE tcp::Socket(p)
      RETURN tcp::poll(p, 0)
    CASE tls::Socket(t)
      RETURN tls::poll(t, 0)
  END MATCH
  RETURN FALSE
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "ready",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Stream STATE PendingState"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![super::req("stream", "The bound stream from `http::startRead`. `ready` only reads its state. The stream stays open; it is closed when its binding leaves scope.", &[], ParameterType::named("Stream"))],
            return_type: ParameterType::Boolean,
            errors: vec!["ErrInvalidArgument", "ErrNetworkFailed", "ErrOutOfMemory", "ErrResourceClosed", "ErrResourceMoved", "ErrTimeout", "ErrTlsFailed"],
            body: Body::mfb(BODY, "__http_ready"),
        }],
    });
}
