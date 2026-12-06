> **Cause (coordinator, phase 53).** `http/helper_parse_request.rs:__http_parseRequest` splits at two spaces and ignores the rest: no origin-form target check, no version check, trailing tokens ignored. Fix: the request-line grammar the server documents, every malformed line a 400, one rule for both sides if the client's status-line rule (bug-1667) shares a helper.

# bug-1668: the http server accepts a malformed request line — an empty target, a target not starting with `/`, any version token, trailing tokens — and routes it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (strict-parse gap on the server boundary)

Status: Open
Regression Test: tests/rt_http_server_dos.rs or tests/rt-behavior/http/http_server_loopback (suggested: each malformed line → 400)
Found by: bug hunt 2026-11-11 (I)

`__http_parseRequest` takes the method up to the first space and the target up to the next
space, and ignores everything else on the line. So:

- `GET  /x HTTP/1.1` (two spaces) yields target `""`, which the `/` route matches:
  `200`, `req.path = ""`, `req.rawPath = ""` — the handler never sees `/x`.
- `GET / HTTP/1.1 extra` → `200`; `GET /x FOO/9` → parsed and routed (`404`); `GET x HTTP/1.1`
  → routed with `path = "x"`; `GET /u/1#frag HTTP/1.1` → `params.id = "1#frag"`.

The header block is parsed strictly "so it can never be read two ways" (bug-506), but the
request line is not. The single correct behavior: a request line that is not
`method SP request-target SP HTTP-version` with exactly two single spaces, a version matching
`HTTP/DIGIT.DIGIT`, and an origin-form target (starts with `/`, no `#`) — or `*` for
`OPTIONS` only, if supported — is answered `400 Bad Request`.

References:

- RFC 9112 §3 (`request-line = method SP request-target SP HTTP-version`), §3.2.1
  (origin-form), §3.2 ("Recipients … SHOULD respond with 400 to an invalid request-line");
  RFC 3986 §3.5 (no fragment on the wire).
- `mfb man http handleRequest` §Crash-proofing: "an unparsable request line … is answered with
  400 Bad Request".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. Server: routes `/u/:id`, `/opt/:x?`, `/w/*`, `/` (an
echo handler printing `path=`/`raw=`/`params=`), `http::handleRequest` in a loop. Raw
requests from a python socket (`\r\n\r\n` terminated):

```
GET  /x HTTP/1.1     → HTTP/1.1 200 OK  path= raw= params=
GET / HTTP/1.1 extra → HTTP/1.1 200 OK  path=/ raw=/
GET /x FOO/9         → HTTP/1.1 404 Not Found
GET x HTTP/1.1       → HTTP/1.1 404 Not Found
GET /u/1#frag HTTP/1.1 → HTTP/1.1 200 OK  path=/u/1#frag  params=id=1#frag;
```

Contrast (correct): `GET /x` (no version) → `400`; `\r\nGET / HTTP/1.1` → `400`.

## Root Cause

`src/codegen/builtins/http/helper_parse_request.rs:__http_parseRequest` — `sp1`/`sp2` split
with no check that the target is non-empty / origin-form, no check of the text after `sp2`.

## Goal

- Each malformed row → `400`; the five-field echo for well-formed lines unchanged.
- `mfb man http handleRequest` §Parsing states the request-line grammar enforced.
