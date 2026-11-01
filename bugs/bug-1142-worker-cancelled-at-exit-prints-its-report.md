# bug-1142: a worker cancelled because `main` returned still prints its failure report

Last updated: 2026-11-01
Effort: small–medium (runtime + spec)
Severity: MED
Class: Correctness

Status: Open (owner decision recorded; implementation pending)
Regression Test: `tests/rt-behavior/native/native-resource-transfer-fail-usable-rt` with its
worker's `TRAP` removed, under `bugs/repro/bug-1140/stress.sh` load (0 reports wanted)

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
