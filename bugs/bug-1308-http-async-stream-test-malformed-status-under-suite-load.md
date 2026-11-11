# bug-1308: `rt_http_async_stream`'s full-exchange test fails with "malformed status line" under full-suite load

## Cause (coordinator, bug-staging-42)

**Rule:** a response stream that ends before any status-line byte arrives is a closed connection
(`ErrConnectionClosed`), never a format error; and a test server serves only its own client.
**Where:** `__http_parseResponse` (`src/codegen/builtins/http/helper_parse_response.rs`) receives `raw = ""` from
`__http_readNet` (`closed=TRUE`, reads 0 bytes, on FIN and on RST alike) and calls `__http_parseStatusLine`,
which raises 7-705-0003. The `len(lines) = 0` "empty response" branch is dead (`split("")` gives one line).
Test side: `SERVER_PY` in `tests/net/rt_http_async_stream.rs` serves the first `GET` it accepts (bug-1240/1290/1303 class).
**Fix changes:** `__http_parseResponse` (or `__http_finish`) raises `ErrConnectionClosed` for an empty `raw`; the
members that can now raise it declare it, and the http spec/man say so (coordinator ruling: a peer that closes
before answering is a closed connection). The test's server serves only `GET /<per-run nonce>` and keeps accepting
past any other connection. **Deletes:** the dead `len(lines) = 0` branch.
**Verify:** a server that reads the request and closes (FIN and SO_LINGER-0 RST) gives `ErrConnectionClosed`.

Last updated: 2026-11-09
Effort: small (<1h) once reproduced
Severity: LOW
Class: Test flake (cause not found)

Status: Open
Regression Test: the test itself, `tests/net/rt_http_async_stream.rs:async_stream_client_drives_a_full_exchange_over_the_union`

## Measured

- Full suite at 3151f99849 (2026-11-09 18:02): the one failure in 423 binaries. The client exited 255 with
  `Error 7-705-0003 malformed status line` at `builtins/http.mfb:421:10`; its stdout was empty.
- The same test failed the same way at fbaaa75928 (2026-11-08), when the server used a fixed port. The coordinator
  then moved it to an ephemeral port that the server reports (`READY <port>`). Since then it passed in 9 full-suite
  runs (`grep 'async_stream_client_drives_a_full_exchange_over_the_union \.\.\.' ~/.cache/mfb-full-suite/runs/*.log`)
  and failed in this one.
- Run alone 15 times with the 3151f99849 build (`rt_http_async_stream-a9d0014c9d6f0537
  async_stream_client_drives_a_full_exchange_over_the_union`): 15 passed.

So it fails only under the full suite's load, and an ephemeral port did not cure it.

## What is known / hypotheses (not measured)

- The test's python server accepts in a loop. It CLOSES any connection whose first head is not a `GET`, and it
  serves the first `GET` and then exits. A "malformed status line" means the client's `finish` parsed a head that
  is not `HTTP/1.x ...`. That happens with an empty raw buffer: the connection closed or reset before any byte
  arrived. A partial or foreign head would do it too.
- Hypothesis A: another test's loopback port probe (the bug-1240/1290/1303 class: "pick a free port, then connect")
  lands on this server's ephemeral port. Either it is served in place of the client, so the server exits and the
  client is reset, or it is closed while the client is queued behind it.
- Hypothesis B: a real race in the async client (`http::startRead`/`pump`/`done`/`finish`) under CPU starvation.
  `done` reports TRUE on `state.closed` with nothing read, and `finish` then reports the empty head as
  malformed instead of as a connection error.

## Next step

Make the test diagnosable before fixing anything. The server logs every accepted connection (peer port, first
bytes, served or closed) to a file, and the test prints that file on failure. Then reproduce under load (the full
suite, or the test in a loop beside `scripts/test-fast.sh`). If B holds, an empty response is a connection error
(`ErrConnectionClosed`), not `ErrInvalidFormat` "malformed status line". That is a contract question for the http
spec.
