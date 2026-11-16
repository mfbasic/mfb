# bug-1669: multipart parsing mangles parameters — a `;` inside a quoted `filename` truncates it, `boundary=` is matched as a substring of another parameter, and parameter names are case-sensitive

> **Cause (coordinator, phase 33).** Rule: RFC 2045/7578 MIME parameters: names are case-insensitive, a quoted-string value may contain `;`, and a parameter name is matched whole (`boundary=` never inside `xboundary=`).
> Place: `src/codegen/builtins/http/helper_disposition_param.rs:__http_dispositionParam` (`strings::split(disposition, ";")` then a case-sensitive `startsWith(param & "=")`) and `helper_multipart_boundary.rs:__http_multipartBoundary` (a substring search, case-sensitive).
> Fix: ONE small MIME-parameter parser (token, quoted-string with `\` escapes, case-insensitive names) used by both helpers, as the doc's Goal says; the three rows produce the expected values and the curl contrast row is unchanged.
> Deletes: the two private splitters.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Open
Regression Test: tests/rt-behavior/http/http_server_loopback (suggested: three multipart POSTs, one per defect)
Found by: bug hunt 2026-11-11 (I)

`http::Request.parts` is built from a `multipart/form-data` body with string splitting that
ignores MIME parameter syntax:

1. `Content-Disposition: form-data; filename="x;y.txt"; name="a"` → part `a` with
   `filename = "\"x"` (the quoted string is split at its `;`, and the opening quote is kept).
   A browser uploading a file whose name contains `;` sends exactly this.
2. `Content-Type: multipart/form-data; xboundary=YY; boundary=XX` → the boundary is taken
   from `xboundary=` (`YY`), so `parts` is empty.
3. `BOUNDARY=XX` in the content type, or `NAME="a"` in the disposition → not recognized,
   `parts` empty. MIME parameter names are case-insensitive.

The single correct behavior: parameters are parsed as `;`-separated `name=value` pairs where
`value` is a token or a quoted-string (a `;` inside quotes is data, the quotes are removed,
`\"` unescaped), and parameter names match case-insensitively — so (1) yields
`filename = "x;y.txt"`, (2) boundary `XX`, (3) part `a`.

References:

- RFC 7578 §4.2 (Content-Disposition `name`/`filename` parameters), RFC 2045 §5.1 (parameter
  names case-insensitive; `value := token / quoted-string`), RFC 2046 §5.1.1 (boundary).
- `mfb man http types` (`RequestPart.filename`: "The filename from Content-Disposition").

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, the echo server from bug-1668 (prints
`parts=name(fn=…,ct=…,len=…);`). Python POSTs with an exact `Content-Length`:

```
CT: multipart/form-data; boundary=XX
  --XX\r\nContent-Disposition: form-data; filename="x;y.txt"; name="a"\r\n\r\nv1\r\n--XX--
  → parts=a(fn="x,ct=,len=2);                          expected fn=x;y.txt
CT: multipart/form-data; xboundary=YY; boundary=XX   (body as above with name="a")
  → parts=                                             expected a(...)
CT: multipart/form-data; BOUNDARY=XX                 → parts=
disposition `form-data; NAME="a"`                    → parts=
```

Contrast (correct): `curl -F a=1 -F file=@f.bin;type=application/x-foo` →
`parts=a(fn=,ct=,len=1);file(fn=f.bin,ct=application/x-foo,len=16);`; `boundary="XX"; charset=utf-8` works.

## Root Cause

- `src/codegen/builtins/http/helper_disposition_param.rs:__http_dispositionParam` —
  `strings::split(disposition, ";")`, then `startsWith(param & "=")` (case-sensitive).
- `helper_multipart_boundary.rs:__http_multipartBoundary` — `__http_indexOf(ctype, "boundary=")`,
  a substring search, case-sensitive.

## Goal

- One small MIME-parameter parser used by both helpers; the three rows produce the expected
  values; the curl contrast is unchanged.
