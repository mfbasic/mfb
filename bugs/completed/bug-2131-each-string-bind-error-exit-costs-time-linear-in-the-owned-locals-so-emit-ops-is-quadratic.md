# bug-2131: `emit ops` is quadratic in the `String` locals of one function — each owned bind's error exit (`emit_error_return_through_pad`) costs time growing with the owned locals before it

> **Cause (coordinator, phase 48).** `emit_error_return_through_pad` (`src/codegen/engine/control/builder_exits.rs`) is reached from each owned bind's error exit and, by the filer's sample, hashes or walks the whole cleanup stack of the owned locals before it (a key per prefix, the bug-860 trap). Fix: share the pad decision incrementally (a key or handle updated per bind, not recomputed from the whole stack); profile first to confirm the term. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Fixed (bug-staging-67, agent B) — awaiting the coordinator's review; no golden is expected to move
Regression Test: `src/codegen/engine/tests/error_return_pad_scaling.rs` `an_error_exit_costs_the_same_under_many_owned_cleanups` (500 vs 2000 owned binds, each followed by an error exit, ratio must stay under 8; RED x14.5 with the whole chain walked per exit, GREEN after). Run: `cargo test --release --bin mfb -- an_error_exit_costs_the_same`
Found by: bs49 agent A while measuring bug-1726 (2026-11-15)

On bug-1726's `String` probe (N `LET vi AS String = "si"`, then N `x = x + len(vi)`) the
`emit ops` span grows about ×3.7 per doubling. A `sample` puts it under
`lower_bind_op → lower_value_owned → copy_flat_block → emit_error_code_return →
emit_error_return → emit_error_return_through_pad`, mostly `ParameterType` hashing: each
bind's error exit appears to walk or hash the whole cleanup stack of the owned locals
bound before it (guess; bug-1035 made the exits share pads, and bug-860's note says a key
per prefix goes quadratic). The emitted code is not the issue (instructions grow linearly,
about 83 per pair); the compile time to decide it is.

References:

- `src/codegen/engine/control/builder_exits.rs:emit_error_return_through_pad`.
- bugs/completed/bug-1035-…md; `.ai/codegen-invariants.md` "Function-level dataflow must be
  sparse in BOTH blocks and values (bug-860)".

## Failing Reproduction

This worktree at c32583f701, macOS aarch64, load average 6–10. `mfb build -vv .` on the
probe (bug-1726's generator), `emit ops` span: N = 500 / 1000 / 2000 → 74 / 275 /
1,030 ms (×3.7, ×3.7). The `Integer` probe at N = 2000: 23 ms.

- Observed: ×3.7 per doubling; 1.0 s at N = 2000.
- Expected: linear in the binds.

## Goal

- `emit ops` linear for this probe; emitted code unchanged (every `.ncode` golden
  byte-identical).

## Validation Plan

- The count test above; `-ncode` of `tests/byte-identity/*` unchanged.

## Fix (bug-staging-67, agent B)

Profile first (`sample` of `mfb build -q` on the probe at N = 4000, 2,500 samples): 1,554 of
the 1,627 samples under `lower_function` were `emit_error_return` -> `emit_error_return_through_pad`
(the `ActiveCleanup` clone, `ParameterType` hashing and the `error_return_pads` lookups of the
prefix walk in `error_return_pad_label`), so the Cause note's term is the one.

`active_cleanups` is now a `CleanupStack` (`src/codegen/engine/builder/cleanup_stack.rs`): a
`Vec<ActiveCleanup>` that also holds the pad label of every prefix already resolved. Reads go
through `Deref<Target = [ActiveCleanup]>`; each mutator (`push`, `pop`, `remove`, `retain`,
`get_mut`) forgets the labels from the entry it touched (a push forgets none). An exit
(`CodeBuilder::error_return_pad_label`) resolves only the prefixes not yet resolved, with the same
key lookup and the same pad creation as the old walk, in the same order, so the pad labels and
code are identical. The whole-stack `clone()` per exit is gone too.

Measured (`mfb build -vv`, the probe `LET vi AS String = "si"` x N, then `x = x + len(vi)` x N):
`emit ops` N = 500 / 1000 / 2000 / 4000: 79 / 282 / 1,073 / 4,242 ms before; 15 / 28 / 67 / 172 ms after.
Byte-identity (`cmp -r` of the whole `build/` directory between `main`'s compiler and this tree):
50 projects (every `tests/byte-identity/*` and `examples/*` that builds, plus the bug-1649 and
this bug's probes) on host (macos-aarch64) and on `--target linux-x86_64`, 0 differences
(2 projects fail to build under both compilers identically).

The one assumption the cache adds: an entry's pad key (its cleanup value and, for a named cleanup,
the slot its name resolves to) does not change while it stays on the stack unless it is edited
through `CleanupStack`. Checked, not assumed: a temporary build that recomputed the old full chain
at every exit and asserted each cached prefix label equal to it ran clean over 130 projects
(`tests/byte-identity/*`, `examples/*`, 80 resource/trap/list/union/move/transfer `tests/rt-behavior`
projects).

Existing goldens expected to move: none (output byte-identical).
