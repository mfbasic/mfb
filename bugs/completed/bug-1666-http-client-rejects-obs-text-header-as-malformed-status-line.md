# bug-1666: a response header carrying a non-UTF-8 byte (RFC `obs-text`, e.g. Latin-1 `é`) fails `http::read` with "malformed status line"

> **Cause (coordinator, phase 33).** Rule: the response head is bytes until decoded field by field; one non-UTF-8 byte in a header value (RFC 9110 `obs-text`) must not fail the status line (the doc's Goal says how the spec states the decoded value).
> Place: `src/codegen/builtins/http/helper_bytes_to_text.rs:__http_bytesToText` returns `""` for any invalid UTF-8; `helper_parse_response.rs:__http_parseResponse` decodes the WHOLE head with it, `helper_parse_status_line.rs:__http_parseStatusLine` then sees `""`; `helper_frame_complete.rs:__http_frameComplete` also returns TRUE on `headStr = ""`.
> Fix: decode the head so an invalid byte affects only the field value that holds it (the doc's Goal fixes the defined value: follow it), in `__http_parseResponse`/the head decode, and make `__http_frameComplete` find the head end on bytes, not on the decoded string (so a body that follows is still read). Update `mfb spec stdlib http` as the Goal asks.
> Deletes: the `headStr = ""` completion shortcut.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid response rejected, misleading error)

Status: Fixed (bug-staging-52, agent B)
Regression Test: tests/net/rt_http_client_obs_text_header.rs (raw-socket peers: Latin-1 value in one write; head then body in two writes through the drive; a UTF-8 line next to a Latin-1 line; a Latin-1 byte inside a skipped `103` head)
Found by: bug hunt 2026-11-11 (I)

RFC 9110 §5.5 allows `obs-text` (bytes 0x80–0xFF) in a field value, and real servers send
Latin-1 in headers such as `Content-Disposition: attachment; filename=café.txt` or a custom
`X-` header. When any header byte is not valid UTF-8, the client decodes the *whole head* to
`""` and then reports the empty first line as `77050003 malformed status line` — the status
line is fine; a header value elsewhere is the cause. The documented client parser is
"lenient" (`mfb spec stdlib http` §Request parsing: "The client-side response parser stays
lenient"), yet one byte in one header sinks the whole response.

The single correct behavior: the status line and the other headers parse; the offending value
is kept in some lossless or documented form (e.g. each byte 0x80–0xFF mapped to U+0080–U+00FF,
the Latin-1 reading browsers and Node apply), or — if the contract is to reject — the error
names the header (`invalid header encoding`), not the status line.

References:

- RFC 9110 §5.5 `field-value = *field-content`, `obs-text = %x80-FF`.
- `mfb spec stdlib http` §Header Model / §Request parsing (client lenient).
- Compared: node 24.12 `http.get` on the same bytes → `status 200 body 5 complete true`;
  curl 8.7.1 → `200`, body `hello`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, `oneshot.py` peer and probe from bug-1660:

```
peer: HTTP/1.1 200 OK\r\nX-Name: caf\xe9\r\nContent-Length: 5\r\n\r\nhello
mfb:  ERR 77050003 malformed status line
```

Contrast: the same header as UTF-8 (`caf\xc3\xa9`) parses — `x-name=café`, body 5 bytes.

## Root Cause

`src/codegen/builtins/http/helper_bytes_to_text.rs:__http_bytesToText` returns `""` for any
invalid UTF-8; `helper_parse_response.rs:__http_parseResponse` decodes the whole head with
it, and `helper_parse_status_line.rs:__http_parseStatusLine` sees `""` (no space) →
"malformed status line". `helper_frame_complete.rs:__http_frameComplete` also returns TRUE
on `headStr = ""`, so the read stops at the head even when a body is still coming.

## Goal

- The repro returns `200`, body `hello`, and a defined value for `x-name`; the spec states how
  a non-UTF-8 header byte is represented.
- `__http_frameComplete` frames such a response by its `Content-Length` like any other.

## Resolution

Cause note confirmed: `__http_bytesToText` returned `""` for the whole head and
`__http_frameComplete`'s `headStr = ""` shortcut reported the frame complete at the head, so even
a body still in flight was cut off (the drive row failed the same way, `77050003`).

The client's response head is now decoded LINE BY LINE by `__http_headText`
(`src/codegen/builtins/http/helper_head_text.rs`), each line by `__http_lineText`
(`helper_line_text.rs`): a line that is valid UTF-8 decodes as UTF-8 (unchanged); any other line
decodes as ISO-8859-1, each byte `0x00..0xFF` the scalar `U+0000..U+00FF`. That is the defined
value: the doc's lossless Latin-1 reading (browsers, Node), applied only to the line that holds
the byte, so the doc's UTF-8 contrast (`caf\xc3\xa9` → `café`) is unchanged and `caf\xe9` also
reads `café` (U+00E9). `__http_frameComplete`, `__http_finalHeadStart` (bug-1661's walk) and
`__http_parseResponse` all use it; the head end was and is found on bytes. Deleted: the
`headStr = ""` completion shortcut (with the per-line decode a non-empty head never decodes to
`""`; an empty head now waits for the close and fails in the parse like any malformed one).

The server's request-head decode (`__http_frameAdvance`, strict, a non-UTF-8 head is a `400`) is
not touched. Its multipart sibling, which silently drops a part whose head holds a non-UTF-8
byte, is filed as bug-2190 (measured there).

Docs: `mfb spec stdlib http` §Response Parsing states the decode; `mfb man http read` says a
non-UTF-8 header value reads as Latin-1, one character per byte.

Tests: `cargo test --release --test rt_http_client_obs_text_header` RED at the bug-1664 commit
(4/4 `err 77050003 malformed status line`), GREEN with the fix (4/4);
`rt_http_client_interim_response` re-run by name, 4/4 GREEN (the walk now decodes with the new
helper). `scripts/test-fast.sh --test rt_http_client_obs_text_header --artifact http`:
fmt/check/build/skips/release-mfb ok, the binary 4/4 ok; `tests` red only on the 5 `build_replay`
shards (the 6 fixtures below), `artifact-http` red only on the 6 `http_codegen_cover_rt` goldens
below (6840 other unit tests pass).

### Expected golden moves (coordinator regenerates)

Every http-importing program's `.ir` and the http `.ncode` sums: two new helpers
(`#http_headText`, `#http_lineText`), the decode call in `#http_frameComplete`,
`#http_finalHeadStart` and `#http_parseResponse`, the deleted `headStr = ""` branch, and shifted
embedded-source line constants (edited comments). Same set as bug-1661:

- `.ir`: `byte-identity/http/http_codegen_cover_rt`, `rt-behavior/http/func_http_response_valid`,
  `rt-behavior/http/http-tcp-transport-rt`, `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`.
- `.ncodesum`: `byte-identity/http/http_codegen_cover_rt` on all five targets.
