# bug-2131: `emit ops` is quadratic in the `String` locals of one function — each owned bind's error exit (`emit_error_return_through_pad`) costs time growing with the owned locals before it

> **Cause (coordinator, phase 48).** `emit_error_return_through_pad` (`src/codegen/engine/control/builder_exits.rs`) is reached from each owned bind's error exit and, by the filer's sample, hashes or walks the whole cleanup stack of the owned locals before it (a key per prefix, the bug-860 trap). Fix: share the pad decision incrementally (a key or handle updated per bind, not recomputed from the whole stack); profile first to confirm the term. Pure performance fix: the compiler's output must stay byte-identical (every `.ir`/`.ncode` golden, artifact gate 0 diffs); measure scaling by doubling N (not absolute seconds, the machine is loaded) with a RED test that fails before and passes after; do not add size cut-offs.

Last updated: 2026-11-15
Effort: medium (1h–2h)
Severity: MED
Class: Other (compile-time performance)

Status: Open
Regression Test: (proposed) a count-based test: the work `emit_error_return_through_pad` does (keys hashed / cleanup entries visited) for the probe below at N = 250 and 500 grows ≤ 2.5× for the 2× step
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
