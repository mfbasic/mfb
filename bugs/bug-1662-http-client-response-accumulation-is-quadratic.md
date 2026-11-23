# bug-1662: the http client's response accumulation is O(n²) — a 32 MiB download takes ~13 s on loopback (curl: 0.04 s); `PendingState.method` sits after `raw`

> **Cause (coordinator, phase 49).** `PendingState` (`src/codegen/builtins/http/mod.rs`) declares `method` after `raw`, which turns off bug-430's in-place `collections::append` of `raw` in `__http_pump`, so each read copies the whole response (O(n²)); chunked completion also rescans the framing from the start (`__http_chunkedComplete`) where the server keeps a resume cursor. Fix: restore the layout condition for the in-place append (the field order or the condition itself, as bug-430 documents) and give the client's chunked scan the server's resume cursor. Pure performance fix: the compiler's output must stay byte-identical (artifact gate 0 diffs) EXCEPT where the Cause note says a golden is expected to move; measure scaling by doubling N (not absolute seconds) with a RED test that fails before and passes after; no size cut-offs.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (super-linear performance; effectively a hang near the 64 MiB cap)

Status: Open
Regression Test: tests/runtime/rt_res_state_inplace_mutation.rs (suggested: assert `__http_pump`'s `s.state.raw` append takes `append_inplace_realloc`), plus a timing pin in tests/rt_http_* for a 32 MiB body
Found by: bug hunt 2026-11-11 (I)

Every `http::pump` appends the bytes it read to `s.state.raw`. bug-430 made that append
in-place only when the collection is the **last inlined field** of the STATE record.
bug-986 (92ef6d5991) added `method AS String` to `http::PendingState` *after* `raw`, so `raw`
is no longer last and every 64 KiB read copies the whole accumulated buffer. Response time
grows with the square of the body size: 64 MiB (the documented cap) takes about a minute on
loopback.

The single correct behavior: receiving an n-byte response is O(n) — the same 32 MiB response
curl fetches in 0.04 s should take well under a second.

References:

- bug-430 (completed): "Case A (resource STATE) … for a last-inlined `List` field routes through
  `try_inplace_state_collection_append`".
- `mfb man http types` — `PendingState` fields `sentAll, closed, raw, err, method`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64. Peer: a python socket server answering
`HTTP/1.1 200 OK\r\nContent-Length: N\r\n\r\n` + N bytes (or the chunked equivalent with
64 KiB chunks). Client: `http::read(net::toUrl(url))`, timed with `/usr/bin/time -p`:

| body | Content-Length | chunked |
| --- | --- | --- |
| 4 MiB | 0.08 s | 0.16 s |
| 8 MiB | 0.20–1.06 s | 0.69–0.86 s |
| 16 MiB | 0.72–2.77 s | 4.39 s |
| 32 MiB | 12.41–13.50 s | 11.56–15.83 s |
| 70 MiB close-delimited (hits the 64 MiB cap) | 59.8 s, then `ErrOverflow` | — |

`curl -o /dev/null` on the same 32 MiB endpoints: 0.039 s / 0.030 s. `sample` of the 32 MiB run
(`mfb build --debug`): 2459 of ~2600 samples in `mfb_ifn_http_5Fpump`.

The STATE-field-order mechanism, in isolation (no networking): append a 64 KiB list n times
to a STATE field through `f.state.raw = collections::append(f.state.raw, chunk)`:

```
TYPE Last
  n AS Integer
  raw AS List OF Byte
END TYPE
TYPE Mid
  raw AS List OF Byte
  tag AS String
END TYPE
' growL(f AS fs::File STATE Last, ...) / growM(f AS fs::File STATE Mid, ...) — same body
```

```
n=64 last-field ms=6 mid-field ms=67
n=128 last-field ms=2 mid-field ms=653
n=256 last-field ms=4 mid-field ms=3558
n=512 last-field ms=18 mid-field ms=16380
```

## Root Cause

1. `src/codegen/builtins/http/mod.rs` registers `PendingState` with props `sentAll, closed,
   raw, err, method`; `method` (an inlined String) follows `raw`, so
   `func_pump.rs:__http_pump`'s `s.state.raw = collections::append(s.state.raw, r.bytes)`
   misses bug-430's in-place path (introduced by 92ef6d5991, bug-986).
2. Secondary, chunked only: `func_done.rs:__http_done` → `helper_frame_complete.rs:__http_frameComplete`
   → `helper_chunked_complete.rs:__http_chunkedComplete` walks the chunk framing from the
   start of the body on every call (`__http_chunkedScan(raw, bodyStart)`), O(n) per read. The
   server's `__http_frameAdvance` keeps a resume cursor for exactly this (bug-507); the client
   does not.

## Goal

- A 32 MiB Content-Length and a 32 MiB chunked response each complete in under 1 s on loopback.
- `PendingState`'s public field set is unchanged (order may change — fields are read by name).

## Fix Design

Move `raw` to be the last field of `PendingState`. Nothing in the package constructs it
positionally (`helper_start_exchange.rs:__http_startExchange` sets `s.state.sentAll` /
`s.state.method` by name; grep `PendingState\[` finds nothing), but a user program that
builds one positionally would change meaning — check the fixtures. For chunked,
carry a scan cursor (a new private field or a side record) so each `done` resumes where the
last one stopped, like `__http_FrameState.cursor`.

## Open Decisions

- Whether bug-430's restriction to the last inlined field should be lifted in the compiler
  instead (would also fix user STATE records like `Mid` above). Recommended: fix the http field
  order now; the general case is a separate codegen ticket.
