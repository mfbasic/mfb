# bug-1670: `mfb man http server` / `serverSSL` still say an out-of-range port is "truncated modulo 65536"; it raises `ErrAddressInvalid` since bug-876 (plus a "a your own" typo in three pages)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift)

Status: Open
Regression Test: none (doc-only); render `mfb man http server` and `mfb man http serverSSL`
Found by: bug hunt 2026-11-11 (I)

bug-876 made the shared endpoint helper refuse a port outside `0..65535` with
`ErrAddressInvalid` (`mfb spec stdlib transports`: "a port … is not reduced to its low 16
bits, so 70000 does not reach port 4464"). The two http listener pages were not updated and
describe the old behavior in both the description and the `port` parameter row. The code is
right; the man text is wrong.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64:

```
FUNC plain(p AS Integer) AS String
  RES s AS tcp::Listener = http::server(p, "127.0.0.1")
  RETURN "http::server(" & toString(p) & ") bound " & toString(tcp::localAddress(s).port)
  TRAP(e)
    RETURN "http::server(" & toString(p) & ") ERR " & toString(e.code)
  END TRAP
END FUNC
' secure(p): the same with http::serverSSL(p, "cert.pem", "key.pem", "127.0.0.1")
```

```
http::server(70000) ERR 77070001
http::server(-1) ERR 77070001
http::serverSSL(70000) ERR 77070001
```

`mfb man http server`: "Only the low 16 bits of port reach the socket: the value is written into
the two sin_port bytes of the resolved address, so a port outside 0..65535 is truncated modulo
65536 rather than rejected." Parameter row: "Only the low 16 bits are used (values outside
`0..65535` truncate modulo 65536)." `mfb man http serverSSL` has the same two sentences.

Typo in the same pages: "Drive it with a your own `DO`/`LOOP`" (`func_server.rs`,
`func_server_ssl.rs`) and "meant to be driven from a your own `DO`/`LOOP`"
(`func_handle_request.rs`).

## Root Cause

`src/codegen/builtins/http/func_server.rs` `DESC` and its `port` `super::req(...)` text;
`src/codegen/builtins/http/func_server_ssl.rs` likewise (grep `modulo 65536`).

## Goal

- Both pages say a port outside `0..65535` raises `ErrAddressInvalid` (already in their Errors
  tables) and drop the low-16-bits sentences; the three "a your own" become "your own".
