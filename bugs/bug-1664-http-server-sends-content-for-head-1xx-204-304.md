# bug-1664: the http server sends a body and `Content-Length` on a reply to `HEAD` and on `1xx`/`204`/`304` responses, and serializes a `1xx` as a final response

> **Cause (coordinator, phase 33).** Rule: RFC 9110 §6.4.1/§15: a response to `HEAD` and a `1xx`/`204`/`304` response carries no body bytes; `204` and `1xx` carry no `Content-Length`; a handler's `1xx` is not serialized as a final response.
> Place: `src/codegen/builtins/http/func_handle_request.rs` (`__http_handleRequest`/`...SSL`) writes `resp.body` whenever `len(resp.body) > 0` and never consults the request method (it lives in the parsed `Request` inside `__http_buildResponse`) or the status; `helper_serialize_head.rs:__http_serializeHead` always appends `Content-Length`; `__http_buildResponse`/`helper_check_response.rs` accept `100..599`.
> Fix: ONE predicate "this response has no body" (method HEAD, or status 1xx/204/304) asked by the writer and by `__http_serializeHead` (HEAD keeps the GET head including `Content-Length`; 204/1xx drop it), and the status validation refuses a handler-returned `1xx` as a final response with a located error (read the doc's Goal for the exact rule and the code). Share the status test with `__http_bodylessResponse` (bug-1661, same agent).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (protocol violation)

Status: Open
Regression Test: tests/rt-behavior/http/http-server-bodyless-responses-valid (suggested; HEAD to a 200 route, handlers returning 204/304/100)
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
