# bug-1127: Windows `process::poll` with a negative timeout returns at once instead of waiting forever

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: Runtime (platform parity)

Status: Open
Regression Test: —

## Cause (coordinator, bug-staging-40)

The rule (`mfb man process poll`, and the user principle that all runtime logic is the same on all targets): a
negative `ms` means no deadline. Unix already behaves that way. The Windows lowering in
`src/codegen/builtins/process/func_poll.rs` computes `DEADLINE = GetTickCount64() + ms` unconditionally, so a
negative value is a deadline already past. The fix normalizes the timeout once, before the deadline is computed:
negative means unbounded (no deadline check, or INFINITE for the wait). Use the same normalization the Unix path
uses, shared if both paths go through one helper. **Owner decision (2026-11-09): rename `ms` to `timeoutMs`**, the name every other timeout parameter uses (13 of them;
`grep -rhoE 'name: "[A-Za-z]*[Tt]imeout[A-Za-z]*"' src/codegen/builtins`). Use no alias, like those parameters,
and migrate any `ms :=` call. `os::sleep(ms)` is a duration, not a timeout, and keeps its name. The regression test is a Windows-row test that polls a child which writes after about 1 s with
`ms = -1` and reads the late line. One box-206 run is allowed.

`mfb man process poll` says a negative `ms` waits with no deadline, until the
stream is readable or the child exits. On Unix that holds (probe: `poll(sh, -1)`
on `shell("sleep 1; echo late")` returns after 1.17 s and reads `late`). On
Windows (read, not run) `src/codegen/builtins/process/func_poll.rs` computes
`DEADLINE = GetTickCount64() + ms` and exits `FALSE` once `now >= DEADLINE`, so a
negative `ms` is a deadline already past: an immediate check.

Related naming drift: `poll` names the parameter `ms` while its siblings
`process::send`/`sendBytes` name the same quantity `timeoutMs`.

**The correct behavior a fix produces:** on Windows a negative `ms` waits with no
deadline, as on Unix. (Renaming `ms` to `timeoutMs`, with `ms` kept as an alias,
is an owner decision.)

References:

- Found by the plan-125 B recheck (`process` package), findings 3 and 5; probe
  `/tmp/plan-125-scratch/B-recheck/man-pkg-process/pollproj`.
