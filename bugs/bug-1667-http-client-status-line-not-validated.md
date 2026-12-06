> **Cause (coordinator, phase 53).** `http/helper_parse_status_line.rs:__http_parseStatusLine` only requires an `HTTP/` prefix and digits (no length, range or version-shape check), and `__http_parseResponse` splits only on CRLF. Fix: the status line grammar of the spec (version token shape, three-digit status in range), and one rule for a bare-LF response; the documented error for a malformed response.

# bug-1667: the http client accepts any status line — status `99999`, `0`, `20`, an empty version — and turns a bare-LF response into a reason phrase holding the whole message

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Open
Regression Test: tests/rt-behavior/http/http-client-status-line-invalid (suggested)
Found by: bug hunt 2026-11-11 (I)

`__http_parseStatusLine` requires only that the first token start with `HTTP/` and that the
second be base-10 digits:

- `HTTP/1.1 99999 X`, `HTTP/1.1 0 Zero`, `HTTP/1.1 20 X` return `status` 99999 / 0 / 20;
  `HTTP/1.1 0200 OK` returns 200.
- `HTTP/ 200 OK` returns `httpVersion = ""` (`mfb man http types`: "The HTTP version from the
  status line, \"1.0\" or \"1.1\"").
- A response framed with bare LF (`HTTP/1.1 200 OK\nContent-Length: 5\n\nhello`, which RFC 9112
  §2.2 lets a recipient accept) has no `CRLF CRLF`, so the whole message becomes the head and
  `reason` is `"OK\nContent-Length: 5\n\nhello"`, headers empty, body empty, `ok = TRUE`.

The single correct behavior: a status that is not exactly three digits (RFC 9110 §15:
`status-code = 3DIGIT`) or a version that is not `DIGIT "." DIGIT` raises `ErrInvalidFormat`,
and a reason phrase never contains LF — either bare-LF framing is recognized (as curl does)
or it is `ErrInvalidFormat` (as node does).

References:

- RFC 9112 §4 (`status-line = HTTP-version SP status-code SP [ reason-phrase ]`), §2.2.
- `mfb spec stdlib http` §Response Parsing (status-line grammar; "Status digits are parsed in
  base 10; any non-digit fails").
- Compared on the same bytes: node 24.12 → `HPE_INVALID_STATUS` for 99999 and 20,
  `HPE_CR_EXPECTED` for bare LF; curl 8.7.1 → `200`, body `hello` for bare LF.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, `oneshot.py` peer; probe prints
`status reason=[…] version=[…] ok=… headers=<count> body=<n> bytes`:

```
HTTP/1.1 99999 X\r\nContent-Length: 5\r\n\r\nhello → 99999 reason=[X] version=[1.1] ok=FALSE headers=1 body=5 bytes
HTTP/1.1 20 X\r\n…                               → 20 reason=[X] version=[1.1] ok=FALSE headers=1 body=5 bytes
HTTP/ 200 OK\r\n…                                → 200 reason=[OK] version=[] ok=TRUE headers=1 body=5 bytes
HTTP/1.1 200 OK\nContent-Length: 5\n\nhello      → 200 reason=[OK
Content-Length: 5

hello] version=[1.1] ok=TRUE headers=0 body=0 bytes
```

## Root Cause

`src/codegen/builtins/http/helper_parse_status_line.rs:__http_parseStatusLine` (no length or
range check on the status, no version shape check); `helper_dec_to_int.rs:__http_decToInt`
accepts any digit run; `helper_parse_response.rs:__http_parseResponse` splits only on CRLF.

## Goal

- The four rows raise `ErrInvalidFormat` (bare LF: or parse correctly — decide and document).
- `HTTP/1.0`/`HTTP/1.1` 3-digit responses unchanged.
