# bug-1133: `rt-behavior/threads/bug691-res-thread-param` races `thread::isRunning` against its worker

Last updated: 2026-10-31
Effort: small (<1h)
Severity: LOW
Class: Test

Status: Fixed (2026-10-31)
Regression Test: the fixture itself (its golden expects `TRUE`)

The fixture starts a worker that returns its argument at once, then prints
`thread::isRunning(t)` from a callee and expects `TRUE`. Nothing holds the worker
back, so on a loaded or emulated box the worker can finish first and the program
prints `FALSE` — correctly. The golden asserts a race outcome.

Measured on box 2227 (Alpine x86_64 musl, qemu), plan-171-D's runtime proof
(`FILTER=bug691-res-thread-param scripts/linux-runtime-proof.sh <mfb> 2227 linux-x86_64 musl`):
with the base compiler at `f5eb4b557`, 1 of 2 runs printed `FALSE` (and a full
run failed it too); with plan-171-D's compiler, 1 of 4 and 2 of 3. Same output,
both compilers: the race, not codegen.

**The correct behavior a fix produces:** the fixture still proves bug-691's
contract (a RES Thread parameter borrows the handle, so the caller's `waitFor`
gets the result) without depending on scheduling — e.g. the worker blocks on a
queue the caller releases after `peek`, or the fixture drops the `isRunning`
line and keeps `waitFor`'s `5`.

References:

- `bugs/completed/bug-691-res-on-a-thread-binding-is-accepted-and-ignored.md`
- `tests/rt-behavior/threads/bug691-res-thread-param/src/main.mfb`

## Fix

The worker now waits on `thread::receive(worker)` for the caller's go-ahead, which
the caller sends only after `peek(t)`, so `isRunning` sees a worker that cannot
have returned; the caller then `waitFor`s and prints `5` (`n + 0`). Output and
`build.log` are unchanged; `.ast`/`.ir` regenerated. Box 2227, plan-171-D's
compiler: 5 of 5 runs pass.
