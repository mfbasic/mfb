# bug-2190: a multipart part whose head holds a non-UTF-8 byte (a Latin-1 `filename`) is silently dropped from `http::Request.parts`

> **Cause (coordinator, phase 47).** `__http_addPart` decodes a part's head with `__http_bytesToText`, which returns "" for any invalid UTF-8, so one Latin-1 byte empties the head and the part is dropped silently. Decision (matches the client side, bug-1666): decode the part head with the same lenient rule `__http_headText` uses (UTF-8 when valid, else ISO-8859-1 per byte), sharing that helper, so the part is kept with its name and filename.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (data silently lost)

Status: Open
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
