# bug-1671: the http client rewrites a lone `%` in the path/query as `%25`; `mfb man http read` says only space, DEL and non-ASCII are encoded "matching Node's new URL(...)"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (code vs man drift)

Status: Open
Regression Test: tests/rt-behavior/http/http-tcp-transport-rt (suggested: log the request target for `/a%zz` and `/a%`)
Found by: bug hunt 2026-11-11 (I)

`mfb man http read`: "A space, DEL (0x7F), or any non-ASCII byte in the path/query is
percent-encoded first (matching Node's new URL(...).pathname + search) … An escape already
present (% plus two hex digits) is kept as-is, never double-encoded; every other byte … is
unchanged." The code also turns a `%` that does not start a valid escape into `%25`, so the
request target differs from both the man text and Node, and the server sees a different path
(`/r1/%41%zz` arrives as `/r1/%41%25zz`; the built-in server's `net::percentDecode` then
yields `/r1/A%zz`, where the unencoded target would have failed strict decoding and fallen
back to the raw text — guess from `mfb man http handleRequest` §Parsing, not measured).

The single correct behavior (man and Node agree): a `%` not followed by two hex digits is sent
unchanged. Alternatively, if `%25` is the intended policy (it is arguably safer), the man page
must say so and drop the "matching Node" claim — owner's call; recommended: follow the man.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. `http::read(net::toUrl("http://user:pw@127.0.0.1:" & p & "/r1/ü/%41%zz/\\x"), e, "get")`
against a python server logging the raw request:

```
GET /r1/%C3%BC/%41%25zz//x HTTP/1.1
```

node 24.12: `new URL("http://h/a%zz").pathname` → `/a%zz`; `new URL("http://h/a%")` → `/a%`;
`new URL("http://h/a b?q=%zz%")` → `/a%20b?q=%zz%`.

## Root Cause

`src/codegen/builtins/http/helper_percent_encode_target.rs:__http_percentEncodeTarget` — the
`ELSEIF c = "%" THEN out = out & "%25"` arm.

## Goal

- The logged target is `/r1/%C3%BC/%41%zz//x`, or the man page documents `%25`.
