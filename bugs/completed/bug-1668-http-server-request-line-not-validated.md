> **Cause (coordinator, phase 53).** `http/helper_parse_request.rs:__http_parseRequest` splits at two spaces and ignores the rest: no origin-form target check, no version check, trailing tokens ignored. Fix: the request-line grammar the server documents, every malformed line a 400, one rule for both sides if the client's status-line rule (bug-1667) shares a helper.

# bug-1668: the http server accepts a malformed request line — an empty target, a target not starting with `/`, any version token, trailing tokens — and routes it

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (strict-parse gap on the server boundary)

Status: Fixed (bs72-agent-a)
Regression Test: `tests/net/rt_http_request_line_grammar.rs` `a_request_line_off_the_grammar_is_a_400_and_a_good_one_routes_as_before` (16 malformed lines each a 400, 5 well-formed lines routed as before, `OPTIONS *` a 404)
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

## Fix (bug-staging-72)

The Cause note's rule, restored where it lives: `__http_parseRequest` (`helper_parse_request.rs`) holds the request line to `method SP request-target SP HTTP-version` (RFC 9112 §3) instead of splitting at two spaces and ignoring the rest. The method must be a token (`__http_isToken`, new: `1*tchar`); the version is everything after the second space and must be `HTTP/` DIGIT `.` DIGIT (`__http_isHttpVersion`, the one rule bug-1667 holds the client's status line to: the same RFC 9112 production, so one helper), which also refuses a doubled space and a trailing token; the target must be origin-form (it starts with `/`, carries no `#` and no control byte) or `*` for an `OPTIONS` request. Anything else raises `ErrInvalidFormat` and `handleRequest` answers `400 Bad Request` before any route is matched. The bug-1667 fix and this one share `__http_isHttpVersion` and nothing else: a status line and a request line are different productions.

Re-measured on `main` first (`MFB_TEST_EXE=/tmp/main-dbg-target/release/mfb cargo test --release --test rt_http_request_line_grammar`): `GET  /x HTTP/1.1` answers `200` with `path=` empty, as filed.

Decisions for the owner to confirm: (1) an absolute-form target (`GET http://h/x HTTP/1.1`, RFC 9112 §3.2.2, which a proxy receives) is refused with the rest, as the doc's "origin-form target (starts with `/`, no `#`)" says: this server is no proxy and such a target could not match a route before either; (2) `OPTIONS *` stays accepted (valid, RFC 9112 §3.2.4) and is a `404` because no route matches it; (3) a lower-case method (`get /u/8 HTTP/1.0`) keeps routing as `GET`, as before (the method is uppercased after the token check); (4) a non-ASCII byte in the target is not refused here (the grammar the doc asked for names `/` and `#`, not the RFC 3986 character set).

Spec `stdlib/05_http.md` §Request parsing gives the grammar; `mfb man http handleRequest` §Parsing states it.

Existing goldens expected to move (none regenerated): the same set as bug-1667, because both change the http helper bodies the fixtures' `.ir` embeds: `rt-behavior/http/func_http_response_valid`, `rt-behavior/packages/http-process-coexist-rt`, `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`, `syntax/threads/func_thread_start_self_http_fanout`, `rt-behavior/http/http-tcp-transport-rt`, `tests/byte-identity/http/golden/http_codegen_cover_rt.ir` and its five native `.ncodesum`.
