# bug-1450: `process::poll` with an `ms` above 2,147,483,647 truncates on Unix and overflows the deadline on Windows

Last updated: 2026-11-09
Effort: small (<1h)
Severity: LOW
Class: Correctness

Status: Open: fixed and measured on macOS (bug-staging-41, agent b); the Windows half is unmeasured and stays open (owner, 2026-11-09). Run `cargo test --release --test rt_process_poll_unbounded` on box 206 when it is reachable.
Regression Test: `cargo test --release --test rt_process_poll_unbounded -- timeout_above_c_int_waits_for_late_output`

## Cause (coordinator, bug-staging-41)

The rule (spec §18.4): a `> 0` timeout is clamped to `2147483647` where the host takes a C `int`, as the socket poll
already does (bug-239). `process::poll` passes the 64-bit value straight to `poll(2)` (truncation) and adds it to
`GetTickCount64()` on Windows (overflow). It gets the clamp by going through the shared normalization (bug-1306),
not by its own copy.

Found by agent b while fixing bug-1127 (bug-staging-40). Not fixed: filed for a later phase.

`mfb man process poll`: "a positive value waits up to that long". A positive `ms` too large for a C `int`
does not.

- **Unix** (`lower_process_poll_helper_posix`, `src/codegen/builtins/process/func_poll.rs`): the 64-bit `ms`
  goes straight into `poll(2)`'s `int timeout` argument (`abi::move_register(abi::c_arg(2), &ms)`), so the callee
  reads its low 32 bits. `2^32 + 50` waits 50 ms; a value whose low half has bit 31 set waits forever.
  The socket `poll` emitter already clamps to `2147483647` for exactly this (bug-239,
  `src/codegen/os/socket/poll.rs`, "Clamp timeoutMs to INT_MAX"), and spec `language builtin-functions` §18.4
  states the clamp "where the host takes a C `int`".
- **Windows** (`lower_process_poll_helper_win`, same file), read, not run: `deadline = GetTickCount64() + ms`
  overflows to a negative deadline for `ms` near `i64::MAX`, so the signed `now >= deadline` test times out at
  once.

## Failing Reproduction

`/tmp/bs40b/p1450/src/main.mfb` (macOS aarch64, built with the bs40-agent-b compiler): a child
`process::shell("sleep 1; echo late")` polled with three bounds.

```
poll(4294967346) ready=FALSE waitedMs=52
poll(2147483648) ready=TRUE waitedMs=1014
poll(5000) ready=TRUE waitedMs=1013
```

- Observed: `2^32 + 50` returns `FALSE` after 52 ms. (`2^31` reads as `INT_MIN`, a negative timeout, and waits
  forever: right answer by accident.)
- Expected: every positive bound larger than the child's 1 s delay returns `TRUE` after about 1 s.

## Goal

- Unix: clamp a positive `ms` to `2147483647` before `poll(2)`, as the socket poll does.
- Windows: a deadline that cannot be represented is no deadline (saturate `now + ms`).
- One rule on both paths: the bound the program asked for, or the longest the host can express.

## Fix (bug-staging-41, agent b)

Fixed with bug-1127: `process::poll` clamps through `codegen::os::timeout::clamp_timeout_to_c_int`, the routine the
socket poll's bug-239 clamp now also uses, on both paths (the Windows deadline sum can no longer overflow). No copy.
Regression test: `cargo test --release --test rt_process_poll_unbounded -- timeout_above_c_int_waits_for_late_output`
(RED at HEAD `ready=FALSE waited=FALSE`; GREEN after). Windows not run (box 206 unreachable). Golden movement: see
bug-1127.
