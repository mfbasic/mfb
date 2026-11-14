# bug-1660: the http client returns a truncated response as complete — a body shorter than its Content-Length, a reset mid-body, or a head with no blank line all come back `ok = TRUE`

> **Cause (coordinator, phase 25).** Rule: RFC 9112 §8 (an incomplete response is not complete), applied by the client's ONE completion predicate `__http_frameComplete`; spec `stdlib http` "Response Parsing"/"Body Decoding" (bug-858 close-delimited, bug-986 bodyless, bug-1308 closed-before-answer is `ErrConnectionClosed`).
> Place: `src/codegen/builtins/http/func_done.rs:__http_done` / `__http_finish`: a closed stream counts as done whatever `__http_frameComplete` says, and `__http_parseResponse`/`__http_decodeBody` then accept the short frame.
> Fix: when the stream is closed and the frame is not complete and the response is not close-delimited (`__http_framingLength = -2` with a terminated head), `__http_finish` raises `ErrConnectionClosed` (doc's recommendation; one code for body and head). A reset (`__http_readNet`) reaches the same check.
> Deletes: no second copy of the framing rule; the decode path's silent acceptance of `cl > len(bodyRaw)` goes.

Last updated: 2026-11-12
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (silent wrong result)

Status: Fixed (bug-staging-44, bs44-agent-b)
Regression Test: tests/net/rt_http_client_truncated_response.rs (a raw-socket peer that sends a short body / RSTs / closes inside the head / cuts a chunked body)
Found by: bug hunt 2026-11-11 (I)

`http::read`, `http::write` and `http::finish` hand back a response the peer never finished
sending, with no error and nothing in the record that says so. A peer that declares
`Content-Length: 100`, sends 5 bytes and closes (or resets) the connection yields
`status = 200`, `ok = TRUE`, a 5-byte body. A peer that closes inside the header block —
before the blank line — yields `200 OK` with an empty body. A download cut off by a network
failure is therefore indistinguishable from a complete one unless every caller re-checks
`len(body)` against the header itself.

The single correct behavior: an exchange whose framing was not satisfied when the stream
ended raises — the body shorter than `Content-Length`, or the head without its terminating
`CRLF CRLF` — with `ErrConnectionClosed` (the peer closed before the message completed) or
`ErrInvalidFormat`. The chunked path already does this (`truncated chunk data` /
`malformed chunk framing`), and the server side already answers a request cut short with
`400` (`mfb man http handleRequest`: "a peer that closes part-way through a request is
answered 400 Bad Request"); the client should be as strict for its own framing.

References:

- RFC 9112 §8 (incomplete messages): "A client that receives an incomplete response message
  … MUST record the message as incomplete"; §6.3 rule 5 (Content-Length body short of its
  length is incomplete).
- `mfb spec stdlib http` §Response Parsing — "If no blank-line separator is present, the whole
  stream is treated as the head and the body is empty." That sentence endorses the truncated-
  head half; it is the contract that should change (it is inconsistent with the same page's
  chunked rule, which raises on a stream that ends mid-frame).
- `mfb spec stdlib http` §Body Decoding — `body-section[0 .. Content-Length)` is written as if
  the section were always at least that long.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. A one-shot peer (`oneshot.py`):

```python
import socket, sys
resp = sys.argv[1].encode().decode('unicode_escape').encode('latin1')
s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(1)
print(s.getsockname()[1], flush=True)
c, _ = s.accept(); c.recv(65536); c.sendall(resp); c.close()
```

```
IMPORT io
IMPORT os
IMPORT net
IMPORT http
IMPORT collections

FUNC main() AS Nothing
  LET r = http::read(net::toUrl("http://127.0.0.1:" & collections::get(os::args(), 0) & "/"))
  io::print(toString(r.status) & " ok=" & toString(r.ok) & " content-length=" & collections::getOr(r.headers, "content-length", "-") & " body=" & toString(len(r.body)) & " bytes")
END FUNC
```

`python3 oneshot.py '<response>' > port.txt & ./build/p1.out $(cat port.txt)`:

| peer sends, then closes | Observed (mfb) | curl 8.7.1 | node 24.12 `http.get` |
| --- | --- | --- | --- |
| `HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhello` | `200 ok=TRUE content-length=100 body=5 bytes` | `(18) transfer closed with 95 bytes remaining` | `aborted` + `ECONNRESET` |
| `HTTP/1.1 200 OK\r\nContent-Length: 5\r\n` (no blank line) | `200 ok=TRUE content-length=5 body=0 bytes` | `(18)` | `ECONNRESET socket hang up` |
| `HTTP/1.1 200` | `200 ok=TRUE content-length=- body=0 bytes` | — | — |

The same holds for a peer that RSTs mid-body (`SO_LINGER {1,0}` after
`Content-Length: 100\r\n\r\nhel`): observed `status=200 ok=TRUE body=3 bytes [hel]`.

Contrast (correct today): a chunked body cut short raises `77050003 truncated chunk data`;
a chunked body missing its last chunk raises `77050003 malformed chunk framing`; a stream
with no byte at all raises `77070004` (bug-1308).

## Root Cause

- `src/codegen/builtins/http/helper_frame_complete.rs:__http_frameComplete` correctly returns
  FALSE while `have < Content-Length` (and while the head is unterminated), but
  `func_done.rs:__http_done` returns TRUE as soon as `state.closed` is set, regardless of
  whether the frame was complete.
- `helper_parse_response.rs:__http_parseResponse` then treats a missing `CRLF CRLF` as
  "the whole stream is the head" (documented), and
  `helper_decode_body.rs:__http_decodeBody` returns `bodyRaw` unchanged when
  `cl >= len(bodyRaw)` — the short case is never distinguished from the exact case.
- `helper_read_net.rs:__http_readNet` maps a reset (`ErrConnectionClosed` from `tcp::read`) to
  `closed = TRUE`, the same as a clean FIN, so the RST case takes the same path.

## Goal

- Each row above raises (`ErrConnectionClosed` recommended for "peer closed before the
  message was complete"; `ErrInvalidFormat` acceptable for the head case) from `http::read`,
  `http::write` and `http::finish` alike.
- A close-delimited response (no `Content-Length`, no chunked) still completes on EOF
  (bug-858), and a bodyless response (HEAD, 1xx/204/304) still completes at its head (bug-986).
- `mfb spec stdlib http` §Response Parsing / §Body Decoding and `mfb man http read` state the rule.

### Non-goals

- Do not start validating `Content-Length` syntax on the client (the spec calls the client
  parser lenient by design; a non-numeric value is a separate decision).
- Do not change the server path.

## Blast Radius

- `__http_finish` (shared by `http::read`, `http::write`, the five-call client) — fixed here.
- `__http_frameComplete` is the one completion predicate; the fix belongs where `finish`
  decides whether a closed stream had completed its frame, so no second copy of the framing
  rule is introduced.

## Fix Design

In `__http_finish` (or `__http_parseResponse`, which it calls), when `state.closed` is TRUE and
`__http_frameComplete(raw, method)` is FALSE and the response is not close-delimited, FAIL.
Close-delimited is exactly `__http_framingLength = -2` with a terminated head.

## Validation Plan

- Regression test: the three rows above plus the RST case, each raising; contrast fixtures
  (exact Content-Length, close-delimited, HEAD) still returning their bodies.
- Doc sync: spec §Response Parsing sentence quoted above; `mfb man http read`/`write`/`finish`
  error prose.

## Fix (bs44-agent-b, bug-staging-44)

The rule lives in the client's one completion predicate. `__http_frameComplete` gains a
`closed` argument, and its close-delimited arm (`__http_framingLength = -2` with a terminated
head) is now `RETURN closed` — the peer's EOF is the end of a close-delimited body, so that frame
is complete exactly when the stream has ended. Every other arm is unchanged (unterminated head
→ FALSE; bodyless → TRUE; chunked → `__http_chunkedComplete`; Content-Length → `have >= N`).

- `__http_done` asks `__http_frameComplete(raw, method, FALSE)` after its `err`/`closed`
  early-outs (behaviour unchanged).
- `__http_finish`, on `state.err = 0` with `state.closed`, asks
  `__http_frameComplete(raw, method, TRUE)`; FALSE raises `ErrConnectionClosed`
  (`77070004`, "connection closed before the response was complete"). `http::read`,
  `http::write` and the `startRead`/`finish` drive all end in `__http_finish`, and a reset is
  already `closed` (`__http_readNet`/`__http_readTls`), so one check covers every row.
- No second copy of the framing rule: `__http_decodeBody` keeps its `cl < len(bodyRaw)` slice
  and its comment now says why the short case cannot reach it (finish raised first).

A `chunked` body cut before its last chunk is the same rule (an incomplete, non-close-delimited
frame): it now raises `ErrConnectionClosed` from `finish` instead of reaching the de-chunker's
`77050003 malformed chunk framing`. A malformed chunk SIZE is unchanged (`frameComplete`'s
TRAP reports it complete, the de-chunker raises `77050003`). This follows the Cause note's
"one code for body and head"; the chunked row is pinned in the test.

Docs: `mfb spec stdlib http` §Response Parsing (the completion rule replaces "the whole stream is
treated as the head"), §Body Decoding, §Chunked transfer decoding and the drive table;
`mfb man http read` / `write` / `finish` error prose.

Regression test: `tests/net/rt_http_client_truncated_response.rs` — the three rows of this doc
plus the RST row, through `read`, `write` and the drive, plus the chunked row; contrast: exact
Content-Length and close-delimited still return their bodies.

### Expected golden moves (coordinator regenerates)

The http package source is embedded in every program that imports `http`, so every `.ir`/`.ncode`
golden of a program that imports `http` moves: one more parameter on `__http_frameComplete`
and its two call sites, the new `closed` branch in `__http_finish`, the `RETURN closed` arm,
and — because the edited comments shift the embedded `builtins/http.mfb` lines — the source-line
constants of later http functions (measured on `http-tcp-transport-rt`: with `line`/`column`
stripped, only `#http_done`/`#http_finish`/`#http_frameComplete` differ structurally; the other
seven differing functions differ only in an error-location line constant, e.g. `#http_addPart`
`1326` -> `1329`). Measured by `scripts/test-fast.sh --test rt_http_client_truncated_response
--artifact http`:

- `build_replay` (.ir): `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `rt-behavior/http/func_http_response_valid`,
  `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`, `rt-behavior/http/http-tcp-transport-rt`.
- `artifact-gate http`: `byte-identity/http/http_codegen_cover_rt` — `.ir` and the five
  `.ncode` (linux-aarch64, linux-riscv64, linux-x86_64, macos-aarch64, windows-x86_64).
