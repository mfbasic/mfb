# bug-1666: a response header carrying a non-UTF-8 byte (RFC `obs-text`, e.g. Latin-1 `é`) fails `http::read` with "malformed status line"

> **Cause (coordinator, phase 33).** Rule: the response head is bytes until decoded field by field; one non-UTF-8 byte in a header value (RFC 9110 `obs-text`) must not fail the status line (the doc's Goal says how the spec states the decoded value).
> Place: `src/codegen/builtins/http/helper_bytes_to_text.rs:__http_bytesToText` returns `""` for any invalid UTF-8; `helper_parse_response.rs:__http_parseResponse` decodes the WHOLE head with it, `helper_parse_status_line.rs:__http_parseStatusLine` then sees `""`; `helper_frame_complete.rs:__http_frameComplete` also returns TRUE on `headStr = ""`.
> Fix: decode the head so an invalid byte affects only the field value that holds it (the doc's Goal fixes the defined value: follow it), in `__http_parseResponse`/the head decode, and make `__http_frameComplete` find the head end on bytes, not on the decoded string (so a body that follows is still read). Update `mfb spec stdlib http` as the Goal asks.
> Deletes: the `headStr = ""` completion shortcut.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid response rejected, misleading error)

Status: Open
Regression Test: tests/rt-behavior/http/http-client-obs-text-header-valid (suggested)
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
