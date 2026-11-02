# bug-1035: a function's emitted code is quadratic in its fallible statements (every exit path repeats the cleanup), and the compiler holds about 700 bytes per instruction — 150 inline TRAPs peak at 1.14 GB, 458 at 9.9 GB

Last updated: 2026-11-02
Effort: large (3h–1d)
Severity: MEDIUM
Class: Other (compiler scalability; code size)

Status: Fixed (2026-11-02, bug-staging-32, fix agent B1)
Regression Test: `tests/codegen/codegen_stack_slot_promotion.rs::many_inline_trap_handlers_build_in_bounded_memory`
(tightened to the Goal: 150 handlers under 1 GB at the default `-O1`) and
`::cleanup_tails_grow_linearly_with_fallible_statements` (instruction count of `main` linear in
the handlers at `-O0` macos-aarch64 and `-O1` linux-riscv64)

This is what bug-860 left. That bug's fourth-power memory term is fixed; its goal of
"150 handlers build under 1 GB" is not met. **Owner decision (2026-10-10): do both items
below.** Item 1 changes emitted code, which bug-860's own goal forbade, so it is this
new bug.

1. **Share cleanup tails.** Every exit path of every fallible statement repeats the drop
   of every owned value bound before it, so a function with n such statements has an
   instruction count quadratic in n. Emit each cleanup once and branch to it.
2. **Allocator memory diet.** The compiler's peak memory is linear in the instruction
   count at about 700 bytes per instruction, the same with stack-slot promotion off.
   Cut it by a quarter or more with no change in emitted code.

**Correct behavior:** code size and compile memory grow linearly with the number of
fallible statements in a function.

## Failing Reproduction

Generator (n handlers, from bug-860), saved as `gen.py`:

```
import sys
n=int(sys.argv[1]); out=sys.argv[2]
L=["IMPORT io","IMPORT encoding","","FUNC main() AS Nothing"]
for i in range(n):
    L.append(f'''  LET r{i} AS String = encoding::percentDecode("a%20b") TRAP(e)
    io::print(toString(e.code))
    RECOVER ""
  END TRAP''')
L.append("END FUNC")
open(out,'w').write("\n".join(L)+"\n")
```

```
python3 gen.py 150 src/main.mfb
/usr/bin/time -l mfb build -q .
```

Measured by the coordinator with the bug-860 fix in (`/tmp/bs20-a-target/release/mfb`,
macOS aarch64, `/usr/bin/time -l`): n=100 peaks at 525 MB in 3.5 s; n=150 at 1,162 MB in
7.4 s. Expected at n=150: under 1 GB.

Measured by the bug-860 agent, not re-run by the coordinator:

| handlers n | instructions in `main` (`mfb build -vv`) | max RSS | executable |
| --- | --- | --- | --- |
| 25 | 59,245 | 77 MB | 0.51 MB |
| 50 | 200,945 | 233 MB | 1.14 MB |
| 100 | 731,845 | 0.61 GB | 3.60 MB |
| 458 | 14,173,313 | 9.90 GB (81.6 s) | 67.8 MB |

The instruction count is `66 n² + 718 n`. In `mfb build -q -ncode` output, `main` calls
`_mfb_rt_drop_owned_string` 389, 1,379 and 5,159 times at n = 10, 20 and 40.

## Root Cause

Item 1: each exit path of a handler emits its own copy of the scope cleanup (not traced
to a function; start from the `_mfb_rt_drop_owned_string` call sites in the `-ncode`
dump).

Item 2: the bug-860 agent's peak-RSS probes at n=150 put the high-water marks at 679 MB
entering integer allocation, 766 MB after the effects (`regalloc::analysis::Effect`),
957 MB after liveness and 1,130 MB after coloring (`linear_scan::run`). Flattening
`analyze`'s `vdef`/`vuse` and `sweep_runs`' event lists was tried and moved the peak by
less than its run-to-run spread, so it was not kept. Coloring time is also mildly
superlinear: 2.66 s at 1.63M instructions, 33.0 s at 14.2M (`mfb build -vv`,
"coloring").

## Goal

- n=150 builds under 1 GB at the default opt level; the regression test's bound is
  tightened to match.
- The instruction count of the generator's `main` is linear in n.
- Item 2 alone changes no emitted code (`scripts/artifact-gate.sh <mfb> all`: 0 diffs).

### Non-goals (must NOT change)

- Do not cap function size or emit a "function too large" error.
- Item 1 changes code layout only: the order in which values are dropped and resources
  are closed on each exit path stays as it is.

## Blast Radius

- Item 1 moves the native goldens of every fixture whose functions have a cleanup on
  more than one exit path. Each needs the function-level proof before it is regenerated.
  Do it as its own phase step, after the behaviour fixes it would otherwise blur.

## Coordinator note (bug-staging-31, 2026-11-02): narrowed by plan-171-H

mfb-e2 (plan-171-H, on main 514b9a571) reports `src/optimizer/opt2/shared_exit.rs`: a Level-1 machine row run last in
`machine::finish` on AArch64 and x86-64 (not riscv64) that shares identical instruction suffixes at function ends to a
fixpoint, so nested cleanup tails collapse. Since its Correction 11 it rewrites only runs that hold or follow a call
(raises, cleanup frees) or that a conditional branch skips; success returns stay inline. Measured: sorts' error-call
copies 11,198 -> 1,657, machine instructions -20 %. NOT covered: the lowering still EMITS the quadratic tails, so -O0
output, riscv64 output and compile memory are unchanged; item 2 (the allocator memory diet) is untouched.

