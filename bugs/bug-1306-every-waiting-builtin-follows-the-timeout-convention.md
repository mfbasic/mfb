# bug-1306: every waiting built-in follows the timeout convention (spec §18.4), with no exceptions

Last updated: 2026-11-09
Effort: medium (1h-2h)
Severity: LOW
Class: API consistency (owner ruling)

Status: Open
Regression Test: (proposed) one registry test: every user-facing parameter that bounds a wait is named `timeoutMs`,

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
