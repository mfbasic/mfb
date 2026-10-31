# bug-1134: a program that returns from `main` while a worker waits in `thread::receive` can print the worker's interrupt and segfault

Last updated: 2026-10-31
Effort: unknown (shutdown race, cause not traced)
Severity: MED
Class: Correctness

Status: Open
Regression Test: `tests/rt-behavior/native/native-resource-transfer-fail-usable-rt` under load
(`bugs/repro/bug-1134/stress.sh`)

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
