# bug-1280: logical-immediate combining builds the full SSA overlay, so a function with many variables live across many joins takes `variables × joins` time and memory at the default `-O1` (589 s and most of a 1.8 GB peak for one `main` of 176,000 instructions)

Last updated: 2026-11-02
Effort: small (<1h)
Severity: MEDIUM
Class: Other (compiler scalability)

Status: Fixed (2026-11-02, bug-staging-32, found and fixed by fix agent B1 while measuring bug-1035)
Regression Test: `tests/codegen/codegen_stack_slot_promotion.rs::logical_immediate_combining_memory_is_linear_in_the_function`
(300 handlers at `-O1` under 600 MB), `src/optimizer/opt2/plans/ssa.rs::a_tracked_overlay_keeps_its_variables_values_and_drops_the_rest`

## Failing Reproduction

bug-1035's generator (`many_handlers_source` in the test file above) with 300
handlers, built at the default level, with bug-1035's lowering fix in:

```
mfb build -vv -O1 p300      # logical-immediate combining  588616.1ms (99.7% of the build)
/usr/bin/time -l mfb build -q -O1 p300   # 1,810,317,312 maximum resident set size
```

The same build at `-O0` peaks at 444 MB. On main (514b9a571, before bug-1035) the
row was already 83% of a 100-handler build (`mfb build -vv -O1`: 38,256.9 ms of
42,476.7 ms in register allocation).

## Root Cause

`opt2::logimm::combine` (Level 1, so on at the default `-O1`) built the whole
SSA overlay (`plans::ssa::build`) to ask about the masks of `and`/`orr`/`eor`
and the copies that define them. The overlay places phis semi-pruned, plus full
placement for every copy source, so every variable live across the function —
each handler's promoted cleanup slot — gets a phi at nearly every join, and the
overlay is `variables × joins`. Measured with a counting allocator around each
row: the row's peak was 1,697 MB over a 252 MB base.

## Fix

`plans::ssa::build_tracking` builds the overlay over only the variables a
predicate accepts; phi placement, renaming and a use's reaching value are
decided per variable, so a tracked variable's value graph is the full one's
(under other value ids). `logimm::combine` tracks the masks' variables and the
sources of the copies defining them, `COPY_REACH` deep (the walk its
`constant` closure does), so every value it reads and every candidate its
deletion checks is tracked: the result is the full overlay's. After: the row
peaks at 336 MB over the same base, the build takes 11.6 s and peaks at
516 MB RSS (`MFB_MEMPROBE` probe build and `/usr/bin/time -l`).

Emitted code: none changes. `examples/{sorts,dungeon,brogue,life,hangman,network-server,money-demo}` at `-O0`/`-O1`/`-O3`
for macos-aarch64, linux-x86_64 and linux-riscv64 (sorts and dungeon are app-mode, not built for
riscv64): 57 of 57 `-ncode` dumps identical between the staging compiler (b6cb9da53) and one with
only bug-1035's item-2 changes and this fix, after normalizing `$dupN` local names, which differ
from build to build at `-O3` even between two runs of the staging compiler (bug-1281;
`/tmp/b1/neutral/run2.sh`).
