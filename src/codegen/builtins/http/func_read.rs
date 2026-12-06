//! `http::read` — descriptor entry + the `__http_read` MFBASIC source body
//! (`Body::mfb`).

use crate::codegen::registry::{Body, Implementation, RegistryFunction, RegistryPackage};
use crate::types::ParameterType;

const INTRO: &str = r#"Perform one blocking, body-less HTTP/1.1 request and return the response."#;

const DESC: &str = r#"`read` performs exactly one blocking HTTP/1.1 request that carries **no body**
and returns the reply as a `http::Response` value. It opens a fresh connection
to `url.host` on `url.port` — plaintext through the `tcp` package for an `http://`
URL, TLS through the `tls` package for an `https://` URL — writes the request,
reads the response to end of stream, closes the connection, and returns. The
connection is never reused; every call sends `Connection: close`.

The `method` argument defaults to `GET` and may be any body-less verb (`HEAD`,
`DELETE`, `OPTIONS`, and so on). It is uppercased before it is sent, so `"get"`
and `"GET"` are equivalent. It must be non-empty and, like a header, may not
contain a space or a control byte (any byte below `0x20`, such as CR or LF) —
the method is the first token on the wire, so one with `\r\n` in it would
inject extra headers or a second request line; such a method raises
`ErrInvalidArgument`.

The optional `headers` map contributes request headers. A caller entry whose name
matches one of the automatic headers — `Host`, `User-Agent`, or `Accept` — replaces
that default (the match is case-insensitive); any other entry is appended verbatim.
The framing headers `Connection` and `Content-Length` are reserved: `Connection`
is always `close` and cannot be overridden, and no body means no `Content-Length`
is sent. Every header name and value, along with the request target and `Host`
derived from the URL, is rejected if it contains a control byte (any byte below
`0x20`, such as CR or LF), so a caller cannot smuggle extra headers or a second
request line.

