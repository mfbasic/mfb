# bug-1669: multipart parsing mangles parameters — a `;` inside a quoted `filename` truncates it, `boundary=` is matched as a substring of another parameter, and parameter names are case-sensitive

> **Cause (coordinator, phase 33).** Rule: RFC 2045/7578 MIME parameters: names are case-insensitive, a quoted-string value may contain `;`, and a parameter name is matched whole (`boundary=` never inside `xboundary=`).
> Place: `src/codegen/builtins/http/helper_disposition_param.rs:__http_dispositionParam` (`strings::split(disposition, ";")` then a case-sensitive `startsWith(param & "=")`) and `helper_multipart_boundary.rs:__http_multipartBoundary` (a substring search, case-sensitive).
> Fix: ONE small MIME-parameter parser (token, quoted-string with `\` escapes, case-insensitive names) used by both helpers, as the doc's Goal says; the three rows produce the expected values and the curl contrast row is unchanged.
> Deletes: the two private splitters.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed (bug-staging-52, agent B)
Regression Test: tests/net/rt_http_multipart_params.rs (raw multipart POSTs: the doc's three rows plus a quoted-pair escape, `name` never matching `filename`, and the quoted-`boundary` contrast)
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

## Resolution

Cause note confirmed. One parser, `__http_mimeParam(header, param)`
(`src/codegen/builtins/http/helper_mime_param.rs`), walks the field value after its leading
type: `;`-separated `name=value` parameters, the value a token (trimmed) or a quoted-string
(runs to its closing `"`, so `;` inside is data; quotes removed; a `\`-escaped character taken
literally). The name matches `param` case-insensitively and whole; the first match wins; an
absent parameter is `""` (as before). `__http_addPart` asks it for `name`/`filename`, and
`__http_parseRequest` for `boundary`. Deleted: `__http_dispositionParam` and
`__http_multipartBoundary` (`grep -rn 'dispositionParam\|multipartBoundary' src` finds nothing
left; neither was cited by the spec).

Docs: `mfb spec stdlib http` (the request-parsing paragraph) states the parameter syntax;
`mfb man http handleRequest` (Parsing) says names match in any letter case and a quoted value
is taken whole.

Tests: `cargo test --release --test rt_http_multipart_params` RED at the bug-1666 commit (first
row: `parts=a(fn="x,ct=,len=2);`), GREEN with the fix (all 7 rows).
`scripts/test-fast.sh --test rt_http_multipart_params --artifact http`: fmt/check/build/skips/
release-mfb ok, the binary ok; `tests` red only on the 5 `build_replay` shards (the 6 fixtures
below), `artifact-http` red only on the 6 `http_codegen_cover_rt` goldens below (6840 other unit
tests pass). After that run the test's server loop was changed to stop on a `/stop` request
instead of counting calls (bug-1141: a foreign local connection can take a call), and the binary
was re-run by name, GREEN.

### Expected golden moves (coordinator regenerates)

Every http-importing program's `.ir` and the http `.ncode` sums: a new helper
(`#http_mimeParam`), two deleted ones (`#http_dispositionParam`, `#http_multipartBoundary`), the
call sites in `#http_addPart` and `#http_parseRequest`, and shifted embedded-source line
constants. Same set as bug-1661:

- `.ir`: `byte-identity/http/http_codegen_cover_rt`, `rt-behavior/http/func_http_response_valid`,
  `rt-behavior/http/http-tcp-transport-rt`, `rt-behavior/packages/http-process-coexist-rt`,
  `syntax/http/http_async_stream_valid`, `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`.
- `.ncodesum`: `byte-identity/http/http_codegen_cover_rt` on all five targets.