Narrowed scope: (1) emit each cleanup tail ONCE at lowering (fixes -O0, riscv64 and compile memory; shared_exit then has
less to do), (2) the allocator memory diet. Measure with `many_inline_trap_handlers_build_in_bounded_memory` at -O0 and
-O1; plan-171-H Phase 4 and Correction 11 carry the baseline numbers.

## Fix (bug-staging-32, fix agent B1)

**Item 1 — the cleanup is emitted once.** The rule "a scope's cleanup is emitted once and every
exit from inside it reaches it" already existed for inline raises (bug-695's error-return pads,
chained by cleanup-stack prefix). Every other error exit that returns to the caller walked the
cleanup stack in place: a failing call (`emit_call_error_exit`, which also serves the inline-`TRAP`
`os::exit` passthrough), a `FAIL` (`emit_error_value_exit`) and an `os::exit`
(`emit_program_exit_value` through `emit_current_result_exit`). All of them now park the result,
free their own statement's temporaries and branch to the pad for the live stack
(`builder_exits.rs:emit_error_return_through_pad`). The drop order on each exit is unchanged: a pad
drops the innermost cleanup and continues into the next-shorter prefix's pad, as the walk did. The
identity skip (plan-59-D) and the thread-exit mark (bug-1142) are applied as on the walk. Not
changed: a `RETURN` keeps its walk (the success exit; a branch there is taken on every call,
plan-171-H Correction 11), and the route to a function-level `TRAP` keeps its per-site walk of the
inner scopes.

**Item 2 — memory.** Measured with a counting global allocator printing the heap at each stage
(a probe build, not committed), the 700 bytes per instruction were not mostly the allocator:
- The pads were keyed by their whole cleanup-stack prefix, so the keys held `k` cleanup copies for
  the pad of depth `k` — quadratic in the cleanups. At 600 handlers the lowering state of `main` was
  906 MB before register allocation. A pad is now keyed by its successor's label and the one cleanup
  it drops (`ErrorReturnPadKey`): 110 MB. Emitted code unchanged (same pads, same labels).
- In the allocator: `Effect` holds its registers inline (`RegRefs`, three before a heap block;
  two heap blocks per instruction before), the colored-occupancy sweep uses one sorted event list
  instead of a vector per instruction, and the used-label set holds only the `ra_evict_` labels the
  edge splitter could collide with. Together 47 MB → 42 MB of allocator overhead at 300 handlers
  (`-O0`, 178,812 instructions), about 28 bytes per instruction. Emitted code unchanged.
- At `-O1`, logical-immediate combining built the full SSA overlay: 589 s and most of a 1.8 GB peak
  at 300 handlers. Filed and fixed as bug-1280.

### Measurements (macos-aarch64; main = `/tmp/main-dbg-target/release/mfb`, 514b9a571)

`mfb build -q -O<n>` peak RSS (`/usr/bin/time -l`); instructions of `main` in the `-ncode` dump
(`/tmp/b1/measure.sh`).

| handlers | level | main: RSS | main: `main` instructions | fixed: RSS | fixed: `main` instructions |
| --- | --- | --- | --- | --- | --- |
| 100 | -O0 | 539 MB | 752,618 | 119 MB | 64,624 |
| 100 | -O1 | 755 MB | 681,737 | 112 MB | 55,134 |
| 150 | -O0 | 1,127 MB | 1,638,918 | 135 MB | 96,924 |
| 150 | -O1 | 1,655 MB | 1,487,587 | 133 MB | 82,684 |
| 458 | -O1 | 9.9 GB (doc) | 14,173,313 (doc) | 393 MB | 252,392 |

Instruction growth at 10 → 20 → 40 handlers (`/tmp/b1/count.sh`): main `-O0` macos-aarch64
14,078 → 41,738 → 137,858, riscv64 `-O1` 12,962 → 38,282 → 126,122; fixed 6,484 → 12,944 → 25,864
and 5,739 → 11,419 → 22,779 (exactly 646 and 568 per handler).

### Goldens expected to move (not regenerated; the coordinator proves them)

Item 1 changes emitted code wherever a function has an error exit that returns to its caller with
a cleanup live: a call that can fail, a `FAIL`, an `os::exit`, or an inline `TRAP`'s `os::exit`
passthrough, after an owned value, resource or owned list is bound. The exit's in-place walk becomes
a branch to an `error_return_pad_N`, new pads appear after the body (or existing raise pads gain
callers), labels renumber, and a check's raise block whose exit is now a pad branch moves out of
line (`emit_cold_block`). Families:
- every native `.ncode`/`.ncodesum` golden and byte-identity cover, all targets: most functions of
  any size bind an owned value before a fallible call. Largest at `-O0` and on riscv64; at `-O1`+ on
  AArch64/x86-64 `opt2::shared_exit` already shared many of these tails, so the diff there is the
  pad layout rather than the size;
- `tests/runtime/rt_native_resource_scope_drop.rs::native_resource_closes_on_fail`: its expected
  close count went 2 → 1 (three exits, one shared close; the only line changed, proof in the commit);
- perf goldens that count instructions or code size, if any cover such a function.
Item 2 and bug-1280 change no emitted code: `examples/{sorts,dungeon,brogue,life,hangman,network-server,money-demo}` at `-O0`/`-O1`/`-O3`
for macos-aarch64, linux-x86_64 and linux-riscv64 (sorts and dungeon are app-mode, not built for
riscv64): 57 of 57 `-ncode` dumps identical between the staging compiler (b6cb9da53) and one with
only bug-1035's item-2 changes and bug-1280's fix, after normalizing `$dupN` local names, which differ
from build to build at `-O3` even between two runs of the staging compiler (bug-1281;
`/tmp/b1/neutral/run2.sh`).
