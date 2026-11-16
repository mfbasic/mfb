# bug-1542: a `String` `collections::reduce`/`reduceRight` result leaks one block per call when the call is an operand and has a temporary argument

> **Cause (coordinator, phase 32; mechanism NOT pinned, the doc lists hypotheses).** Rule: a call whose result is a fresh heap block owns it: a `String` `reduce`/`reduceRight` result that is an operand is freed after its consumer, like any call result, and when it IS the seed (empty list) the seed temporary is freed once, not twice.
> Place (hypotheses, in the doc's order): `src/codegen/engine/value/builder_values/pending_temps.rs` (the frame that frees argument temporaries treats the reduce result as possibly being its seed), then `lower_collection_reduce_impl`'s String path (`acc_owned = 0` on the empty-list path).
> Fix: CONFIRM by the `--debug` arena report on the doc's repro (list literal / `toString` temporary argument, operand position, non-empty list: one block per call); then make the ownership of the result an explicit fact of the lowering (owned unless it is the seed) and register it with the pending-temps frame like every other fresh result; no `reduce`-name test in `pending_temps.rs`. Empty-list case must not double free (`double_free_skips 0`), `live_bytes 0` at -O0..-O3.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Memory-safety (leak)

Status: Open
Regression Test: (proposed) tests/runtime/rt_reduce_string_operand_result_frees.rs — a `--debug` build looping the shapes below, asserting `arena.0.live_bytes 0`

Found by: bug hunt 2026-11-11 (C)

`collections::reduce` / `collections::reduceRight` with a `String` accumulator leaks its
result block on every call when both hold:

1. the call is itself an operand — an argument (`len(…)`, `io::print(…)`) rather than the
   value of a binding, and
2. at least one of its arguments is a temporary — a list literal, another call's result
   (`collections::take(xs, 2)`), or a computed seed (`"q" & toString(i)`).

The leaked block is the reduce's result: its size tracks the result string (16 bytes for
`"ab"`, 112 bytes for a 100-character result, per call). A loop leaks without bound. A
`String` result bound with `LET r = collections::reduce(…)` is freed, as is an `Integer`
accumulator in any position, and so is the same shape when the list is empty (the result is
then the seed).

**The single correct behavior a fix produces:** every shape below ends with
`arena.0.live_bytes 0` in a `--debug` build, and the printed values are unchanged.

References:

- `mfb man collections reduce` — the result is a value; nothing documents a retained block.
- `mfb man debug` report — "`live_bytes` above 0 at exit means values were still held
  when the report ran"; "One that grows with the size of the input means the program is
  holding on to more and more".
- Related, fixed: bugs/completed/bug-1020-reduce-returns-the-callers-seed-block.md
  (seed-is-result copy), plan-86-B1 accumulator reclamation in
  `src/codegen/builtins/collections/gen_memory.rs:lower_collection_reduce_impl`.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, `mfb build --debug`, macOS aarch64:

```
IMPORT io
IMPORT collections

FUNC cat(a AS String, b AS String) AS String
  RETURN a & b
END FUNC

FUNC main() AS Nothing
  LET xs = ["a", "b", "c"]
  FOR i = 1 TO 100
    LET s = len(collections::reduce(collections::take(xs, 2), "", cat))
  NEXT
END FUNC
```

- Observed: `arena.0.live_bytes 1600` (100 calls × 16 bytes), `alloc_calls` exceeds
  `free_calls` by 100.
- Expected: `arena.0.live_bytes 0`.

Each of these loop bodies (100 iterations, `xs` as above, `long` a one-element list of a
100-character string, `keep` returning its accumulator) was measured:

| Loop body | `arena.0.live_bytes` |
| --- | --- |
| `LET s = len(collections::reduce(collections::take(xs, 2), "", cat))` | 1600 ✗ |
| `LET s = len(collections::reduce(["a", "b"], "", cat))` | 1600 ✗ |
| `LET s = len(collections::reduceRight(["a", "b"], "", cat))` | 1600 ✗ |
| `io::print(collections::reduceRight(collections::take(xs, 2), "", cat))` | 1600 ✗ |
| `LET s = len(collections::reduce(xs, "q" & toString(i), keep))` | 1600 ✗ |
| `LET s = len(collections::reduce(collections::take(long, 1), "", cat))` | 11200 ✗ |
| the first row with `TRAP(e) RECOVER 0` on the binding | 1600 ✗ |
| `LET r = collections::reduce(collections::take(xs, 2), "", cat)` | 0 ✓ |
| `LET s = len(collections::reduce(xs, "", cat))` (no temporary) | 0 ✓ |
| `io::print(collections::reduce(xs, "", cat))` (no temporary) | 0 ✓ |
| `LET s = len(collections::reduce(collections::take(e, 3), "", cat))` (`e` empty) | 0 ✓ |
| `LET s = collections::reduce([1, 2], 0, LAMBDA(a AS Integer, b AS Integer) -> a + b) + 1` | 0 ✓ |
| `LET s = len(collections::getOr(collections::take(xs, 1), 5, "zz" & toString(i)))` | 0 ✓ |
| `LET s = len(strings::join(collections::take(xs, 2), ","))` | 0 ✓ |

## Root Cause

Not pinned. Hypotheses, most likely first:

1. The caller's temp/ownership bookkeeping for a call with temporary arguments
   (`src/codegen/engine/value/builder_values/pending_temps.rs`, the frame that frees
   argument temporaries after the consumer) treats a `String` `reduce` result as possibly
   *being* one of its arguments (the seed — which it is when the list is empty,
   `lower_collection_reduce_impl` returns the accumulator slot with `acc_owned = 0`), so it
   frees the argument temporaries but never the result. When the list is non-empty the
   result is a fresh block the loop built and nothing frees it. The empty-list case not
   leaking fits: there the result is the seed temporary, freed as a temporary.
2. `lower_collection_reduce_impl`'s `String` path (`initial.type_ == ParameterType::String`)
   does not copy a still-seed result the way bug-1020 made the block/union paths do
   (`acc_is_block` excludes `String`), so the result's provenance is "maybe the seed" and a
   consumer that is not a binding cannot decide to free it. Confirm by checking whether
   `fresh_string_block` is set for the reduce result.

## Goal

- Every ✗ row reads 0; every ✓ row stays 0; outputs unchanged.

### Non-goals (must NOT change)

- The bug-1020 contract (a still-seed result is the call's own value) and the plan-86-B1
  per-step reclamation.

## Blast Radius

- `reduce`, `reduceRight` with a `String` accumulator — fixed by this bug.
- `reduce` with a record (`R[a.s & b, a.n + 1]`) or `List OF String` accumulator in
  operand position with a temporary list argument — measured clean (`live_bytes 0`), which
  fits hypothesis 2: those paths copy a still-seed result (bug-1020), the `String` path does
  not. Union accumulators not measured.
- Other native members returning `String` (`getOr`, `get`) — measured clean (✓ rows).

## Validation Plan

- Regression test: the proposed `--debug` runtime test over the ✗ and ✓ rows.
- Landing gate: per `.ai/testing-gates.md`; artifact gate on the collections fixtures.
