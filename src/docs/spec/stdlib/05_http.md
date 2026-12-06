# HTTP Client

An HTTP/1.1 client implemented entirely as injected MFBASIC source plus two thin
transport branches. It offers both a blocking form (`read`/`write`) and a
non-blocking, cooperatively-drivable form (`startRead`/`ready`/`pump`/`done`/
`finish`) over a `Stream` resource union — the blocking calls are thin wrappers
over the same non-blocking core. There is no connection pool: each request opens a
connection, sends one request with `Connection: close`, reads until end-of-stream,
parses, and returns; the socket is a scoped resource. All protocol work is string
manipulation; only the transport branches reach native code (`tcp::` for
cleartext, `tls::` for TLS).

`IMPORT http` does not leak `tcp`/`tls`/`net`/`strings`/`collections` into the
importing program — the package's own imports are file-scoped.

## Response Record

A request yields a plain, copyable value record. There is no separate header
type: `headers` is a standard `Map`.

```text
TYPE Response
  status      AS Integer   ; numeric status code, e.g. 200, 404
  reason      AS String    ; reason phrase, "" when omitted from the status line
  httpVersion AS String    ; "1.0" / "1.1" — the token after "HTTP/"
  headers     AS Map OF String TO String   ; lowercased field name -> value
  body        AS List OF Byte ; body bytes (de-chunked, never the raw frames)
  ok          AS Boolean   ; TRUE iff 200 <= status <= 299
END TYPE
```

`ok` is computed once at parse time from the status code; it is `status >= 200
AND status <= 299`. It does not consider the body or any header.

`body` is `List OF Byte` so binary payloads survive intact; decode it to text
with `toString(resp.body)`. The **same** `Response` record is shared by the
server (see the Server section): the response constructors (`http::ok`,
`http::status`, `http::json`, `http::responseDefault`) build it, and
`http::bytes` / `strings::toBytes` encode a `String` into the body type.

[[src/codegen/builtins/http/mod.rs:Response]]

## Header Model

Response field names are case-insensitive on the wire, so the parser normalizes
them: each header line is split at the first `:`, the name is trimmed and
lowercased, and the value is trimmed. A program therefore reads a header with
the ordinary collection accessors against a lowercased key:

```text
collections::getOr(resp.headers, "content-type", "")
```

Duplicate field names **collapse last-wins**: the parser writes each field into
the map with `collections::set`, so a later occurrence overwrites an earlier one.
There is no comma-joining of duplicate values.

[[src/codegen/builtins/http/helper_parse_response.rs:__http_parseResponse]]

## Request Construction

The request line is always `METHOD target HTTP/1.1`, and `target` is always a
single whitespace-free token. The method is validated and normalized: empty or
whitespace-containing methods fail (`77050002`); otherwise it is uppercased.
The request target is the URL path (defaulting to `/` when empty) with
`?query` appended when the URL carries a query, with space, DEL (0x7F), and
every non-ASCII byte in that path/query percent-encoded (matching Node's
`new URL(...).pathname + search`) — otherwise a path or query byte like that
would land on the wire as a second, attacker-controlled token on the request
line (bug-981: `http://h/x HTTP/1.0` used to send `GET /x HTTP/1.0 HTTP/1.1`,
an injected request-line token). Every other byte, including the structural
delimiters (`/ ? = & ; : @ , + $ ! * ' ( ) #`), is left alone, and an escape
already present (`%` + two hex digits) is kept verbatim rather than
double-encoded. Control bytes (below 0x20) are rejected outright, as for any
header (`77050002`).

[[src/codegen/builtins/http/helper_normalize_method.rs:__http_normalizeMethod]] [[src/codegen/builtins/http/helper_request_target.rs:__http_requestTarget]] [[src/codegen/builtins/http/helper_percent_encode_target.rs:__http_percentEncodeTarget]]

Four headers are emitted automatically, each overridable by a caller header of
the same name (matched case-insensitively):

