# bug-1661: the http client returns a `1xx` interim response (`100 Continue`, `103 Early Hints`) as the final response and drops the real one

> **Cause (coordinator, phase 33).** Rule: RFC 9110 §15.2: a `1xx` interim response (except `101`) is followed by the final response on the same connection; the client's completion predicate must not treat an interim response as the exchange's end (bug-1660: ONE predicate, `__http_frameComplete`).
> Place: `src/codegen/builtins/http/helper_bodyless_response.rs:__http_bodylessResponse` returns TRUE for `100..199`, so `helper_frame_complete.rs:__http_frameComplete` reports complete at the end of the first head, and `helper_parse_response.rs:__http_parseResponse` splits at the FIRST `CRLF CRLF`.
> Fix: the frame walk skips interim heads (a `1xx` other than `101` is consumed and the walk continues with the next head, in the predicate AND in the parse, sharing the one scan); `101` keeps today's behaviour. Update `mfb man http read`/`types` and `mfb spec stdlib http`. Both doc rows return `200`, body `hello`, the final response's headers only.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-52, agent B)
Regression Test: tests/net/rt_http_client_interim_response.rs (raw-socket peers: `103`+`200`, `100`+`200`, `100`/`103`/`200` in three writes through the drive, `103`+chunked `200` in two writes, `101` unchanged)
Found by: bug hunt 2026-11-11 (I)

A server may send any number of `1xx` interim responses before the final one. `103 Early
Hints` is sent unsolicited by production front ends (CDNs push it for preload hints), and
`100 Continue` arrives after an `Expect: 100-continue` request or unsolicited. `http::read`
stops at the first `1xx` head and returns it as the result: `status = 103`, `ok = FALSE`,
empty body. The `200` and its body that follow on the same connection are discarded.

The single correct behavior: the client skips every `1xx` interim response (other than `101
Switching Protocols`, which ends HTTP/1.1 on the connection) and parses the next head as the
final response — `status = 200`, body `hello` in the repro below.

References:

- RFC 9110 §15.2: "A client MUST be able to parse one or more 1xx responses received prior to
  a final response, even if the client does not expect one." RFC 9112 §6.3 rule 1 (a 1xx is
  bodyless — it is *interim*, not the message).
- `mfb man http read` currently documents the wrong behavior: "A reply to HEAD, and a 1xx, 204
  or 304 reply, has no body: read returns as soon as its head arrives and body is empty". The
  1xx half of that sentence is the drift; bug-858 and bug-986 classed 1xx with 204/304 as
  "bodyless final responses", which they are not.
- Compared: curl 8.7.1 and node 24.12 `http.get` both report `200`, body 5 bytes, for the
  same bytes.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, with the `oneshot.py` peer and the probe from
bug-1660 (prints status, reason, version, ok, header count, body length):

| peer sends | Observed (mfb) | curl / node |
| --- | --- | --- |
| `HTTP/1.1 103 Early Hints\r\nLink: </s.css>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello` | `103 reason=[Early Hints] version=[1.1] ok=FALSE headers=1 body=0 bytes` | `200`, body 5 |
| `HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello` | `100 reason=[Continue] version=[1.1] ok=FALSE headers=0 body=0 bytes` | `200`, body 5 |

## Root Cause

`src/codegen/builtins/http/helper_bodyless_response.rs:__http_bodylessResponse` returns TRUE
for `100 <= status <= 199`; `helper_frame_complete.rs:__http_frameComplete` therefore reports
the exchange complete at the end of the first head, and
`helper_parse_response.rs:__http_parseResponse` splits at the *first* `CRLF CRLF`, so the
final response is never parsed even when it is already in `raw`.

## Goal

- Both rows above return `200`, body `hello`, the final response's headers only.
- `101` keeps its current behavior (returned as-is; nothing after it is HTTP).
- `mfb man http read`, `mfb man http types` (`PendingState.method` prose), and `mfb spec stdlib
  http` §Body Decoding stop listing 1xx as a final bodyless response.

### Non-goals

- HEAD/204/304 bodyless handling (bug-986/bug-858) is correct and must not change.

## Fix Design

Strip leading interim heads before framing: in `__http_frameComplete` and
`__http_parseResponse`, while the head's status is 1xx and not 101, advance past its
`CRLF CRLF` and look at the next head (incomplete → not done yet). One helper that returns
the offset of the final head keeps the two in agreement.

## Resolution

Cause note confirmed as written. One walk, `__http_finalHeadStart(raw)`
(`src/codegen/builtins/http/helper_final_head_start.rs`), returns the byte offset of the final
response's head: while the head at the offset is terminated by `CRLF CRLF` and its status
(`__http_statusOfHead`, never raises) is in `100..199` and not `101`, it moves past that
`CRLF CRLF`. `__http_frameComplete` and `__http_parseResponse` both start from that offset, so
the drive's completion and the parsed response always name the same head. A head whose
`CRLF CRLF` has not arrived stops the walk at its own start, so an interim head alone is never
complete. `101` is final as before. `__http_bodylessResponse` keeps its `1xx` arm (a final
`101` is bodyless); only its comment changed.

Docs: `mfb man http read` and `mfb man http done` no longer list `1xx` as a final bodyless
reply and say interim replies are skipped; `mfb spec stdlib http` gains §Interim responses
and the grammar line `raw = *interim-response head-section CRLF CRLF body-section`
(`mfb man http types` never listed 1xx: its `PendingState.method` prose names HEAD only).

Tests: `cargo test --release --test rt_http_client_interim_response` was RED at HEAD (3 of 4:
`status=103`/`status=100` returned; the drive returned before the final head and the peer's
next write failed) and is GREEN with the fix (4 of 4). `scripts/test-fast.sh --test rt_http_client_interim_response
--artifact http`: fmt/check/build/skips/release-mfb ok, the interim binary 4/4 ok; `tests` red only
on the 5 `build_replay` shards whose 6 fixtures are listed below, and `artifact-http` red only on
the 6 `http_codegen_cover_rt` goldens listed below (6840 other unit tests pass).

### Expected golden moves (coordinator regenerates)

The http package source is embedded in every program that imports `http`. This change adds
one helper (`#http_finalHeadStart`), changes `#http_frameComplete` and `#http_parseResponse`
(the walk call and the offset arguments), and shifts the embedded-source line constants of
the later http functions (edited comments). So every `.ir` golden of an http-importing
program and the http `.ncode` sums move:

- `.ir`: `byte-identity/http/http_codegen_cover_rt`, `rt-behavior/http/func_http_response_valid`,
  `rt-behavior/http/http-tcp-transport-rt`, `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout` (`grep -rl http_frameComplete
  --include='*.ir' tests examples` lists exactly these 7).
- `.ncodesum`: `byte-identity/http/http_codegen_cover_rt` on all five targets.
