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

Last updated: 2026-11-11
Effort: small (<1h) once reproduced
Severity: LOW
Class: Test flake (cause not found)

Status: Fixed (bug-staging-42, agent A)
Regression Test: `tests/net/rt_http_async_stream.rs` — `{async_finish,blocking_read}_after_peer_{fin,rst}_before_reply_is_connection_closed` (new), and the full-exchange test itself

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

## Resolution (bug-staging-42, agent A)

**Rule restored.** `__http_parseResponse` (`src/codegen/builtins/http/helper_parse_response.rs`) fails with
`ErrConnectionClosed` (literal `77070004`, so the declared-errors guard sees it; see bug-1480) when `raw` holds no
byte, before any head parsing. The dead `len(lines) = 0` "empty
response" branch is deleted (`strings::split("")` gives one line, so it never fired). `http::finish` now declares
`ErrConnectionClosed` (`read`/`write` already did) and its man prose says when it is raised; `mfb spec stdlib http`
"Response Parsing" states the rule.

**Test server.** `SERVER_PY` takes a per-run nonce (`common::unique_nonce`) and serves only `GET /<nonce> `; the
client requests that path (`MFB_HTTP_TEST_PATH`). Any other connection is closed and the server accepts again. A
mode argument adds `fin` (read the request, close) and `rst` (read the request, `SO_LINGER` 0, close).

**RED -> GREEN.** At the HEAD compiler the four new tests failed with `Error 7-705-0003 malformed status line`
(`cargo test --release --test rt_http_async_stream`: 2 passed, 4 failed); with the fix all 6 pass. The full-exchange
test passed 3 runs by name (`cargo test --release --test rt_http_async_stream --
async_stream_client_drives_a_full_exchange_over_the_union`). The flake's root cause under load is still not
measured; with the nonce a stranger connection can no longer take the reply, and a real close before the answer now
reports `ErrConnectionClosed`.

**Expected golden moves (not regenerated).** Every golden that carries the `http` package's code moves, because
`__http_parseResponse` changed (the empty-`raw` FAIL added, the dead branch removed, so later package lines shift)
and `http.finish` declares `ErrConnectionClosed`. Measured by `bash scripts/test-fast.sh --test rt_http_async_stream
--artifact http` (every other step green):
- `tests/byte-identity/http/http_codegen_cover_rt`: `.ir` and the five `.ncode` sha256 goldens (linux-aarch64,
  linux-riscv64, linux-x86_64, macos-aarch64, windows-x86_64).
- `.ir` goldens (build_replay shards 08/14/15/16/22): `syntax/resources/resource-state-qualified-import-valid`,
  `syntax/threads/func_thread_start_self_http_fanout`, `syntax/http/http_async_stream_valid`,
  `rt-behavior/http/func_http_response_valid`, `rt-behavior/http/http-tcp-transport-rt`,
  `rt-behavior/packages/http-process-coexist-rt`.
- Any other per-target native golden of a fixture that imports `http` (not run here; the full gate finds them).
