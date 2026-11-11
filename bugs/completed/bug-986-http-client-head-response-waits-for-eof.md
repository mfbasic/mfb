# bug-986: an http client HEAD request waits for the server to close when the response carries a non-zero Content-Length

Last updated: 2026-11-09
Effort: small (<1h) once the owner decides the API question below
Severity: LOW
Class: Correctness

Status: Fixed (bs40-agent-a)
Regression Test: `tests/net/rt_http_close_delimited_body.rs` — `head_response_with_content_length_completes_without_waiting_for_the_peer_to_close` (blocking `http::read(u, h, "head")`, peer sends `200` + `Content-Length: 5`, holds 6 s) and `head_response_completes_at_the_head_in_the_non_blocking_drive` (`startRead` with `"HEAD"`, `chunked` head, asserts `state.method = "HEAD"`)

## Cause (coordinator, bug-staging-40)

The rule: a response to a HEAD request has no body whatever its framing headers say (RFC 9112 §6.3 rule 1), the
same rule that already makes 1xx/204/304 bodyless. Today that rule lives in two places that each know only the
status: `__http_frameComplete` (`helper_frame_complete.rs`, the 1xx/204/304 arm) and `__http_decodeBody`
(`helper_decode_body.rs`, the 204/304 arm), and neither can see the method, because `__http_startExchange` drops it
after `__http_buildRequest`. The fix (owner decision): add `method` to the exported `http::PendingState`, have
`__http_startExchange` store the normalized verb, and make ONE predicate (status + method -> bodyless) that both
`__http_frameComplete` and the response decode use, replacing the two status-only arms. Delete: the duplicated
204/304 test in `__http_decodeBody` once it goes through the shared predicate. Spec (stdlib http) and the
`PendingState` descriptor/man page document the new field.

`http::read(url, headers, "HEAD")` (and a `startRead` stream driven to `done` with method
`"HEAD"`) does not finish when the response head arrives. It waits until the server closes
the connection, if the head carries a non-zero `Content-Length`. A response to HEAD has no
body regardless of its framing headers (RFC 9112 §6.3 rule 1), and servers routinely send the
`Content-Length` the matching GET would have. The result is correct (`bodylen=0`); only the
completion is late. Against a server that keeps the connection open, the client stalls.

**Correct behavior:** a response to a HEAD request is complete at the end of its head, like
1xx/204/304 (bug-858).

## Root cause

`__http_frameComplete` decides completion from the response head alone (bug-858 added the
1xx/204/304 arm). It cannot tell a HEAD response from a GET response with the same headers:
`http::PendingState` (the `Stream`'s `EXPORT` STATE record) holds only
`sentAll`/`closed`/`raw`/`err`, and `__http_startExchange` drops the `method` argument once
the request is built.

**Owner decision (2026-10-06): add a `method` field to the exported `http::PendingState`.**
`__http_startExchange` records the request's (normalized) method on the stream, and
`__http_frameComplete` treats a response to `HEAD` as complete at the end of its head, alongside the
1xx/204/304 arm (bug-858). The new field is public API: document it in the `http::PendingState`
descriptor and man page, and update the spec (stdlib http) in the same change.

Background (the question as filed): fixing this means recording the method (or a "bodyless" flag) on
the stream. Either add a field to the exported `http::PendingState` record, which is
user-visible API, or keep the flag somewhere that isn't exported. bs16-agent-d stopped here
because it is an API surface change beyond bug-858's doc.

## Failing Reproduction

Measured by the coordinator on 2026-10-06 with main at c6dd68acc
(`/tmp/main-dbg-target/release/mfb`), macOS aarch64.

```
mfb init h   # src/main.mfb:
IMPORT http
IMPORT net
IMPORT io
IMPORT os

FUNC main AS Integer
  LET u = net::toUrl("http://127.0.0.1:" & os::getEnv("P") & "/")
  LET h AS Map OF String TO String = Map OF String TO String {}
  LET r = http::read(u, h, "HEAD") TRAP(e)
    io::print("err " & e.message)
    RETURN 1
  END TRAP
  io::print("status=" & toString(r.status) & " bodylen=" & toString(len(r.body)))
  RETURN 0
END FUNC
```

The peer is a python server that sends the response bytes, then holds the socket 6 s before
closing (`/tmp/bs16-rev/b858/srv.py <response>`).

| response | elapsed | output |
|---|---|---|
| `HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n` | 6 s | `status=200 bodylen=0` |
| `HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n` (control) | 0 s | `status=200 bodylen=0` |

Expected: 0 s for both.

## Related

- Found by bs16-agent-d while fixing bug-858 (close-delimited bodies). Reproduced by the
  coordinator at main, so it predates bug-858's fix, which leaves the Content-Length arm
  unchanged.

## Fix

One predicate, `__http_bodylessResponse(status, method)` (`helper_bodyless_response.rs`): a reply to `HEAD`, or a
1xx/204/304 status. `__http_frameComplete(raw, method)` and `__http_decodeBody(status, method, ...)` both ask it;
their status-only arms (1xx/204/304 in frameComplete, 204/304 in decodeBody) are deleted. `http::PendingState`
gains `method AS String` (last field); `__http_startExchange` stores the normalized verb there, `__http_done` and
`__http_finish` pass `s.state.method` through (`__http_parseResponse(raw, method)`). Spec `stdlib http` "Body
Decoding" and "Non-Blocking Client", the `PendingState` descriptor, and the `done`/`read`/`startRead` prose updated.

One consequence of the single predicate: a 1xx final response now decodes to an empty body too (it was already
complete at the head; only bytes that shared the head's read used to reach `body`).

RED at the branch base: the blocking test took 6.19 s (the hold time) and the drive test failed to compile
(`TYPE_UNKNOWN_FIELD`, no `method`). GREEN after: all 7 tests in the binary pass.

### Goldens expected to move (not regenerated here)

Every program that imports `http` carries the helper section and the `PendingState` record, so its `.ir` moves
(new `method` field, new `__http_bodylessResponse` function, `frameComplete`/`decodeBody`/`parseResponse`
signatures, line shifts). Measured by `scripts/test-fast.sh` (build_replay shards):
`syntax/threads/func_thread_start_self_http_fanout`, `rt-behavior/packages/http-process-coexist-rt`,
`syntax/resources/resource-state-qualified-import-valid`, `rt-behavior/http/func_http_response_valid`,
`rt-behavior/http/http-tcp-transport-rt`, `syntax/http/http_async_stream_valid` (`.ir`), and
`byte-identity/http` (`.ir` + all five `.ncode`). Probably also (not covered by the fast tier, guess): the `.ast`
goldens of the same http fixtures and `tests/syntax/resources/resource-union-state-collection-*`,
`resource-state-unqualified-import-invalid`, `syntax/http/http_async_wrongarg_invalid`.
