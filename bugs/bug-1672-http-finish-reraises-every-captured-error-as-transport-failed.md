# bug-1672: `http::read`/`finish` report every captured failure as "http stream transport failed" — the 64 MiB cap is documented as "response too large", a timeout says nothing about a deadline

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic text / spec drift)

Status: Open
Regression Test: tests/rt-behavior/http (suggested: a close-delimited body past 64 MiB, assert the message)
Found by: bug hunt 2026-11-11 (I)

`mfb spec stdlib http` §Response Size Cap: "exceeding it fails with `77050010` (\"response too
large\")". The code fails with code `77050010` and the message `http stream transport failed`.
The same fixed message is used for `ErrTimeout` (a 30 s read deadline), `ErrOutOfMemory`,
`ErrResourceClosed`, `ErrTlsFailed` and the rest, so `e.message` never says what happened —
an overflow is not a transport failure at all.

The single correct behavior: the cap raises with the message the spec gives ("response too
large"), and each other re-raised code carries a message naming its cause (e.g. "response read
timed out"), or the spec stops quoting a message.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. A python peer sends `HTTP/1.1 200 OK\r\n\r\n` and then
70 MiB of `x` (close-delimited); client `http::read(net::toUrl(url))` trapped and printed
`toString(e.code) & " " & e.message`:

```
http://127.0.0.1:64252/big -> ERR 77050010 http stream transport failed
```

(It also took 59.8 s to get there — bug-1662.)

## Root Cause

`src/codegen/builtins/http/func_finish.rs:__http_finish` re-raises each recorded `state.err` as
`FAIL error(<code>, "http stream transport failed")`; `func_pump.rs:__http_pump` records only
the code (`s.state.err = 77050010`), so the cause text is lost.

## Goal

- The repro prints `77050010 response too large`; the timeout path names the deadline.
