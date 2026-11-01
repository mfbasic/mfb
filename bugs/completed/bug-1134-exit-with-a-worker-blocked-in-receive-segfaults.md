# bug-1134: a program that returns from `main` while a worker waits in `thread::receive` can print the worker's interrupt and segfault

Last updated: 2026-10-31
Effort: small (<1h)
Severity: MED
Class: Correctness

Status: Fixed
Regression Test: `tests/runtime/rt_thread_unaccepted_link_resource_release.rs` (deterministic,
both release orders); `tests/rt-behavior/native/native-resource-transfer-fail-usable-rt` under
load (`bugs/repro/bug-1134/stress.sh`)

## STATUS: FIXED (57718d3b1)

**Root cause (measured).** Not a shutdown race. The final release of a control block
(`control_block.rs:lower_thread_block_release`) drops every message still in a queue
with the arena register on the BLOCK arena. The fixture's `fill` `Db` sits unaccepted
in the resource queue; its drop closes the open record through `sql::close`, a `LINK`
thunk, and the thunk loads its target from the `LINK` slot at
`ENTRY_GLOBALS_OFFSET + slot * 8` off the arena register. The block arena's state
(`lower_thread_block_arena_create`) was only `ARENA_STATE_SIZE` bytes and its `LINK`
slots were never filled, so the close read past the allocation and branched to 0
(lldb on macOS: `ldr x8, [x19, #0xf88]; blr x8`, pc = 0, x19 = the block arena). Built-in
resources close through a libc import, never the slot.

It crashed whichever side released last, every time: a probe where the parent
`waitFor`s and then drops segfaulted 5 of 5 runs on macOS, and so did one where the
parent drops the running worker and sleeps. The fixture hid it because `main` usually
`_exit`s before the cancelled worker reaches its release; under load the worker got
there first. The `7-705-0009` report was only the sign that the worker got that far.

**Fix.** The block-arena state now reaches through the last `LINK`/`FREE` slot and
`thread::start` copies the starting thread's resolved pointers into it
(`lower_thread_block_arena_create`, `link_slots`). A program with no `LINK` keeps the
old `ARENA_STATE_SIZE` state and identical code. Spec: `mfb spec threading control-block`
§ The block arena.

**Deviation from the goal below.** The worker's `ErrInterrupted` report is NOT silenced.
`mfb spec language error-model` §8.7 (owner contract, e9620387b) says every failed
worker reports at failure time "even when its parent later handles that result", and
`threading thread-runtime-helpers` says it reports "even if the parent has already
closed the handle". So whether a worker detached at exit reports before the process
ends is up to the scheduler, and the fixture's golden asserted one outcome. The fixture
now traps its worker's `ErrInterrupted` (57718d3b1TURE, with the 4-point proof); the
contract itself is an owner question, not changed here.

**Measured** (`bugs/repro/bug-1134/stress.sh` shape, 8 at once x 5 rounds, run as
`stress.sh <exe> 5 8` on each box; "bad" = nonzero exit):

| box | pre-fix compiler | fixed compiler | fixed compiler, edited fixture |
|---|---|---|---|
| 2232 riscv64 glibc | 7/40, 11/40 | 0/40, 0/40 (9-10 printed a report) | 0/40, 0/40 (0 reports) |
| 2229 riscv64 musl | 7/40, 10/40 | 0/40, 0/40 (11-13 reports) | 0/40, 0/40 (0 reports) |
| 2226 aarch64 glibc | 3/40, 0/40 | 0/40, 0/40 | 0/40, 0/40 |

The edited fixture built with the pre-fix compiler still fails 7/40 on 2232, so it
still guards the fix. The macOS host never showed it with the original fixture
(0/640 at 64 at once, pre-fix), but the deterministic probes crash there every run.

`native-resource-transfer-fail-usable-rt` starts a worker that blocks in
`thread::receive(t, 60000)` and never accepts, then `main` prints `closed=50` and
returns. Dropping the `RES t` handle at exit cancels the worker. Usually the
program exits 0 with exactly `closed=50`. Under load it instead prints the
worker's cancellation as an uncaught error and dies:

```
closed=50
Thread:   0x5555ae8388e0
Error:    7-705-0009
Message:  Operation was interrupted before completion.
Location: src/main.mfb:57:21
Segmentation fault (exit 139)
```

**Measured**, 8 copies at once × 5 rounds (`bugs/repro/bug-1134/stress.sh`, the
fixture's executable as `/tmp/nr-base` / `/tmp/nr-new`):

| box | base `f5eb4b557` | plan-171-D |
|---|---|---|
| 2232 riscv64 glibc | 9/40, 9/40 bad | 12/40, 8/40 |
| 2229 riscv64 musl | 8/40 | 10/40 |
| 2226 aarch64 glibc | 2/40, 1/40 | 2/40, ≥2/40 |

Run alone it passes (4 of 4 each compiler, `FILTER=… linux-runtime-proof.sh`).
Found by plan-171-D's runtime proof on 2232, where one full run failed it with
the new compiler and passed with the base; the stress shows both fail at the same
rate, so it is not plan-171-D's.

**The correct behavior a fix produces:** returning from `main` with a worker
blocked in a channel call cancels that worker silently (a cancellation the
program asked for by dropping the handle is not an uncaught error), joins or
detaches it, and exits 0 — every time, at any load.

References:

- `mfb man thread` (cancel; drop of a `RES Thread`)
- `bugs/completed/bug-546-thread-accept-of-a-user-declared-resource-fails-native-lowering.md` (the fixture's origin)
