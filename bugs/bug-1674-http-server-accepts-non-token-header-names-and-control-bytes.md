# bug-1674: the http server's "strict" header parse accepts non-token field names (`Transfer-Encoding\x0b`, `X Transfer-Encoding`, `\x00…`) and NUL / bare CR / control bytes in values

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Security (request-smuggling hardening gap)

Status: Open
Regression Test: tests/rt_http_server_dos.rs or a new tests/rt-behavior/http/http-server-header-token-invalid (each row → 400)
Found by: bug hunt 2026-11-11 (I)

bug-506 made the server's header block strict "because every permissive choice here is a
request-smuggling primitive against a front end that chose differently", but the parse checks
only obs-fold, SP/HTAB before the colon, a missing colon, and duplicate `Content-Length`. It
never checks that the field name is an RFC 9110 `token`, nor that the value is free of NUL,
bare CR and other control bytes. So:

- `Content-Length: 5` + `Transfer-Encoding\x0b: chunked` is accepted as a Content-Length
  request (the `\x0b` header is just an unknown field `transfer-encoding\x0b`). A front end
  that strips or tolerates the `\x0b` (a known desync family) frames the same bytes as chunked
  — exactly the CL/TE disagreement the "Content-Length with Transfer-Encoding → 400" rule
  exists to prevent. `\x0c`, a leading `\x00`, and `X Transfer-Encoding` behave the same.
- `Foo Bar: x`, `Foo\x01: v` are accepted as field names; `Foo: a\x00b`, `Foo: a\rb` (bare CR),
  `Foo: a\x7fb` are accepted as values and handed to the handler verbatim.

The single correct behavior: a field name that is not a non-empty `token`, or a value that
contains NUL, CR, LF or any other control byte except HTAB (RFC 9110 §5.5; RFC 9112 §2.2 for
bare CR), is answered `400 Bad Request` — what llhttp (node 24.12) does for every row.

References:

- RFC 9110 §5.1 (`field-name = token`), §5.5 (field values: "a recipient … MUST either reject
  the message or replace each of those characters with SP" for CR/LF/NUL); RFC 9112 §2.2
  (bare CR MUST be treated as invalid or replaced).
- `mfb man http handleRequest` §Parsing ("the header block is parsed strictly so it can never be
  read two ways"); `mfb spec stdlib http` §Request parsing.
- bug-506 (completed), bug-980 (open; chunk grammar to llhttp strictness, owner decision
  "match Node's (llhttp's) strictness").

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. The echo server from bug-1668 (`/` route prints
`headers=` and `bodylen=`); raw bytes from a python socket:

```
POST / HTTP/1.1\r\nContent-Length: 5\r\nTransfer-Encoding\x0b: chunked\r\n\r\nhello
  → HTTP/1.1 200 OK  headers=content-length=5;transfer-encoding\x0b=chunked;  bodylen=5
…Transfer-Encoding\x0c: chunked…   → 200 OK  bodylen=5
…X Transfer-Encoding: chunked…     → 200 OK  bodylen=5
…\x00Transfer-Encoding: chunked…   → 200 OK  bodylen=5
GET / HTTP/1.1\r\nFoo Bar: x\r\n\r\n   → 200 OK  headers=foo bar=x;
GET / HTTP/1.1\r\nFoo: a\x00b\r\n\r\n  → 200 OK  headers=foo=a\x00b;
GET / HTTP/1.1\r\nFoo: a\rb\r\n\r\n    → 200 OK  headers=foo=a\rb;
GET / HTTP/1.1\r\nFoo: a\x7fb\r\n\r\n  → 200 OK
GET / HTTP/1.1\r\nFoo\x01: v\r\n\r\n   → 200 OK  headers=foo\x01=v;
```

node 24.12 `http.createServer` on the first, `Foo Bar`, `a\x00b` and `Foo\x01` rows:
`HTTP/1.1 400 Bad Request` each.

## Root Cause

`src/codegen/builtins/http/helper_request_header_map.rs:__http_requestHeaderMap` — after the
colon/obs-fold/trailing-whitespace checks it lowercases `rawName` and trims the value with no
character-class validation of either.

## Goal

- Every row above → `400`; the bug-506 rows and well-formed requests unchanged.
- `mfb man http handleRequest` §Parsing and the spec list the token / field-value rule.

## Blast Radius

- `__http_requestHeaderMap` is the only server-side header parser (used by `__http_frameAdvance`
  and `__http_parseRequest`) — fixed here.
- Client parser `__http_headerMapFromHead` is lenient by design (spec) — out of scope.
- Request line (bug-1668) and multipart part headers (`__http_partHeader`, bug-1669) are
  separate.
