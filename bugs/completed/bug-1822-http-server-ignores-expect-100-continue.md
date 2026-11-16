# bug-1822: `http::handleRequest` never answers `Expect: 100-continue`, so a conforming client stalls until its fallback timer (curl: +1.0 s per request)

> **Cause (coordinator, phase 33).** Rule: RFC 9110 §10.1.1: a server that receives `Expect: 100-continue` and will read the body writes `HTTP/1.1 100 Continue` once the header block is complete and before it reads the body.
> Place: `src/codegen/builtins/http/func_handle_request.rs` and its framing helpers (`helper_request_framing.rs`, `helper_frame_start.rs`, `helper_frame_complete.rs`, `helper_read_request_net.rs`/`helper_read_request_tls.rs`): the loop appends 64 KiB chunks until the whole frame is complete and only then parses the headers (`helper_parse_request.rs`, `helper_request_header_map.rs`): there is no point where the head has been seen and the body has not (`grep -rn -i 'expect\|100-continue' src/codegen/builtins/http/` finds nothing).
> Fix: add that point in the request read loop (head complete, body incomplete -> if the head has `Expect: 100-continue` (case-insensitive value) and no `100` has been sent, write it once, on plain and TLS paths), reading the headers with the existing request header parsing, not a second parser; a request whose body is already complete gets no `100`. The doc's curl timing row (+1.0 s -> ~ms) and a client without Expect unchanged. Coordinate with bug-1664 (the `1xx` serialization rule): the `100 Continue` the server writes here is the one legitimate interim response.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (HTTP/1.1 MUST violated; interoperability latency)

Regression Test: tests/net/rt_http_server_expect_continue.rs (plain TCP: Content-Length and chunked bodies with the expectation, a body sent with its head, no expectation, no body; TLS through a Python `ssl` client: with and without the expectation)

Status: Fixed (bug-staging-52, agent B)
Found by: bug hunt 2026-11-11 (Q)

`mfb man http handleRequest` describes an HTTP/1.1 server that "reads one HTTP/1.1 request"
and frames the body from `Content-Length`/chunked. It does not mention `Expect`. RFC 9110
§10.1.1 (and RFC 7231 §5.1.1) says a server receiving a request with
`Expect: 100-continue` and a body "MUST either send an immediate 100 (Continue) response
… or send a final status code" before reading the body; a client that sent the expectation
"SHOULD NOT send the body until it receives 100 Continue" (curl/libcurl wait up to 1 s,
then send anyway; some clients wait indefinitely). The mfb server sends nothing and waits
for the body, so every client that honours the expectation pays its fallback delay, and one
without a fallback hits the server's 10-second idle deadline and gets `408 Request Timeout`
for a perfectly good request. curl adds `Expect: 100-continue` itself for large bodies, so
this is reachable without the client author doing anything.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Server program:

```
IMPORT io
IMPORT http
IMPORT tcp
IMPORT net
IMPORT collections

FUNC echoBody(req AS http::Request) AS http::Response
  LET e AS String = collections::getOr(req.headers, "expect", "<none>")
  RETURN http::ok("method=" & req.method & " bodylen=" & toString(len(req.body)) & " expect=" & e)
END FUNC

FUNC main() AS Nothing
  RES server AS tcp::Listener = http::server(0, "127.0.0.1")
  io::print("PORT " & toString(tcp::localAddress(server).port))
  io::flush()
  MUT i AS Integer = 0
  WHILE i < 6
    http::handleRequest(server, [http::route("/", echoBody)])
    i = i + 1
  END WHILE
END FUNC
```

Client (curl 8.7.1), same 11-byte body, with and without the expectation:

```
$ curl -s -w ' time=%{time_total}\n' -X POST --data 'hello world' http://127.0.0.1:$port/
method=POST bodylen=11 expect=<none> time=0.000664
$ curl -s -w ' time=%{time_total}\n' -X POST -H 'Expect: 100-continue' --data 'hello world' http://127.0.0.1:$port/
method=POST bodylen=11 expect=100-continue time=1.004471
```

