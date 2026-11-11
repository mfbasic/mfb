# bug-865: http server emits the handler's stale reason phrase (`418 OK` from the spec's own teapot example) and any status integer verbatim (`HTTP/1.1 -5 OK`, `1000`, `0`)

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-39, agent b)
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: `cargo test --release --test rt_http_header_framing_injection -- status_line_reason_is_derived_and_status_is_range_checked well_formed_request_reply_is_byte_identical`

Two related defects on the emit path:

1. **The reason phrase is not server-supplied.** The spec says the reason phrase is always
   server-supplied on emit, but the serializer uses `resp.reason` whenever it is non-empty.
   `http::responseDefault()` carries `reason = "OK"`, so the spec's own worked example,
   `WITH resp { status := 418 }`, goes out as `HTTP/1.1 418 OK`. Every `WITH status :=`
   edit of a constructed response has the same problem.
2. **The status is not validated.** A handler status outside `100..599` is serialized
   verbatim: `HTTP/1.1 0 OK`, `HTTP/1.1 -5 OK`, `HTTP/1.1 1000 Server Error`. These are not
   valid status lines (RFC 9112 §4: 3DIGIT). The server's crash-proofing already turns
   other bad handler responses (control bytes) into a 500.

Correct behavior (owner to confirm the first point; class CODE vs SPEC): the reason phrase is
derived from the status at emit (`__http_reasonPhrase`), or `reason` is honoured only when
the handler set it explicitly and the spec is reworded. A status outside `100..599` becomes
a built-in 500, like the other handler defects.

References:

- src/docs/spec/stdlib/05_http.md §Constructors: "`Content-Length`, the reason phrase,
  and `Connection: close` are always server-supplied on emit"
- Same section, the `WITH resp { status := 418 }` teapot example
- src/docs/spec/stdlib/05_http.md §Response Record: "`ok` … TRUE iff 200 <= status <= 299".
  The same `WITH` edit leaves `ok = TRUE` on a 418 record.

## Failing Reproduction

Server `/tmp/hardening/B04/srv`, handlers:

```
FUNC teapot(req AS http::Request) AS http::Response
  MUT resp AS http::Response = http::responseDefault()
  resp = WITH resp { status := 418 }
  resp = WITH resp { body := http::bytes("I'm a teapot") }
  RETURN resp
END FUNC

FUNC weird(req AS http::Request) AS http::Response
  RETURN http::status(toInt(collections::getOr(req.params, "code", "0")), "w")
END FUNC
```

routes `/teapot`, `/code/:code`. Raw client `/tmp/hardening/B04/py/rawc.py teapot code0 codeneg code1000`:

- Observed status lines:
  ```
  HTTP/1.1 418 OK
  HTTP/1.1 0 OK
  HTTP/1.1 -5 OK
  HTTP/1.1 1000 Server Error
  ```
- Expected: `HTTP/1.1 418 I'm a teapot`; the other three answered `HTTP/1.1 500 Internal Server Error`.

Contrast: `http::status(503, …)` / `http::ok` set `reason = ""`, so they get the table
phrase. A handler reason with CR/LF is correctly turned into a 500 (`/badreason`).

## Root Cause

`src/codegen/builtins/http/helper_serialize_head.rs:__http_serializeHead`:
`MUT reason AS String = resp.reason` / `IF reason = "" THEN reason = __http_reasonPhrase(resp.status)`.
`src/codegen/builtins/http/func_response_default.rs:__http_responseDefault` returns
`Response[200, "OK", …]`. `src/codegen/builtins/http/helper_check_response.rs:__http_checkResponse`
checks control bytes only, never the status range.

## Goal

- The teapot example emits `418 I'm a teapot`; out-of-range statuses become 500.

### Non-goals (must NOT change)

- Server-forced `Content-Length` / `Connection: close`.

## Blast Radius

- `__http_serializeHead`, `__http_checkResponse` (TCP and TLS paths share them).

## Cause (coordinator, bug-staging-39)

Rule (spec, `mfb spec stdlib http` Constructors: "`Content-Length`, the reason phrase, and `Connection: close`
are always server-supplied on emit"): the server writes the reason phrase derived from the status
(`__http_reasonPhrase`), never `resp.reason`; and a handler status outside 100..599 is a handler defect answered
with the built-in 500, like the other crash-proofed defects. Both live in the serializer
(`__http_serializeHead` and the response validation before it). The fix derives the phrase there and adds the
status range to the same validation that turns control bytes into a 500; the spec's teapot example then emits
`418 I'm a teapot`. The client-side parse and `http::status(...)`'s stored reason do not change.

## Fix (bug-staging-39)

- `__http_serializeHead` writes `__http_reasonPhrase(resp.status)` and never reads `resp.reason`; its reason
  control-byte FAIL is deleted (a table phrase carries none).
- `__http_checkResponse` answers a status outside `100..599` with the built-in 500, beside the control-byte
  rule it already applied.
- Kept on purpose (the doc does not settle it): `__http_checkResponse` still answers 500 for a control byte in
  `resp.reason`, although that field is no longer emitted (`control_byte_in_a_header_name_or_reason_...` pins it).
- Test: new `status_line_reason_is_derived_and_status_is_range_checked` (418 teapot from `responseDefault`'s
  `reason = "OK"`, 404 with a handler reason, 100/599 boundaries, 0/-5/99/600/1000 → 500). One line of
  `well_formed_request_reply_is_byte_identical` corrected: it pinned `HTTP/1.1 200 Fine` (the handler's reason
  honoured), written by bug-506 (624b2dd3f1) as a byte pin; it contradicts the spec sentence "the reason
  phrase ... always server-supplied on emit", present since plan-05 (f1ccb32f13), and this doc's Cause ruling.
  Now `HTTP/1.1 200 OK`.
- Spec `stdlib http` (Constructors, crash-proofing) and man prose (`handleRequest`, `status`, `json`,
  `responseDefault`) say the phrase is derived and the range is checked.

Expected golden movement (the http helper bodies changed; the coordinator proves and regenerates): the `.ir`
of every fixture embedding the http helpers — `tests/byte-identity/http` (and its native artifacts),
`rt-behavior/http/func_http_response_valid`, `rt-behavior/http/http-tcp-transport-rt`,
`rt-behavior/packages/http-process-coexist-rt`, `syntax/http/http_async_stream_valid`,
`syntax/resources/resource-state-qualified-import-valid`, `syntax/threads/func_thread_start_self_http_fanout`
(`grep -rl "http_serializeHead\|http_checkResponse" tests | grep golden`). Functions: `__http_serializeHead`
(reason source, deleted FAIL) and `__http_checkResponse` (status range).

Measured (`CARGO_TARGET_DIR=/tmp/bs39-b-target bash scripts/test-fast.sh --test rt_http_header_framing_injection
--artifact http`): `rt_http_header_framing_injection` 7 passed; the only reds are exactly the predicted set —
`build_replay::replay_shard_{12,13,17,18,23}` name the six `.ir` fixtures above, and `artifact-http` reports
`http_codegen_cover_rt.ir` plus its five `.ncode` sums. One fixture inspected (`func_http_response_valid.ir`):
the diff is the `__http_checkResponse` range `IF` plus the line shift of the helpers after it.
