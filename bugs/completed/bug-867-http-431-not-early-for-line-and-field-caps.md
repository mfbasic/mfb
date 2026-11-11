# bug-867: the http server's 8 KiB-line and 100-field caps are enforced only after the head is complete — an unterminated over-cap head gets 408 after 10 s, not an immediate 431

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-39, agent b)
Coordinator note: repro measured by the review agent only; the coordinator did not re-run it.
Regression Test: `cargo test --release --test rt_http_server_dos -- line_and_field_caps_are_answered_before_the_terminator a_head_exactly_at_the_line_and_field_caps_is_served`

The spec says the 64 KiB head cap, the 100-field cap and the 8 KiB line cap are each
answered `431` "as soon as the excess is seen, without waiting for the rest of the head".
Only the 64 KiB cap is enforced early. A client that sends a 9000-byte header line, or 101
header lines, without the terminating blank line holds the single-threaded accept loop for
the full 10 s idle timeout and then gets `408 Request Timeout`, not an immediate `431`.
The DoS window is bounded by the idle timeout, but the observable answer and timing contradict
the spec.

Correct behavior: as soon as the bytes read contain a complete header line over 8 KiB
(or an unterminated tail over 8 KiB), or more than 100 complete header lines, answer 431
and close.

References:

- src/docs/spec/stdlib/05_http.md §Lifecycle: "The request head may not exceed 64 KiB,
  100 header fields, or an 8 KiB line (`431 Request Header Fields Too Large`, answered as
  soon as the excess is seen, without waiting for the rest of the head)"

## Failing Reproduction

Server `/tmp/hardening/B04/srv` on 127.0.0.1:18090; client `/tmp/hardening/B04/py/rawc2.py`:

```
python3 rawc2.py longline_early   # "GET /echo HTTP/1.1\r\nX-L: " + 9000*"a" + "\r\n", then wait
python3 rawc2.py manyhdr_early    # request line + 101 "X-n: v\r\n" lines, no blank line, then wait
python3 rawc2.py bighead_early    # request line + 70000 bytes, no terminator
```

- Observed:
  ```
  === longline-no-terminator (10.5s) b'HTTP/1.1 408 Request Timeout\r\n...'
  === 101hdrs-no-terminator (10.5s) b'HTTP/1.1 408 Request Timeout\r\n...'
  === 70KB-no-terminator (0.5s) b'HTTP/1.1 431 Request Header Fields Too Large\r\n...'
  ```
- Expected: the first two answered `431` within ~0.5 s, like the third.

Contrast: with the terminator present, both caps answer 431 (`rawc.py longline`,
`manyhdrs` → 431 in 0.5 s); exactly 100 fields → 200.

## Root Cause

`src/codegen/builtins/http/helper_frame_advance.rs:__http_frameAdvance`: while
`headEnd < 0` it only tests `total > __HTTP_MAX_HEAD`. The field-count and line-length
caps are checked in `__http_requestHeaderMap`, which runs only once `\r\n\r\n` is found.
Track complete lines (count and longest) and the current unterminated line's length in
`__http_FrameState` during the pre-terminator scan.

## Goal

- The two repro cases get 431 without waiting for the idle timeout.

### Non-goals (must NOT change)

- 64 KiB head cap, 413/408 behavior, strict header parsing.

## Blast Radius

- `__http_frameAdvance` (shared by the TCP and TLS read loops): fixed for both.

## Cause (coordinator, bug-staging-39)

Rule (spec Lifecycle): each head cap (64 KiB head, 100 fields, 8 KiB line) is answered 431 as soon as the excess
is seen, without waiting for the terminator. It lives in the pre-terminator scan (`__http_frameAdvance`,
`__http_FrameState`), which only checks the 64 KiB total; the other two caps are checked only after
`\r\n\r\n`. The fix tracks complete-line count and length and the current unterminated line's length in the
frame state during the scan, and applies all three caps there, so the post-terminator header map no longer needs
its own copies of the checks (delete them if the scan now covers them).

## Fix (bug-staging-39)

- `__http_FrameState` gains `lineStart` (start of the current, unterminated head line) and `fields` (header
  fields counted so far); `__http_frameStart` seeds both with 0.
- `__http_frameAdvance` walks the head's complete lines on every read — up to the last header's CRLF once the
  terminator is found — and answers 431 for a header line over `__HTTP_MAX_HEADER_LINE` or a field count over
  `__HTTP_MAX_HEADERS`; before the terminator it also checks the unterminated line's bytes so far (a trailing
  CR set aside). The request line (the line at offset 0) is not a header field, as before.
- Deleted, now unreachable: `__http_requestHeaderMap`'s two cap checks (`ErrMessageTooLarge`), the
  `ErrMessageTooLarge → 431` arms in `__http_frameAdvance` and `__http_buildResponse`.
- Spec `stdlib http` (Lifecycle caps) cites the scan; `.ai/net-tls.md` updated.

Tests: `rt_http_server_dos::line_and_field_caps_are_answered_before_the_terminator` (RED before: 408 after
10.5 s for the 9000-byte line) and `a_head_exactly_at_the_line_and_field_caps_is_served` (100 fields and an
8192-byte line still 200). The whole `rt_http_server_dos` binary passes (9), including the linear-time chunk test.

Expected golden movement (not regenerated): the six http-embedding `.ir` fixtures and `tests/byte-identity/http`
(ir + ncode sums), as for bug-865/866. Functions: `__http_frameAdvance`, `__http_frameStart`,
`__http_requestHeaderMap`, `__http_buildResponse`, record `__http_FrameState`.

Measured (`CARGO_TARGET_DIR=/tmp/bs39-b-target bash scripts/test-fast.sh --test rt_http_server_dos --artifact
http`, on top of 865/866): `rt_http_server_dos` 9 passed; the only reds are the same predicted set (`build_replay`
shards naming the six `.ir` fixtures; `artifact-http`'s `http_codegen_cover_rt` ir + five ncode sums).
