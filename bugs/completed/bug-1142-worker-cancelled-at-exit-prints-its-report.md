# bug-1142: a worker cancelled because `main` returned still prints its failure report

> STATUS: FIXED (6057f750c, b06623397; tests 9fa5a8e0f, 570f4237b; goldens ec87ae8d4)

Last updated: 2026-11-01
Effort: small–medium (runtime + spec)
Severity: MED
Class: Correctness

Status: Fixed
Regression Test: `tests/runtime/rt_thread_exit_cancel_is_silent.rs` (deterministic);
`tests/rt-behavior/native/native-resource-transfer-fail-usable-rt` (TRAP removed again) under
`bugs/repro/bug-1140/stress.sh` load

## Fix

**Mechanism.** The drop of a `RES Thread` at `main`'s exit cancels the worker
(`thread.drop`: CANCELLED, every queue closed). The worker's `thread::receive` raises
`ErrInterrupted`, and `_mfb_rt_thread_finish` wrote the report unconditionally, racing the
main thread's `_exit`.

**Change.** The thread table gains an `exiting` word (`THREAD_TABLE_EXITING`, offset 104;
`THREAD_TABLE_SIZE` 104 -> 112). In a program that calls `thread.start`
(`TypeModel::thread_exit_entry`), `CodeBuilder::emit_thread_exit_mark` stores 1 there on
every leaving path of the entry function that runs cleanups (value `RETURN`, the error
exits, the inline-raise pad route) and at every `os::exit`, after the result is parked and
before the cleanups. The program entry stores it again before the module teardown, which
drops module-level handles (`ProgramEntrySpec::thread_exit_mark`). `_mfb_rt_thread_finish`
reads the word under the worker's block lock — the drop took that lock after the store, so
a worker cancelled by an exit's drop always sees it — and skips the report. A non-exit drop
and a worker's own failure still report.

**RED/GREEN.** `rt_thread_exit_cancel_is_silent`: with the base compiler (9cbb59fec,
`MFB_TEST_EXE`) the three exit cases (main returns, main fails, `os::exit`) fail 10 of 10
runs each with the 7-705-0009 report; with the fix all 5 cases pass (the two controls pass
on both). A module-level `RES g AS Thread` probe printed a report in 3 of 20 runs with the
base and 0 of 20 with the fix (macOS). Windows 206: the same three probes (exit, own
failure, non-exit drop) built for `windows-x86_64` — base reports on exit, fixed is silent
(0 of 10) and still reports the other two.

**Stress** (fixture untrapped, `stress1142.sh <exe> 5 8` = `bugs/repro/bug-1140/stress.sh`
shape, counting runs that print `Thread:`; every one of the 360 runs exited 0):

| box | base 9cbb59fec | fixed |
|---|---|---|
| 2232 riscv64 glibc | 12/40 | 0/40, 0/40 |
| 2229 riscv64 musl | 11/40 | 0/40, 0/40 |
| 2226 aarch64 glibc | 10/40 | 0/40, 0/40 |

**Cost.** Four instructions per cleanup-running exit site of `main`, only in a program that
starts threads (the thread cover's `main` has 45), plus one lock/unlock pair on a failed
worker's finish.

**Gates (b06623397).** `scripts/test-fast.sh` ok; `cargo test --bin mfb` 6430 passed; 13 thread/resource runtime test binaries (`rt_thread_*`, `rt_scope_drop_leaks`, `rt_native_resource_*`) ok; `file_size_budget` ok; `artifact-gate.sh all` 0 diffs after the regen; `test-accept.sh` 1778 passed.

**Contract.** `mfb spec language error-model` §8.7, `threading thread-runtime-helpers` and
`threading control-block` (the table word); `mfb man thread`'s overview says a thread stopped
by the program ending ends quietly.

## Report

When `main` returns while a worker is blocked (e.g. in `thread::receive`), dropping the
`RES Thread` handle at exit cancels the worker. The cancelled worker raises
`ErrInterrupted` (7-705-0009) and, if it reaches its report before the process `_exit`s,
prints it as an uncaught error:

```
closed=50
Thread:   0x5555ae8388e0
Error:    7-705-0009
Message:  Operation was interrupted before completion.
Location: src/main.mfb:57:21
```

Measured after bug-1140's fix (`bugs/completed/bug-1140-*.md`): exit 0 every time, but the
report prints in 9–10 of 40 runs on box 2232 and 11–13 of 40 on 2229
(`bugs/repro/bug-1140/stress.sh`, 8 at once × 5 rounds). Whether it prints depends on
scheduling, so output is nondeterministic.

**Owner decision (2026-11-01):** "if the main app exited, thread should be quiet and die
ASAP." A worker cancelled because the program is exiting does not report and does no further
work; it ends at its next cancellation point.

**Today's contract this replaces:** `mfb spec language error-model` §8.7 (e9620387b) says
every failed worker reports at failure time "even when its parent later handles that
result"; `mfb spec threading thread-runtime-helpers` says it reports "even if the parent has
already closed the handle". Both must gain the exit exception: cancellation caused by
process exit is silent. A worker that fails for its own reason before exit begins still
reports.

**The correct behavior a fix produces:** returning from `main` with workers still running
cancels them silently; stdout/stderr carry only what the program wrote; exit status is
`main`'s. 0 reports in 40 stress runs on 2229, 2232 and 2226; the bug-1140 fixture passes
without its worker `TRAP`.

References:

- `bugs/completed/bug-1140-exit-with-a-worker-blocked-in-receive-segfaults.md` ("Deviation")
- `src/codegen/runtime/thread/control_block.rs` (`_mfb_rt_thread_block_release`)
- `mfb spec language error-model` §8.7, `mfb spec threading thread-runtime-helpers`
