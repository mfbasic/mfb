# bug-1664: the http server sends a body and `Content-Length` on a reply to `HEAD` and on `1xx`/`204`/`304` responses, and serializes a `1xx` as a final response

> **Cause (coordinator, phase 33).** Rule: RFC 9110 §6.4.1/§15: a response to `HEAD` and a `1xx`/`204`/`304` response carries no body bytes; `204` and `1xx` carry no `Content-Length`; a handler's `1xx` is not serialized as a final response.
> Place: `src/codegen/builtins/http/func_handle_request.rs` (`__http_handleRequest`/`...SSL`) writes `resp.body` whenever `len(resp.body) > 0` and never consults the request method (it lives in the parsed `Request` inside `__http_buildResponse`) or the status; `helper_serialize_head.rs:__http_serializeHead` always appends `Content-Length`; `__http_buildResponse`/`helper_check_response.rs` accept `100..599`.
> Fix: ONE predicate "this response has no body" (method HEAD, or status 1xx/204/304) asked by the writer and by `__http_serializeHead` (HEAD keeps the GET head including `Content-Length`; 204/1xx drop it), and the status validation refuses a handler-returned `1xx` as a final response with a located error (read the doc's Goal for the exact rule and the code). Share the status test with `__http_bodylessResponse` (bug-1661, same agent).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (protocol violation)

Status: Fixed (bug-staging-52, agent B)
Regression Test: tests/net/rt_http_server_bodyless_responses.rs (raw socket client: GET and HEAD to an echo route, handlers returning 204/304/100/101/103)
Found by: bug hunt 2026-11-11 (I)

`http::handleRequest` writes the handler's body whatever the request method and status:

- a `HEAD` request is answered with the full `GET` body after the head;
- a `204` or `304` response carries `Content-Length: 3` and three body bytes;
- a handler returning `http::status(100, …)` / `101` produces `HTTP/1.1 100 OK` with a body
  and `Connection: close` as the *only* response. A conforming client reads a 1xx as interim
  and waits for the final response that never comes: curl 8.7.1 fails with exit 8 ("weird
  server reply").

The single correct behavior: a response to `HEAD` carries the headers the `GET` would (its
`Content-Length` included) and no body bytes; a `204`/`304` response carries no body (and a
`204` no `Content-Length`); a status in `100..199` is not a valid final response for a
handler to return — answer `500` like any other invalid status (the server already does that
for statuses outside `100..599`, bug-865).

References:

- RFC 9110 §9.3.2 (HEAD: "the server MUST NOT send content in the response"), §15.2 (1xx is
  interim), §15.3.5 (204 "cannot contain content"), §15.4.5 (304 likewise); RFC 9112 §6.3
  rules 1–2; RFC 9110 §8.6 ("A server MUST NOT send a Content-Length header field in any
  response with a status code of 1xx … or 204").
- `mfb man http handleRequest` §Emission: "the server always emits its own Content-Length (the
  byte length of http::Response.body) … The body is written only when it is non-empty." — no
  exception for HEAD or bodyless statuses; the client side of the same package already knows
  the rule (`__http_bodylessResponse`, bug-986).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. Server with routes
`http::route("/st/:code", st)` (`RETURN http::status(toInteger(params["code"], 10), "msg")`) and
`http::route("/u/:id", dump)` (an `http::ok` echo), driven by `http::handleRequest` in a loop.
Raw requests from a python socket:

```
HEAD /u/1 HTTP/1.1  → HTTP/1.1 200 OK … Content-Length: 77 … \r\n\r\nmethod=HEAD\npath=/u/1\n…   (77 body bytes)
GET /st/204 HTTP/1.1 → HTTP/1.1 204 No Content\r\ncontent-type: …\r\nContent-Length: 3\r\nConnection: close\r\n\r\nmsg
GET /st/304 HTTP/1.1 → HTTP/1.1 304 Not Modified … Content-Length: 3 … \r\n\r\nmsg
GET /st/100 HTTP/1.1 → HTTP/1.1 100 OK\r\ncontent-type: …\r\nContent-Length: 3\r\nConnection: close\r\n\r\nmsg
```

`curl -s -o /dev/null -w "%{http_code}" http://127.0.0.1:$P/st/100` → `100`, exit 8.
`curl -v …/st/204` → `* Excess found writing body: excess = 3`.

## Root Cause

`src/codegen/builtins/http/func_handle_request.rs` (`__http_handleRequest` / `…SSL`) writes
`resp.body` whenever `len(resp.body) > 0`, never consulting the request method (it is in the
parsed `Request` inside `__http_buildResponse`, not returned to the caller) or the status;
`helper_serialize_head.rs:__http_serializeHead` always appends `Content-Length`; the status
validation in `__http_buildResponse`/`helper_check_response.rs` accepts `100..599`.

## Goal

- HEAD: same head as GET, zero body bytes. 204/304: no body; 204 without `Content-Length`.
- A handler status in `100..199` → built-in `500`.
- `mfb man http handleRequest` §Emission and `mfb spec stdlib http` server emission prose say so.

## Resolution

Cause note confirmed. The writer now asks the package's one "this response has no body"
predicate, `__http_bodylessResponse(status, method)` (method `HEAD`, or status `1xx`/`204`/`304`),
the same one the client uses: `__http_handleRequest`/`__http_handleRequestSSL` write the body
only when `len(resp.body) > 0` and the predicate is FALSE. The request method reaches the
writer through a private record `__http_Served[resp, method]` that `__http_buildResponse` now
returns (method `""` when no request parsed: 400/413, and the read loop's 408/413/431/400).

- `__http_checkResponse` refuses `status < 200` (was `< 100`): a `1xx` is interim (RFC 9110
  §15.2), so a handler's `100`/`101`/`103` is the built-in `500`, exactly like a status outside
  `100..599` (bug-865). The Goal's rule ("a handler status in `100..199` → built-in `500`").
- `__http_serializeHead` omits `Content-Length` for a status below 200 or `204` (RFC 9110 §8.6
  MUST NOT), and keeps it, as `len(resp.body)`, for HEAD and `304`.

Deviation from the Cause note's wording, stated for review: the note says the ONE predicate is
asked "by the writer and by `__http_serializeHead`". The writer asks it; `__http_serializeHead`
cannot, because the two questions differ: HEAD and `304` are bodyless yet keep
`Content-Length`, while `1xx`/`204` must drop it. `__http_serializeHead` therefore applies RFC
9110 §8.6's own status rule (`< 200` or `204`), not the bodyless predicate.

Observation for the owner (not changed, not settled by this doc): a `304` keeps
`Content-Length: len(resp.body)`. RFC 9110 §8.6 allows a `304` `Content-Length` only when it
equals what a `200` to the same request would send; the handler's `304` body (e.g. `"msg"`,
3 bytes) need not be that. Dropping it for `304` too would be the always-conforming choice.

Docs: `mfb man http handleRequest` (Crash-proofing and Emission), `mfb man http status`, and
`mfb spec stdlib http` (server crash-proofing paragraph and the emission paragraph).

Tests: `cargo test --release --test rt_http_server_bodyless_responses` RED at the bug-1661
commit (`HEAD carries no body bytes; got "...Content-Length: 21...\r\n\r\nmethod=HEAD path=/u/1"`),
GREEN with the fix. `scripts/test-fast.sh --test rt_http_server_bodyless_responses --artifact
http`: fmt/check/build/skips/release-mfb ok, the binary 1/1 ok; `tests` red only on the 5
`build_replay` shards (the 6 fixtures below), `artifact-http` red only on the 6
`http_codegen_cover_rt` goldens below (6840 other unit tests pass).

### Expected golden moves (coordinator regenerates)

Every http-importing program's `.ir` and the http `.ncode` sums: `#http_buildResponse` (returns
`__http_Served`), `#http_checkResponse` (`< 200`), `#http_serializeHead` (the `Content-Length`
condition), both `#http_handleRequest*` bodies (the `served` local and the body-write
condition), a new private record `__http_Served`, and the shifted embedded-source line constants
of later http functions (edited comments). Same set as bug-1661:

- `.ir`: `byte-identity/http/http_codegen_cover_rt`, `rt-behavior/http/func_http_response_valid`,
  `rt-behavior/http/http-tcp-transport-rt`, `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`.
- `.ncodesum`: `byte-identity/http/http_codegen_cover_rt` on all five targets.