The request target is `url.path` (an empty path is normalized to `/`) followed by
`?` and `url.query` when a query is present; the URL fragment is never sent. A
space, DEL (0x7F), or any non-ASCII byte in the path/query is percent-encoded
first (matching Node's `new URL(...).pathname + search`), so the target is
always a single token — without this a path like `/x HTTP/1.0` would land on
the wire as a second, attacker-chosen token on the request line itself,
separate from the control-byte rejection above. An escape already
present (`%` plus two hex digits) is kept as-is, never double-encoded; every
other byte, including `/ ? = & ; : @ , + $ ! * ' ( ) #`, is unchanged.

The returned `http::Response` exposes `status` (Integer), `reason` (String, `""` when
omitted), `httpVersion` (String, e.g. `"1.1"`), `headers` (a `Map OF String TO
String`), `body` (a `List OF Byte`), and `ok` (Boolean, `TRUE` only when `status`
is in `200..299`). Header field names in `headers` are lowercased and duplicates
collapse last-wins, so read a header with the ordinary collections accessors, e.g.
`collections::getOr(resp.headers, "content-type", "")`. A header value whose
bytes are not valid UTF-8 (a Latin-1 `é` sent as the single byte `0xE9`, say) is
read as Latin-1, one character per byte, so `caf` plus `0xE9` reads as `café`;
the rest of the response is unaffected. Redirects are **not**
followed: a 3xx reply is returned as-is, with `ok` `FALSE` and its target in
`resp.headers` under `"location"`. A `chunked` transfer-encoded body is de-chunked
before it is placed in `body`. A reply to `HEAD`, and a `204` or `304` reply,
has no body: `read` returns as soon as its head arrives and `body` is empty, even
when the head carries the `Content-Length` a `GET` would have had. An interim
`1xx` reply the server sends first, such as `100 Continue` or `103 Early Hints`,
is skipped: `read` returns the final response that follows it, with only that
response's headers. A `101 Switching Protocols` reply is returned as-is, with an
empty `body`.

The client applies a 30-second connect deadline and a 30-second per-read
deadline on both transports, so a stalled or black-holed peer fails cleanly rather than
wedging the calling thread; the 64 MiB response cap bounds memory for a peer that
streams without end.

`read` raises whatever the underlying connect/write/read calls raise: an
unresolvable host raises `ErrAddressNotFound`; a peer that resets or closes the
connection before the response is complete — a body shorter than its
`Content-Length`, a `chunked` body without its last chunk, a header block with
no blank line after it — raises `ErrConnectionClosed`, so a cut-off download is
never returned as a short body; a bad argument (such as a header or URL
with a control byte) raises `ErrInvalidArgument`; a malformed response — including a status line whose version is
not `HTTP/` and two single digits, or whose status is not three digits from `100` to
`599` — raises
`ErrInvalidFormat`; a socket-level failure raises `ErrNetworkFailed`; exceeding
the 64 MiB response cap raises `ErrOverflow`; a moved or already-closed resource
raises `ErrResourceClosed`/`ErrResourceMoved`; a deadline expiring raises
`ErrTimeout`; and an HTTPS handshake/record failure raises `ErrTlsFailed`.
Parsing the response's status line or headers can also raise
`ErrIndexOutOfRange`/`ErrNotFound`. `ErrOutOfMemory` means the program ran
out of memory."#;

const EX: &str = r#"A plain GET to a server the program starts itself, reading the status line:

```
IMPORT http
IMPORT net
IMPORT tcp
IMPORT thread
IMPORT io

FUNC hello(req AS http::Request) AS http::Response
  RETURN http::ok("hello")
END FUNC

' The server this example talks to, on a port the OS picks. It runs on its own
' thread because the blocking call waits for the reply. It sends its port back,
' then answers one request.
ISOLATED FUNC serveOne(w AS ThreadWorker OF Integer TO Boolean, pattern AS String) AS Boolean
  RES server AS tcp::Listener = http::server(0, "127.0.0.1")
  thread::send(w, tcp::localAddress(server).port)
  http::handleRequest(server, [http::route(pattern, hello)])
  RETURN TRUE
END FUNC

FUNC main AS Integer
  RES t AS Thread OF Integer TO Boolean = thread::start(serveOne, "/")
  LET port AS Integer = thread::receive(t)
  LET r = http::read(net::toUrl("http://127.0.0.1:" & toString(port) & "/"))
  io::print(toString(r.status) & " " & r.reason)
  RETURN 0
END FUNC
```

A DELETE with an Authorization header, then a header lookup:

```
IMPORT collections
IMPORT http
IMPORT net
IMPORT tcp
IMPORT thread
IMPORT io

FUNC remove(req AS http::Request) AS http::Response
  LET who = collections::getOr(req.headers, "authorization", "nobody")
  RETURN http::ok(req.method & " item " & collections::getOr(req.params, "id", "?") & " by " & who)
END FUNC

' The server this example talks to, on a port the OS picks. It runs on its own
' thread because the blocking call waits for the reply. It sends its port back,
' then answers one request.
ISOLATED FUNC serveOne(w AS ThreadWorker OF Integer TO Boolean, pattern AS String) AS Boolean
  RES server AS tcp::Listener = http::server(0, "127.0.0.1")
  thread::send(w, tcp::localAddress(server).port)
  http::handleRequest(server, [http::route(pattern, remove)])
  RETURN TRUE
END FUNC

FUNC main AS Integer
  RES t AS Thread OF Integer TO Boolean = thread::start(serveOne, "/item/:id")
  LET port AS Integer = thread::receive(t)
  LET h = Map OF String TO String { "Authorization" := "Bearer xyz" }
  LET r = http::read(net::toUrl("http://127.0.0.1:" & toString(port) & "/item/1"), h, "DELETE")
  io::print(collections::getOr(r.headers, "content-type", ""))
  io::print(toString(r.body))
  RETURN 0
END FUNC
```"#;

#[rustfmt::skip]
const BODY: &str =
r#"' plan-76-D: the blocking client is now a thin driver over the non-blocking core.
' It produces the SAME `http::Response` as the pre-plan-76-D `__http_exchange` path —
' identical request (`__http_buildRequest`), identical accumulated bytes, identical
' parse (`__http_parseResponse`) — only the read loop's shape differs (readiness-
' gated `pump` vs a direct `tcp::read` loop). `__http_waitReadable` preserves the
' read deadline; the socket closes itself exactly once when `s` goes out of scope.
FUNC __http_read(url AS net::Url, headers AS Map OF String TO String, method AS String) AS Response
  RES s AS Stream STATE PendingState = __http_startExchange(url, "", FALSE, headers, method)
  WHILE __http_done(s) = FALSE
    __http_waitReadable(s)
    __http_pump(s)
  END WHILE
  RETURN __http_finish(s)
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "read",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("Url, Map OF String TO String, String"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![
                super::req("url", "The target URL. `url.scheme` selects transport (`https` → TLS on default port 443, otherwise plaintext on default port 80); `url.host`, `url.port`, `url.path`, and `url.query` form the connection and request target.", &[], ParameterType::named(crate::codegen::builtins::net::URL_TYPE_ID)),
                super::fill("headers", "Optional request headers. The automatic headers are `Host` (from the URL), `User-Agent: mfb-http/1`, and `Accept: */*`; a caller entry with one of those names (case-insensitive) replaces it, and others are appended. No name or value may contain a control byte. Defaults to an empty map.", super::header_map(), "{}"),
                super::fill("method", "Optional request method; uppercased before sending. Must be non-empty and contain no space or control byte. Defaults to `GET`.", ParameterType::String, "GET"),
            ],
            return_type: ParameterType::named(super::RESPONSE_TYPE),
            errors: vec!["ErrAddressInvalid", "ErrAddressNotFound", "ErrConnectionClosed", "ErrIndexOutOfRange", "ErrInvalidArgument", "ErrInvalidFormat", "ErrNetworkFailed", "ErrNotFound", "ErrOutOfMemory", "ErrOverflow", "ErrResourceClosed", "ErrResourceMoved", "ErrTimeout", "ErrTlsFailed"],
            body: Body::mfb(BODY, "__http_read"),
        }],
    });
}
