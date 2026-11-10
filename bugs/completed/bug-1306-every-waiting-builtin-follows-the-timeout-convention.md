# bug-1306: every waiting built-in follows the timeout convention (spec §18.4), with no exceptions

Last updated: 2026-11-09
Effort: medium (1h-2h)
Severity: LOW
Class: API consistency (owner ruling)

Status: Fixed (bug-staging-41, agent b)
Regression Test: `cargo test --release --bin mfb -- every_waiting_member_takes_the_conventional_timeout_ms`; RT: `rt_thread_poll_timeout`, `rt_process_poll_unbounded`, `rt_process_send_timeout`

## Cause (coordinator, bug-staging-41)

The rule is spec §18.4 (owner ruling: "everywhere and always"). Find whether a shared timeout-normalization helper
exists (the sentinel route and the `< 0` rejection) and make every waiting built-in use it. Do not add a per-family
copy of the table. Delete §18.4's `thread::poll` parenthetical exception. Add the registry test named above, so a
new waiting built-in cannot drift. Moving `process::poll`'s `timeoutMs` past `from` is an API reorder. Pick the
form that keeps `timeoutMs` the optional trailing parameter, and report it.
is an optional trailing `Integer`, and its lowering rejects `< 0` with `ErrInvalidArgument` and blocks when omitted;
plus an RT row per changed function

**Owner ruling (2026-11-09):** "follow the standard timeout rules and names for all timeouts everywhere and always."

The rule (spec `language builtin-functions` §18.4): every built-in that can wait takes an optional trailing
`timeoutMs AS Integer`. Omitted means unbounded, `0` is one immediate attempt, `> 0` waits up to that many
milliseconds (clamped to `2147483647` where the host takes a C `int`), and `< 0` raises `ErrInvalidArgument`
(77050002). There is no per-package variation.

## Known non-conforming (coordinator grep, 2026-11-09; not exhaustive)

- `thread::poll(t, ms)`: required `ms`. §18.4 carves it out in a parenthetical ("requires its `ms` argument and has
  no omit form"). The ruling removes that exception, so delete the parenthetical and make `thread::poll` conform.
- `process::poll(p, ms, from)`: bug-1127 (same ruling). The optional `from` follows the timeout today, so moving
  `timeoutMs` to the trailing position, or making both optional with named arguments, has to be settled in the
  fix. Report the choice.
- `process::send`/`sendBytes` already name it `timeoutMs`. Check that they implement the table (`< 0` and omit).
- `net::ping`: check its timeout parameter name and semantics.
- Internal `canvas::waitForRedraw(timeoutNanos)` is `internal_only` and not language surface, so it is out of scope
  unless it is reachable from user code.
- `os::sleep(ms)` is a duration, not a wait bound, so it is out of scope (owner, bug-1127).

Find the rest by grepping every registry function whose lowering waits (poll/select/WaitFor*/condition waits/
sleeps with a deadline), not just parameter names.

## Fix

Each non-conforming function conforms, and the spec's Conforming list names it. The registry test above stops a new
waiting built-in from drifting. Same agent as bug-1127 and bug-1450.

## Sweep (bug-staging-41, agent b)

Method: a throwaway registry test dumped every implementation's parameters (name, type, default) to
`/tmp/bs41b-registry-dump.txt`; every wait-bound name and every lowering that polls/waits was then read.

| Member | Before | Needed |
| --- | --- | --- |
| `thread::poll(t, ms)` | required `ms`; `< 0` rejected | `timeoutMs`, optional (sentinel), unbounded wait path — fixed |
| `process::poll(p, ms, from?)` | required `ms`; `< 0` = no deadline; no clamp | two forms ending in optional `timeoutMs`; routed + clamped — fixed (bug-1127/1450) |
| `process::send`/`sendBytes(…, timeoutMs?)` | name and omit form right; `< 0` waited forever (Unix) / ignored (Windows); no clamp | routed + clamped — fixed; per-chunk bound and Windows best-effort filed as bug-1471 |
| `net::ping(…, timeoutMs?, ttl?, size?)` | conforming (omit = sentinel, `< 0` rejected, clamp) | added to the Conforming list; its `ttl`/`size` follow the timeout (both optional) |
| `tcp`/`udp`/`tls`/`io`/`audio`/`thread::send/receive/transfer/accept` | conforming | none; their routing now goes through the shared routine |
| `*::setReadTimeout`/`setWriteTimeout` | required (a setter) | none (§18.4's named exception) |
| `os::sleep(ms)` | a duration | none (owner, bug-1127) |
| `canvas::waitForRedraw(timeoutNanos)`, `canvas::awaitPickup(intervalNanos)` | `internal_only` | none (not language surface) |
| `process::waitFor`, `process::receive`/`receiveBytes`, `thread::waitFor`, `canvas::waitFrame`, `http::read`/`write`/`finish`/`pump`/`handleRequest`, `fs` reads | wait with no bound parameter | adding one is new API: filed as bug-1470 for an owner ruling |

## Fix (bug-staging-41, agent b)

The rule restored where it lives: there was no shared normalization (each family copied the sentinel route and the
C-int clamp). `src/codegen/os/timeout.rs` now holds the one copy (`route_timeout`, `clamp_timeout_to_c_int`,
`TIMEOUT_C_INT_MAX`), and every family calls it. Deleted: the per-site copies (tcp, socket poll/connect, tls on all
three backends, io, net::ping, thread queues), audio's three `TIMEOUT_CLAMP_MS` constants, §18.4's `thread::poll`
parenthetical, and the required `ms` of `thread::poll` and `process::poll`.

Registry test: `cargo test --release --bin mfb -- every_waiting_member_takes_the_conventional_timeout_ms`
(`src/codegen/registry/tests/timeout_convention.rs`): every public parameter whose name spells a wait bound must be
`timeoutMs`, `Integer`, omittable (a default or a sibling form without it; setters excepted), with no required
parameter after it, padded with the sentinel, and its member named in §18.4's Conforming list. On its first run it
found `process::send`, `process::sendBytes` and `net::ping` missing from the list. `os::sleep(ms)` is the one
listed duration. Run against the base commit's registry (6bb5cdaa0f, the test copied into a detached worktree):
5 failures, `process::poll impl 0: ms`, `thread::poll impl 0: ms`, and the three unlisted members above.

Commits: "timeout: one shared normalization ...", "process::poll ...", "process::send/sendBytes ...",
"thread::poll ...", "thread queues ...", and this one.

Expected golden movement (not regenerated): see the commits; in short `tests/byte-identity/process` (7),
`tests/byte-identity/thread` (5 `.ncodesum`), `syntax/threads/func_thread_poll_{invalid,valid}`, and any `.ncodesum`
holding the thread queue helpers, `thread::poll` or the process poll/send helpers. The tcp/udp/tls/io/net/audio/http
migration is byte-neutral (`scripts/test-fast.sh --artifact` for each: 0 diffs).