Raw wire check — the server writes nothing before the body arrives (the only response is
the final one, 1.5 s later when the client gave up waiting and sent the body):

```
$ (printf 'POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n'; sleep 1.5; printf 'hello') | nc -w 3 127.0.0.1 $port
HTTP/1.1 200 OK
content-type: text/plain; charset=utf-8
Content-Length: 41
Connection: close

method=POST bodylen=5 expect=100-continue
```

- Observed: no `HTTP/1.1 100 Continue` interim response; the request completes only after
  the client's fallback (1.0 s for curl). A client that waits indefinitely for the 100 is
  answered `408 Request Timeout` after the server's 10 s idle deadline.
- Expected: once the header block is complete and carries `Expect: 100-continue` (and the
  request has a body to come — non-zero `Content-Length` or chunked), the server writes
  `HTTP/1.1 100 Continue\r\n\r\n` immediately and then reads the body; the final response
  follows as today. `time=` for the curl case drops to the no-Expect figure. A request whose
  body is already complete when the head is parsed (Content-Length: 0, or the body arrived
  in the same read) needs no 100.

Contrast (works): the same request without the header completes in under 1 ms; with
`Content-Length: 0` plus the header it also completes at once (nothing to wait for).

## Root Cause

`src/codegen/builtins/http/func_handle_request.rs` and its framing helpers
(`helper_request_framing.rs`, `helper_frame_start.rs`, `helper_frame_complete.rs`,
`helper_read_request_net.rs`/`helper_read_request_tls.rs`): the read loop appends 64 KiB
chunks until the frame is complete and only then parses the header block
(`helper_parse_request.rs`, `helper_request_header_map.rs`). There is no point at which the
header block has been seen but the body has not, so there is nowhere the `Expect` field can
be acted on (`grep -rn -i 'expect\|100-continue' src/codegen/builtins/http/` finds nothing).

## Goal

- A request carrying `Expect: 100-continue` whose body is still outstanding when its head
  is complete receives `HTTP/1.1 100 Continue\r\n\r\n` before the server blocks for the body.
- The final response, framing, caps and deadlines are unchanged.

### Non-goals (must NOT change)

- Requests without the header (byte-identical responses).
- The 408/413/431 deadlines and caps; the 100 does not reset the 60 s whole-request deadline.
- Do NOT answer `417 Expectation Failed` for `100-continue` as the "fix" — that is for
  expectations the server cannot meet.
- The non-blocking client (`http::startRead` etc.) is out of scope; bug-1661 covers 1xx on
  the client side.

## Blast Radius

- `http::handleRequest` over `tcp` and `tls` listeners — fixed by this bug (both read-request
  helpers).
- `http::read`/`http::write` client — unaffected (they never send `Expect`).

## Fix Design

In the frame loop, after the first chunk that contains `\r\n\r\n`, parse just enough of the
head to find `expect` (case-insensitive) with value `100-continue` (case-insensitive) and
determine whether body bytes remain to be read (framed length > bytes already past the
terminator). If so, write the fixed interim response on the accepted socket (tcp or tls
variant) once, then continue the existing loop. Keep the 413/431 early-outs ahead of it so an
over-cap request is still refused before any body is solicited. The header-map parser already
lowercases field names, so the final `req.headers` keeps `expect` as it does today.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Fixture with a raw `tcp` client thread: send head with the expectation, `tcp::poll`
      up to 2 s for the interim line, then send the body; golden expects `100 Continue` seen
      and the 200 body. Fails today (poll times out, body sent anyway, 200 only).

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Interim-response emission in the framing loop for both transports.

