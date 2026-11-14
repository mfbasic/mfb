# bug-1665: `Transfer-Encoding` is not a reserved framing header on either side of `http` — a caller or handler header produces a message framed both ways — and header names / methods are never checked to be tokens

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (request/response framing desync)

Status: Open
Regression Test: tests/rt-behavior/http/func_http_read_crlf_invalid (extend: TE header, non-token names/method), plus a handler-sets-Transfer-Encoding server case
Found by: bug hunt 2026-11-11 (I)

The package reserves `Content-Length` and `Connection` so a program cannot break framing, but
not `Transfer-Encoding`, the other framing header:

- **Client.** `http::write(url, "héllo", {"Transfer-Encoding" := "chunked"})` sends
  `Content-Length: 6` *and* `Transfer-Encoding: chunked` with an unchunked body — the classic
  CL.TE smuggling shape (RFC 9112 §6.1: a sender MUST NOT send both). `http::read` with the
  same header sends `Transfer-Encoding: chunked` on a body-less GET, so the server waits for
  chunks that never come.
- **Server.** A handler that returns `http::withHeader(r, "Transfer-Encoding", "chunked")` — a
  proxy copying upstream headers does exactly this — is emitted with the server's own
  `Content-Length: 5`; curl then tries to de-chunk `hello` and fails (exit 56, body lost).

Separately, neither side validates that a header name or the method is an RFC 9110 `token`:
the only check is "no byte below 0x20" (plus "no space" for the method). Names `X:Y`, `""`
and `A B`, and methods `G(E)T` / `GÉT` (non-ASCII), all go on the wire verbatim as malformed
lines (`X:Y: v`, `: empty`, `A B: c`, `G(E)T /r3 HTTP/1.1`).

The single correct behavior: `Transfer-Encoding` is reserved like `Content-Length` (dropped
from caller/handler headers, or rejected with `ErrInvalidArgument` on the client and a `500`
on the server); a header name or method that is not a non-empty `token`
(`!#$%&'*+-.^_`|~`, digits, ASCII letters) raises `ErrInvalidArgument` on the client and is a
`500` on the server, the same treatment control bytes get today.

References:

- RFC 9112 §6.1 (TE and CL), §6.3; RFC 9110 §5.1 (field-name = token), §9.1 (method = token).
- `mfb man http write`: "Content-Length and Connection entries are dropped (both are forced)";
  `mfb man http withHeader`: "Two names cannot be set this way. Content-Length and Connection
  are framing headers the server always supplies itself" — TE is the missing third.
- bug-262 / bug-506 / bug-981 (completed) closed the control-byte and request-line injection
  routes; this is the same boundary.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. Client side, against a python server that logs the
raw request:

```
LET e AS Map OF String TO String = Map OF String TO String {}
x = w("w1", b & "/w1?q=a b#frag", "héllo", Map OF String TO String {"Transfer-Encoding" := "chunked", "content-length" := "1", "CONNECTION" := "keep-alive", "host" := "evil"}, "put")
x = rd("r2", b & "/r2", Map OF String TO String {"X:Y" := "v", "" := "empty", "A B" := "c"}, "GET")
x = rd("r3", b & "/r3", e, "G(E)T")
x = rd("r6", b & "/r6", Map OF String TO String {"X-U" := "ü"}, "GÉT")
```

(`w` = `http::write(net::toUrl(u), body, h, m)`, `rd` = `http::read(net::toUrl(u), h, m)`)
Logged requests (`cat -v`):

```
PUT /w1?q=a%20b HTTP/1.1^M
Host: evil^M
User-Agent: mfb-http/1^M
Accept: */*^M
Connection: close^M
Content-Length: 6^M
Transfer-Encoding: chunked^M
^M
héllo
GET /r2 HTTP/1.1^M  … X:Y: v^M  : empty^M  A B: c^M
G(E)T /r3 HTTP/1.1^M
G<0xC3 0x89>T /r6 HTTP/1.1^M
```

Server side, handler `RETURN http::withHeader(http::ok("hello"), req.query["n"], req.query["v"])`:

```
$ curl -s -i "http://127.0.0.1:$P/hn?n=Transfer-Encoding&v=chunked"
HTTP/1.1 200 OK
content-type: text/plain; charset=utf-8
Transfer-Encoding: chunked
Content-Length: 5
Connection: close

$ curl -s -o /dev/null "…/hn?n=Transfer-Encoding&v=chunked"; echo $?   → 56
$ curl -s -i "…/hn?n=A+B&v=z"   → "A B: z" emitted;  "…/hn?n=&v=z" → ": z" emitted
```

## Root Cause

- Client: `src/codegen/builtins/http/helper_is_extra_header.rs:__http_isExtraHeader` drops
  only host/user-agent/accept/connection/content-length;
  `helper_build_request.rs:__http_buildRequest` checks names/values with
  `__http_hasControlBytes` only; `helper_normalize_method.rs:__http_normalizeMethod` checks
  only empty/space/control.
- Server: `helper_serialize_head.rs:__http_serializeHead` skips only `content-length` and
  `connection`, and checks names with `__http_hasControlBytes` only.

## Goal

- The four client cases raise `ErrInvalidArgument` (or, for TE, the entry is dropped — pick one
  and document it); the server TE and non-token-name cases answer the built-in `500` (or drop
  TE), never a doubly-framed message.
- Man pages (`read`, `write`, `startRead`, `withHeader`, `handleRequest`) list TE with the
  reserved headers and state the token rule.