| Header           | Default                                    | Overridable | Notes |
|------------------|--------------------------------------------|-------------|-------|
| `Host`           | `url.host`, or `host:port` for a non-default port; a host containing `:` is bracketed (`[::1]:8080`), `toString(Url)`'s rule | yes  | default port is 443 for `https`, else 80 [[src/codegen/builtins/http/helper_host_header.rs:__http_hostHeader]] |
| `User-Agent`     | `mfb-http/1`                               | yes         | |
| `Accept`         | `*/*`                                      | yes         | |
| `Connection`     | `close`                                    | no (forced) | always single-shot |
| `Content-Length` | byte length of the body                    | no (forced) | only when a body is sent |

A caller-supplied header is treated as "extra" and appended verbatim only when
its lowercased name is none of `host`, `user-agent`, `accept`, `connection`,
`content-length`. The first three are folded into the automatic overrides above;
`connection` and `content-length` are reserved framing headers that the caller
cannot override.

The body, when present, follows the blank `CRLF` line; `Content-Length` is the
body's **byte** length (`strings::byteLen`), not its grapheme count.

[[src/codegen/builtins/http/helper_build_request.rs:__http_buildRequest]] [[src/codegen/builtins/http/helper_is_extra_header.rs:__http_isExtraHeader]] [[src/codegen/builtins/http/helper_header_value.rs:__http_headerValue]]

### Line terminators

`CRLF` is the two-character `"\r\n"` string literal — the lexer decodes the `\r`
and `\n` escapes — and all framing (status line, header lines, the blank
separator) uses it.

[[src/codegen/builtins/http/helper_build_request.rs:__http_buildRequest]]

## Response Parsing