Acceptance: fixture green; `tests/rt-behavior/http/*` goldens unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all`; `scripts/test-accept.sh`; update
      `mfb man http handleRequest` ("Reading." paragraph) and the spec topic for the server
      to state the 100 Continue behaviour.

Acceptance: landing tier green; doc rendered via `mfb man http handleRequest`.
Commit: —

## Validation Plan

- Regression test(s): Phase 1 fixture.
- Runtime proof: `curl -H 'Expect: 100-continue'` time drops from ~1.0 s to the no-Expect
  figure; `nc` transcript shows the interim line first.
- Doc sync: `src/docs/man` handleRequest prose + the http server spec topic.
- Landing gate: `scripts/test-gate.sh` for `tests/rt-behavior/http/*`.
- Full tier: scheduled background run.

## Open Decisions

- Whether to also send 100 for chunked bodies with the expectation — recommended yes (RFC
  does not distinguish).

## Summary

Risk is confined to the server's framing loop (one extra write at one point); everything
after the head is unchanged. The measured cost today is one full second per request for the
most common HTTP client.

## Resolution

Cause note confirmed. The point "head complete, body not" now exists in the server read loop:
`__http_frameAdvance` already parses the head once, when its terminator arrives, with the strict
`__http_requestHeaderMap`; it now keeps that map and records in a new `__http_FrameState` field,
`expectContinue`, whether `expect` equals `100-continue` (case-insensitive; the map already trims
values). `__http_readRequestNet` and `__http_readRequestTls` then, after a read whose frame is
neither failed (`status`), nor `complete`, nor past the whole-request deadline, write
`HTTP/1.1 100 Continue\r\n\r\n` once (`continued` flag) and keep reading. So: a body that
arrived with its head, `Content-Length: 0`, or a request over a cap (413/431 are decided at head
time, before `complete`/`expectContinue` are consulted) gets no `100`; the deadlines are not reset;
a failed `100` write is ignored (the next read sees the peer). No second parser: the expectation
is read from the map that frames the request. Chunked bodies get the `100` too (the doc's open
decision, recommended yes; RFC 9110 does not distinguish). This is the one interim response the
server writes; bug-1664's `1xx`-is-not-final rule applies to handler responses only.

Docs: `mfb man http handleRequest` (Reading) and `mfb spec stdlib http` (after the deadline/caps
paragraph).

Tests: `cargo test --release --test rt_http_server_expect_continue` RED at the bug-1669 commit
(both: `left: ""`, `right: "HTTP/1.1 100 Continue\r\n\r\n"`, no 100 within 2 s), GREEN with
the fix (2/2). Runtime proof, the doc's curl row (`curl 8.7.1`, server built from the same
compiler, `/tmp/bs52b-p1822`): `curl -X POST --data 'hello world'` `time=0.000471`;
`curl -X POST -H 'Expect: 100-continue' --data 'hello world'` `time=0.000389` (was `1.004471`). `scripts/test-fast.sh --test rt_http_server_expect_continue --test
rt_http_server_bodyless_responses --test rt_http_multipart_params --artifact http`:
fmt/check/build/skips/release-mfb ok, all three binaries ok; `tests` red only on the 5
`build_replay` shards (the 6 fixtures below), `artifact-http` red only on the 6
`http_codegen_cover_rt` goldens below (6840 other unit tests pass).

### Expected golden moves (coordinator regenerates)

Every http-importing program's `.ir` and the http `.ncode` sums: the `__http_FrameState` record
gains a ninth field (`expectContinue`), so `#http_frameStart`, `#http_frameAdvance` (the kept
header map, the expectation, the final constructor and every `WITH st` copy) and both read loops
(`continued`, the new `ELSEIF` arm and its write) change, plus shifted embedded-source line
constants. Same set as bug-1661:

- `.ir`: `byte-identity/http/http_codegen_cover_rt`, `rt-behavior/http/func_http_response_valid`,
  `rt-behavior/http/http-tcp-transport-rt`, `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`.
- `.ncodesum`: `byte-identity/http/http_codegen_cover_rt` on all five targets.
