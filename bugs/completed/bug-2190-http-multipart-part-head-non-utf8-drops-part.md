# bug-2190: a multipart part whose head holds a non-UTF-8 byte (a Latin-1 `filename`) is silently dropped from `http::Request.parts`

> **Cause (coordinator, phase 47).** `__http_addPart` decodes a part's head with `__http_bytesToText`, which returns "" for any invalid UTF-8, so one Latin-1 byte empties the head and the part is dropped silently. Decision (matches the client side, bug-1666): decode the part head with the same lenient rule `__http_headText` uses (UTF-8 when valid, else ISO-8859-1 per byte), sharing that helper, so the part is kept with its name and filename.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (data silently lost)

Status: Fixed (bug-staging-66)
Regression Test: (proposed) tests/net: a multipart POST whose part `filename` carries the single byte `0xE9`
Found by: bug-1666 fix (bug-staging-52, agent B), probing the sibling head decode

`__http_addPart` (`src/codegen/builtins/http/helper_add_part.rs`) decodes a part's head with
`__http_bytesToText`, which returns `""` for any invalid UTF-8. One non-UTF-8 byte anywhere in
the part head (RFC 9110 §5.5 `obs-text`, e.g. a Latin-1 `filename="caf\xE9.txt"`) therefore
empties the whole head: `name` reads as `""` and the part is dropped without an error. The
request itself is answered normally, so the handler simply never sees the upload.

This is the server-side twin of bug-1666 (the client's response head), which now decodes a head
line by line (`__http_headText`: UTF-8 when valid, else ISO-8859-1 per byte). Whether a part head
should get the same lenient decode, or the request should be refused (`400`) like a non-UTF-8
request head is today (`__http_frameAdvance`), is the decision this bug needs; silently dropping
the part is wrong under either rule.

## Failing Reproduction

mfb at bs52-agent-b after bug-1664 (71f14994c6), macOS aarch64, built with
`target/release/mfb build --debug -O0 /tmp/bs52b-probe2190`. Server: one route that prints
`parts=<name>(fn=<filename>,len=<n>);` for each part, served by `http::handleRequest`. Client:
`python3 -I /tmp/bs52b-probe2190/py/client.py /tmp/bs52b-probe2190/build/probe2190.out`, POSTing
`Content-Type: multipart/form-data; boundary=XX` with one part
`Content-Disposition: form-data; name="a"; filename="<fn>"`:

| `<fn>` bytes | response body |
| --- | --- |
| `caf\xc3\xa9.txt` (UTF-8) | `parts=a(fn=café.txt,len=2);` |
| `caf\xe9.txt` (Latin-1) | `parts=` (the part is gone) |

## Goal

- The Latin-1 row either yields part `a` with a defined `filename`, or the request is refused
  with a status, never a silently missing part. The owner picks the rule; the spec
  (`mfb spec stdlib http` §multipart) states it.

## Fix (bug-staging-66, agent B)

The Cause note's decision, as written: `__http_addPart` decodes the part head (`partRaw[0:CRLF CRLF)`) with
`__http_headText` (UTF-8 per line when valid, else ISO-8859-1 per byte), the helper the client's response head
already uses, instead of `__http_bytesToText` (which returned `""` for any invalid UTF-8). One line in
`helper_add_part.rs`; `__http_bytesToText` keeps its other callers (`__http_frameAdvance`, `__http_parseRequest`,
chunk-size lines), so a non-UTF-8 REQUEST head is still a `400`.

Test: `tests/net/rt_http_multipart_params.rs::a_part_head_with_a_non_utf8_byte_is_kept` (Latin-1 `filename`,
Latin-1 `name`, a Latin-1 byte on a non-`Content-Disposition` line, and the UTF-8 contrast). RED at HEAD
(`parts=` for the three Latin-1 cases), GREEN after: `cargo test --release --test rt_http_multipart_params`
-> 2 passed.

Spec: `mfb spec stdlib http` § Request parsing states the rule.

Goldens expected to move (measured with `scripts/artifact-gate.sh target/release/mfb http`: 6 of 7 goldens differ):
`tests/byte-identity/http/http_codegen_cover_rt.ir` and the five native `.ncode` sums. The `.ir` diff is exactly one
line (`diff` of the regenerated dump against the golden, 2 differing lines): in `#http_addPart` the `headStr` bind's
call target `#http_bytesToText` becomes `#http_headText`. Every other fixture that imports `http` carries the same
one-line `.ir` change and a moved `.ncode` sum for the same function (not enumerated; the coordinator regenerates).
No line numbers shift (the edit is in place).

Measured by `bash scripts/test-fast.sh --test rt_http_multipart_params --accept http_server_loopback`: accept ok, and
the one red step is `tests` (`build_replay`, 6 shards), listing exactly these six `.ir` goldens as differing:
`rt-behavior/http/func_http_response_valid`, `rt-behavior/http/http-tcp-transport-rt`,
`syntax/http/http_async_stream_valid`, `rt-behavior/packages/http-process-coexist-rt`,
`syntax/resources/resource-state-qualified-import-valid`, `syntax/threads/func_thread_start_self_http_fanout`
(plus `byte-identity/http/http_codegen_cover_rt` and the `.ncode` sums of every http-importing fixture). All 6921
other unit tests pass.