A response is parsed only once it is complete (RFC 9112 §8). The client has one
completion predicate, `frameComplete(stream, closed)` over `STATE.raw` and `STATE.method`: the final head must be
terminated by `CRLF CRLF`, and then the response is complete when it is
bodyless, when a `chunked` body has reached its last chunk, when a
`Content-Length: N` body has `N` bytes, or — for a close-delimited body, which
has no frame of its own — when the peer has closed the stream. `done` asks it to
end the drive early; `finish` asks it again when the stream has ended. A `chunked`
body is walked once, not once per call: `STATE.scanAt` holds the chunk boundary the
last call reached, the next call resumes there (the server's `FrameState.cursor`),
and a `scanAt` outside the body restarts at its first chunk. A stream
the peer ended (FIN, or a reset (RST), which the drive records as a close) while
the predicate still says incomplete — a body short of its `Content-Length`, a
`chunked` body before its last chunk, a head with no blank line, or no byte at
all — fails with `ErrConnectionClosed` (`77070004`), so `finish`, `read`, and
`write` all raise it; a truncated response is never returned as a short
success.

[[src/codegen/builtins/http/helper_frame_complete.rs:__http_frameComplete]] [[src/codegen/builtins/http/func_finish.rs:__http_finish]]

### Interim responses

A server may send any number of `1xx` interim responses before the final one
(RFC 9110 §15.2). Both `frameComplete` and the parse start from the same walk,
`finalHeadStart(raw)`: while the head at the current offset is terminated by
`CRLF CRLF` and its status is in `100..199` and is not `101`, the walk moves past
that `CRLF CRLF` (an interim response has no body, RFC 9112 §6.3 rule 1). It stops
at the first head that is not interim, or at a head whose `CRLF CRLF` has not
arrived, so an interim head alone is never a complete response, and the interim
heads' status, reason and header fields never reach the `Response`. The status is
read by `statusOfHead`, which never raises; an unparseable status line ends the
walk, and the parse then reports it (`77050003`). `101 Switching Protocols` is
final: HTTP/1.1 ends on the connection after it, so it is returned as the response
with an empty body and nothing after its head is read as HTTP.

[[src/codegen/builtins/http/helper_final_head_start.rs:__http_finalHeadStart]] [[src/codegen/builtins/http/helper_status_of_head.rs:__http_statusOfHead]] [[src/codegen/builtins/http/helper_parse_response.rs:__http_parseResponse]]

The bytes from the final head on are split at its `CRLF CRLF` into a head section
and a body section.

```text
raw            = *interim-response  head-section  CRLF CRLF  body-section
interim-response = head-section  CRLF CRLF   ; status 100..199 except 101
head-section   = status-line  *( CRLF header-line )
status-line    = http-version SP status [ SP reason ]
http-version   = "HTTP/" DIGIT "." DIGIT
status         = 3DIGIT                       ; 100..599
header-line    = field-name ":" field-value
```

The head section is bytes until it is decoded, and it is decoded line by line
(each `CRLF`-separated line on its own): a line that is valid UTF-8 decodes as
UTF-8, and any other line decodes as ISO-8859-1, each byte `0x00..0xFF` becoming
the scalar `U+0000..U+00FF`. So a field value carrying RFC 9110 §5.5 `obs-text`
(`0x80..0xFF`, e.g. Latin-1 `caf\xE9`) changes only its own line: the value is
`café` (U+00E9), losslessly, and the status line and every other field parse as
they would without it. The head end is found on bytes (`CRLF CRLF`), never on the
decoded text, so such a head is framed by its `Content-Length` like any other.
The same decode feeds `frameComplete`, the interim walk, and the parse.

[[src/codegen/builtins/http/helper_head_text.rs:__http_headText]] [[src/codegen/builtins/http/helper_line_text.rs:__http_lineText]]

Status-line parsing (RFC 9112 §4): the first line of the head is read by one
grammar, `__http_statusLineStatus`, which returns the status or `-1` and never
raises. The token before the first space must be `HTTP/` followed by two single
ASCII digits separated by a dot (`__http_isHttpVersion`; the rest after `HTTP/`
becomes `httpVersion`); the text after the first space is split at its first
space into the status and the reason phrase (`""` when there is no second
space). The status is exactly three ASCII digits in `100..599`, so `99999`, `0`,
`20`, `0200`, `099`, `600`, a signed or padded number and a doubled separator
space are all refused; the reason phrase holds no control byte other than HTAB
(a bare CR, LF or NUL in the status line of a head that does end is refused).
`__http_parseStatusLine` raises `ErrInvalidFormat` (`77050003`) when the line
is not a status line; `__http_statusOfHead`, the frame walk's status read,
asks the same grammar, so a malformed `1xx` head is never skipped as interim
and then missed by the parse. A response framed with bare LF has no `CRLF CRLF`:
its head never ends, so a peer that closes there raises `ErrConnectionClosed`
(a header block with no blank line, bug-1660), not a status line holding the
whole message as its reason phrase.

[[src/codegen/builtins/http/helper_status_line_status.rs:__http_statusLineStatus]] [[src/codegen/builtins/http/helper_is_http_version.rs:__http_isHttpVersion]] [[src/codegen/builtins/http/helper_parse_status_line.rs:__http_parseStatusLine]] [[src/codegen/builtins/http/helper_dec_to_int.rs:__http_decToInt]]

## Body Decoding

```text
body =
  ""                              if bodyless(status, method)
  dechunk(body-section)           if Transfer-Encoding contains "chunked"
  body-section[0 .. Content-Length)  if Content-Length is present and parses
  body-section                    otherwise (close-delimited: read to EOF)
```

```text
bodyless(status, method) = method = "HEAD"  OR  100 <= status <= 199
                           OR  status = 204  OR  status = 304
```

The interim walk has already consumed every `1xx` but `101`, so the only `1xx` a
final response can carry here is `101`. A bodyless response (RFC 9112 §6.3 rules
1-2) has no body whatever its framing headers say: a server answering `HEAD` sends the `Content-Length` the matching
`GET` would have, and a `204`/`304` may carry framing headers too. `method` is
the request's normalized verb, recorded in `PendingState.method` when the request
is sent. The one predicate decides both halves: `frameComplete` reports a bodyless
response complete at the end of its head (so the read never waits for a body or
for the peer's close), and the decode returns an empty body regardless of what was
read after the head. The `transfer-encoding` header (already lowercased) is matched
case-insensitively for the substring `chunked`.

[[src/codegen/builtins/http/helper_bodyless_response.rs:__http_bodylessResponse]] [[src/codegen/builtins/http/helper_frame_complete.rs:__http_frameComplete]]

A response with neither `Transfer-Encoding: chunked` nor `Content-Length` is
**close-delimited** (RFC 9112 §6.3 rule 8): there is no frame to detect, so the
read loop (`done`/`frameComplete`) keeps going until the peer closes the
connection, and the whole accumulated `body-section` is the body. A
`Content-Length: N` response reaches the decode only with at least `N` body
bytes (a shorter one failed the completion check above) and is truncated to
exactly the first `N` bytes of `body-section`: bytes beyond it — for instance if
a pipelined reply or trailing junk shares the same read as the head — are
discarded, never appended to `body`.

[[src/codegen/builtins/http/helper_decode_body.rs:__http_decodeBody]]

### Chunked transfer decoding

A `chunked` body is de-chunked into the plain bytes. Each chunk is a hex size
line, optionally with a `;`-delimited chunk extension that is ignored, followed
by `CRLF`, that many data bytes, and a trailing `CRLF`. A zero-size chunk
terminates the body; trailers after it are discarded. Malformed framing
(missing terminator, bad hex, or data running past the buffer) fails with
`77050003`. A `chunked` body whose stream ended before its last chunk is an
incomplete response, not a malformed one: `finish` raises `ErrConnectionClosed`
before the de-chunker sees it (Response Parsing above).

```text
chunked-body = *chunk  last-chunk
chunk        = HEX [ ";" ext ] CRLF  data  CRLF
last-chunk   = "0" CRLF
```

[[src/codegen/builtins/http/helper_dechunk_bytes.rs:__http_dechunkBytes]] [[src/codegen/builtins/http/helper_hex_to_int.rs:__http_hexToInt]]

## Response Size Cap

The accumulated raw response is bounded. `__HTTP_MAX_RESPONSE` is **67108864**
bytes (64 MiB). The cap is checked on the running byte length of the raw stream
after each read; exceeding it fails with `77050010` ("response too large").
The limit applies to the raw, pre-decode stream, so a chunked body's framing
counts against it.

[[src/codegen/builtins/http/helper_limits.rs:__HTTP_MAX_RESPONSE]]

## Transport Selection

The scheme decides the transport. There is no protocol negotiation, redirect
following, or fallback between the two:

```text
exchange(url, request) =
  TLS  branch   if url.scheme = "https"
  TCP  branch   otherwise
```

Both branches connect and write identically aside from the native calls:

- TCP: `tcp::connect(host, port, 30_000)`, then `tcp::write` (String overload).
- TLS: `tls::connect(host, port, 30_000, host)` — 30 s connect deadline, SNI
  server-name = host — then `tls::write`.

The transport is carried as a `Stream` resource union over `tcp::Socket` /
`tls::Socket`; the reader `MATCH`es the active variant and reads 64 KiB at a
time (`tcp::read` / `tls::read`). A read that returns `[]` marks the stream closed
(end of stream). A read that fails with `errorCode::ErrConnectionClosed` is
recovered as a close; any other transport error is captured in the stream's STATE.
The size cap is enforced as bytes accumulate. The socket is a scoped resource
(`RES`), closed once when the `Stream` leaves scope.

[[src/codegen/builtins/http/helper_start_exchange.rs:__http_startExchange]] [[src/codegen/builtins/http/helper_read_net.rs:__http_readNet]] [[src/codegen/builtins/http/helper_read_tls.rs:__http_readTls]]

## Non-Blocking Client

The client is a non-blocking core with a thin blocking veneer. The core is a
`Stream` resource union (`tcp::Socket | tls::Socket`) carrying a `PendingState`
as plan-74 union STATE; five entry points drive an exchange without blocking the
calling thread:

```text
startRead(url, headers, method) -> RES Stream STATE PendingState
  connect per url.scheme, write the whole request,
  STATE = {sentAll:TRUE, closed:FALSE, err:0, method:normalize(method), scanAt:0, raw:[]}
ready(stream)  -> Boolean   ' non-blocking poll(0): would a read return bytes/EOF now?
pump(stream)               ' one readiness-gated 64 KiB read; grows STATE.raw; sets closed/err
done(stream)   -> Boolean   ' STATE.err<>0  OR  STATE.closed  OR  frameComplete(stream, FALSE); advances STATE.scanAt
finish(stream) -> Response   ' FAIL on STATE.err; FAIL ErrConnectionClosed if STATE.closed AND NOT
                             ' frameComplete(stream, TRUE); else parseResponse(STATE.raw, STATE.method)
```

`finish` re-raises `STATE.err` only when it is a code a drive records — `tcp::read`/
`tls::read`'s failures other than `ErrConnectionClosed` (which a read turns into
`closed`), the readiness wait's `ErrTimeout`, and `pump`'s `ErrOverflow` past the
64 MiB cap. `PendingState` is an ordinary record the program can write, so any other
non-zero `STATE.err` is not a transport failure and `finish` raises
`ErrInvalidArgument` for it rather than a code outside its Errors table.
[[src/codegen/builtins/http/func_finish.rs:__http_finish]]

A program binds the stream, loops `IF ready(s) THEN pump(s)` until `done(s)` —
interleaving its own work between pumps — then calls `finish(s)`. Because plan-80
relocated the union STATE slot to a record offset free in every transport layout,
the STATE works over the `tls::Socket` variant as well as `tcp::Socket`.

## Request Flow

`read`/`write` are thin blocking wrappers over the same core: they `startExchange`,
then loop a blocking readiness wait (`tcp::poll`/`tls::poll` with the 30 s read
deadline — a stalled peer sets `ErrTimeout`) plus `pump` until `done`, then
`finish`.

```text
read(url, headers, method):
  s = startExchange(url, "", hasBody=FALSE, headers, method)
  WHILE done(s)=FALSE: waitReadable(s); pump(s)
  return finish(s)

write(url, body, headers, method):
  s = startExchange(url, body, hasBody=TRUE, headers, method)
  WHILE done(s)=FALSE: waitReadable(s); pump(s)
  return finish(s)
```

`read` sends no body and no `Content-Length`; `write` always sends both. Both
produce the same `Response` a direct read loop would, byte for byte. Neither entry
point follows redirects or retries.

[[src/codegen/builtins/http/func_read.rs:__http_read]] [[src/codegen/builtins/http/func_write.rs:__http_write]] [[src/codegen/builtins/http/helper_wait_readable.rs:__http_waitReadable]]

## Server

The `http` package also provides a single-threaded, blocking, user-driven HTTP
server — the server-side sibling of the client, in the same package, over the
same `tcp`/`tls` transport, adding no native intrinsics.

### Lifecycle

A program binds a listener and drives its own accept loop:

| Function | Signature |
| --- | --- |
| `http::server` | `server(port AS Integer, host AS String = "0.0.0.0", backlog AS Integer = 128) AS tcp::Listener` |
| `http::serverSSL` | `serverSSL(port AS Integer, certPath AS String, keyPath AS String, host AS String = "0.0.0.0", backlog AS Integer = 128) AS tls::Listener` |
| `http::handleRequest` | `handleRequest(listener AS tcp::Listener, routes AS List OF Route) AS Nothing` — also overloaded for `tls::Listener` |

`http::server` returns the `tcp::Listener` directly (no wrapper resource);
`http::serverSSL` returns a `tls::Listener` owning the bound socket and the
loaded PEM certificate + key, and works on Linux, macOS and Windows. It is
`tls::listen` with its arguments reordered, so it accepts exactly the server keys
`tls::listen` does and raises `ErrUnsupported` for any other key type; see
`./mfb spec stdlib transports` (TLS specifics), which also states the Windows
logged-in-profile requirement.
`http::handleRequest` is overloaded by listener type — both feed one shared
parse/match/dispatch/emit core — and accepts one connection per call. Once a
connection is accepted, it is crash-proof: a failing handler becomes a `500`
(as does a handler response whose reason phrase or a header name/value
carries a control byte — it is never serialized, so a reflected `\r\n` cannot
split the response — and one whose status lies outside `200..599`: outside
`100..599` it can head no valid status line, and a `1xx` is an interim response
(RFC 9110 §15.2), never a request's final response), no matching route a `404`, a malformed request a `400`,
an oversize request (64 MiB cap) a `413`, an over-cap head a `431`, a slow or
idle client a `408`, and a peer I/O error drops the one connection without
failing the loop. Every step after the accept is trapped: a malformed request
can cost its own connection, never the process.

The accept itself is not covered by that: over TLS, accepting a connection
runs the server-side handshake, and a peer that sends non-handshake bytes
(plaintext, a port scanner, a stray `curl http://` against an HTTPS port)
fails it. `handleRequest` raises `ErrTlsFailed` for that rather than
swallowing it — it still costs only the one connection, and the listener
stays open for the next call — but the caller's loop must `TRAP` it to keep
running; the plaintext listener never raises here because `tcp::accept` does
no peer I/O.

Once a client is connected the read is bounded: a connection silent for 10 s
between reads, or whose request is still incomplete 60 s after its first byte,
is answered `408 Request Timeout` and closed. The request head may not exceed
64 KiB, 100 header fields, or an 8 KiB line (`431 Request Header Fields Too
Large`, answered as soon as the excess is seen, without waiting for the rest of
the head); the whole request may not exceed 64 MiB (`413`). The frame is
scanned incrementally, so a large request is examined once, not once per read;
the scan walks the head's lines as they arrive, so the line and field caps,
like the head cap, never wait for the terminator. A request line is no header
field and is bound only by the head cap.
[[src/codegen/builtins/http/helper_frame_advance.rs:__http_frameAdvance]]

`Expect: 100-continue` (RFC 9110 §10.1.1) is the one interim response the server
writes, and a handler never sees it: when the head is complete, passed the caps
and the strict header parse, carries `expect` equal to `100-continue` (compared
case-insensitively, from the same header map that frames the request) and the
body is not yet complete, the read loop writes `HTTP/1.1 100 Continue\r\n\r\n`
once and keeps reading. A body that arrived with its head, a request with no
body, or one over a cap (answered `413`/`431` first) gets no `100`; a failed
`100` write ends nothing (the next read sees the peer's state); the 10 s idle and
60 s whole-request deadlines are not reset by it. Plain and TLS loops alike. The
final response and `req.headers` (which keeps `expect`) are unchanged.
[[src/codegen/builtins/http/helper_read_request_net.rs:__http_readRequestNet]] [[src/codegen/builtins/http/helper_read_request_tls.rs:__http_readRequestTls]]

```text
RES s AS tcp::Listener = http::server(8080)
DO
  http::handleRequest(s, routes)
LOOP UNTIL FALSE
```

Over TLS the same loop must trap the accept itself:

```text
RES s AS tls::Listener = http::serverSSL(8443, "cert.pem", "key.pem")
DO
  http::handleRequest(s, routes) TRAP(e)
    RECOVER   ' log e and keep serving; a failed handshake costs only this connection
  END TRAP
LOOP UNTIL FALSE
```

### Value records

```text
TYPE Request
  method  AS String                        ; uppercased verb
  path    AS String                        ; query stripped, percent-decoded
  rawPath AS String                        ; request-target as received
  headers AS Map OF String TO String       ; field names lowercased; last-wins
  query   AS Map OF String TO String       ; from "?a=1&b=2"; decoded; last-wins
  params  AS Map OF String TO String       ; route captures (:id / :x? / *)
  parts   AS Map OF String TO RequestPart  ; multipart/form-data parts
  body    AS List OF Byte                  ; raw request body bytes
END TYPE

TYPE RequestPart
  filename    AS String        ; "" for a plain field
  contentType AS String        ; "" if absent
  body        AS List OF Byte
END TYPE

TYPE Route
  pattern AS String
  handler AS FUNC(Request) AS Response
END TYPE
```

`Request` fields are public maps read with the ordinary `collections::*`
accessors — there are no `http`-specific request accessors. A path param is
`collections::get(req.params, "id")`; a query value is
`collections::getOr(req.query, "q", "")`; a header is
`collections::getOr(req.headers, "content-type", "")` (keys are lowercased on
parse).

### Routing

Routes are held in an ordered `List OF Route` and tried in list order by
`handleRequest` — **first match wins**. A pattern is matched segment by segment
(split on `/`):

| Segment | Meaning | Binds |
| --- | --- | --- |
| literal | must equal the segment | — |
| `:name` | one non-empty segment | `params["name"]` |
| `:name?` | trailing optional non-empty segment | `params["name"]` when present |
| `*` | trailing catch-all (rest of path) | `params["*"]` |

`:name?` and `*` are legal only as final segment(s) — a mid-pattern optional or
wildcard fails `ErrInvalidArgument` at `http::route`. A trailing slash is
normalized away before matching, except the root `/`. The empty segment a
doubled slash leaves (`/t//`) matches no `:name` or `:name?`, so that route does
not match and the next one is tried; `*` may still capture `""`.
[[src/codegen/builtins/http/helper_match_path.rs:__http_matchPath]]

### Request parsing

`handleRequest` reads one full request from the socket and parses it with pure
byte/string code. The request line is `method SP request-target SP HTTP-version`
(RFC 9112 §3) with exactly two single spaces: the method is a token
(`__http_isToken`, `1*tchar`), the version is `HTTP/` DIGIT `.` DIGIT
(`__http_isHttpVersion`, the rule the client's status line holds too) and is
everything after the second space, so a doubled space or a trailing token fails
it, and the target is origin-form (§3.2.1): it starts with `/` and carries no
`#` fragment and no control byte, or is `*` for an `OPTIONS` request (§3.2.4,
which no route matches, so it is answered `404`). An absolute-form target
(`GET http://h/x HTTP/1.1`, §3.2.2) is refused with the rest: this server is no
proxy. Every line off the grammar is a `400` and never reaches a route.
[[src/codegen/builtins/http/helper_parse_request.rs:__http_parseRequest]]
[[src/codegen/builtins/http/helper_is_token.rs:__http_isToken]] The request-target is split at the first `?`: the path is
percent-decoded into `Request.path` (via `net::percentDecode`) and the query is
parsed into `Request.query` (via `net::parseQuery`). Header names are lowercased
and OWS-trimmed, last-wins on duplicates — but the header block is parsed
strictly, so a request can never be framed two ways (the request-smuggling
primitives, RFC 9112 §5–6): a second `Content-Length`, a `Content-Length`
alongside `Transfer-Encoding`, whitespace between a field name and its colon, an
obs-fold continuation line, a `Content-Length` that is not an unsigned decimal,
or a `Transfer-Encoding` whose final coding is not exactly `chunked` is a `400`.
The body is exactly the framed bytes — truncated to `Content-Length`, or
de-chunked; a `multipart/form-data` body is split on its boundary into
`Request.parts`. Malformed framing → `400`; exceeding the 64 MiB cap → `413`.

The `boundary` (from `Content-Type`) and each part's `name` and `filename` (from
its `Content-Disposition`) are read by one MIME-parameter parser (RFC 2045 §5.1,
RFC 7578 §4.2): after the leading type, `;`-separated `name=value` parameters
whose value is a token (trimmed) or a quoted-string. A quoted-string runs to its
closing `"`, so a `;` inside it is data; the quotes are removed and a
`\`-escaped character is taken literally (`"q\"x"` is `q"x`). A parameter
name matches case-insensitively and whole (`BOUNDARY=` is the boundary,
`xboundary=` is not; `name` never matches `filename`); the first matching
parameter wins, and an absent one is `""` (no boundary: no parts; no `name`: the
part is dropped).

A part's head (the bytes before its `CRLF CRLF`) is decoded exactly as a response
head is (§ Response Parsing, the head-section decode): each `CRLF`-separated line is UTF-8 when valid and
ISO-8859-1 per byte otherwise, so a non-UTF-8 byte (RFC 9110 §5.5 `obs-text`, a
Latin-1 `filename="caf\xE9.txt"`) changes only its own line, the part is kept, and
its `name` and `filename` read `café` (U+00E9). A part is dropped only for a missing
`name`, never for the bytes of its head; the request head itself is still refused
`400` when it is not UTF-8.

[[src/codegen/builtins/http/helper_mime_param.rs:__http_mimeParam]] [[src/codegen/builtins/http/helper_add_part.rs:__http_addPart]]
[[src/codegen/builtins/http/helper_head_text.rs:__http_headText]]
The client-side response parser stays lenient (last-wins, no caps): a sloppy
upstream is not a trust boundary there, and the client always reads to EOF.

### Constructors, combinators, static helpers

| Function | Purpose |
| --- | --- |
| `http::route(pattern, handler) AS Route` | validated route |
| `http::responseDefault() AS Response` | `200` "OK", the `WITH`-edit base |
| `http::ok(body AS String) AS Response` | `200` text/plain |
| `http::status(code, body) AS Response` | arbitrary status, text/plain |
| `http::json(body AS String) AS Response` | `200` application/json |
| `http::withHeader(resp, name, value) AS Response` | copy with one header set |
| `http::bytes(text AS String) AS List OF Byte` | UTF-8 encode into a body |
| `http::respondFile(file AS RES fs::File, contentType AS String = "") AS Response` | serve an open file, closing it |
| `http::respondPath(req, root AS String) AS Response` | serve a request path safely under `root` |

`http::Response` is immutable in place (MFBASIC has no field-target assignment),
so a handler edits it with `WITH`:

```text
MUT resp AS http::Response = http::responseDefault()
resp = WITH resp { status := 418 }
resp = WITH resp { body := http::bytes("I'm a teapot") }
```

`respondPath` is path-traversal-safe: it canonicalizes the requested path and
confines it to `root` (via `fs::isWithin`) *before* opening — any escape (`..`,
absolute, symlink-out) yields `403`, a missing file yields `404`, never a read
outside `root`. An absolute remainder after the one leading `/` is stripped (a
`//`-prefixed capture) is an escape too, and like a `..` escape it is answered
`403` before any filesystem probe, whether or not the target exists.
[[src/codegen/builtins/http/helper_path_escapes_root.rs:__http_pathEscapesRoot]]
`Content-Length`, the reason phrase, and `Connection: close`
are always server-supplied on emit; a handler-set `Content-Length` is ignored.
`Content-Length` is `len(resp.body)` and is omitted for a `204` (and for a
`1xx`, which the status check never lets through): RFC 9110 §8.6 forbids it
there. The body bytes are written only when `len(resp.body) > 0` and
`bodyless(status, method)` (§Body Decoding, the predicate the client uses) is
false, with `method` the parsed request's normalized verb (`""` when no request
parsed). So a reply to `HEAD` carries the head the matching `GET` would,
`Content-Length` included, and no body (RFC 9110 §9.3.2), and a `204`/`304`
carries no body (§15.3.5, §15.4.5); a `304` keeps `Content-Length: len(resp.body)`.
The reason phrase is derived from the status by a built-in table (the common
codes by name, otherwise `OK` below 300, `Redirect` below 400, `Client Error`
below 500, `Server Error` above), never taken from the handler's `reason`
field, so the teapot edit above goes out as `HTTP/1.1 418 I'm a teapot`.
[[src/codegen/builtins/http/helper_serialize_head.rs:__http_serializeHead]]
[[src/codegen/builtins/http/helper_reason_phrase.rs:__http_reasonPhrase]]
[[src/codegen/builtins/http/helper_check_response.rs:__http_checkResponse]]
[[src/codegen/builtins/http/helper_build_response.rs:__http_buildResponse]]
[[src/codegen/builtins/http/helper_bodyless_response.rs:__http_bodylessResponse]]

[[src/codegen/builtins/http/func_handle_request.rs:__http_handleRequest]] [[src/codegen/builtins/http/helper_match_path.rs:__http_matchPath]]

## See Also

* ./mfb man http — the per-function API reference
* ./mfb spec stdlib url — the `net::Url` model that drives target/host/scheme
* ./mfb spec stdlib transports — the `tcp`/`tls` model this client and server run on
* ./mfb spec architecture frontend — how this source package is injected
* ./mfb spec unicode strings-model — byte vs grapheme length (Content-Length)
* ./mfb spec memory arenas — where copyable `Response` values live
