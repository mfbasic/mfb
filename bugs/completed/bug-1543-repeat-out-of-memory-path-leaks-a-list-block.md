> **Cause (coordinator, phase 52).** `collections/func_repeat.rs:lower_repeat` builds `copy = copy_collection_tight(..)` and `list_repeat.rs:lower_list_repeat_in_place` raises `ErrOutOfMemory` (size overflow or failed alloc) with nothing dropping that copy. Fix: size-check before the copy is made, or drop the copy on the raise path; the self-update form's leaked block is not yet pinned: find it first. Every failing row reads `live_bytes 0`.

# bug-1543: `collections::repeat` that fails with `ErrOutOfMemory` leaks a list-sized block per call

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Memory-safety (leak on an error path)

Status: Fixed (bug-staging-71)
Regression Test: `tests/runtime/rt_repeat_oom_path_frees.rs` — `--debug` builds looping a trapped oversized `repeat` (copying, trapped self-update, in-place arm over ints / strings / a recursive union), asserting `arena.0.live_bytes 0`; with the main compiler the seven copying/trapped rows and the recursive in-place-arm row read non-zero, after the fix every row reads 0

Found by: bug hunt 2026-11-11 (C)

When `collections::repeat(value, item, count[, start])` fails with `ErrOutOfMemory` (a
`count` whose result size overflows or cannot be allocated), one block the size of `value`
stays allocated. The error itself is correct and is trapped; a loop that keeps hitting it
leaks without bound. The same call failing validation (`count < 0`, `start` out of range,
raised by `emit_list_repeat_validate`) leaks nothing.

**The single correct behavior a fix produces:** a trapped `ErrOutOfMemory` from `repeat`
leaves `arena.0.live_bytes` where it was before the call, in both the copying form and the
`xs = collections::repeat(xs, …)` self-update form (whose `xs` is already, correctly, left
unchanged).

References:

- `mfb man collections repeat` — errors `ErrOutOfMemory`, `ErrIndexOutOfRange`,
  `ErrInvalidArgument`; "Both checks happen before anything is written."
- `mfb man debug` report — `live_bytes` growing with the input means the program holds more
  and more.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, `mfb build --debug`, macOS aarch64:

```
IMPORT io
IMPORT collections

FUNC main() AS Nothing
  LET xs = [1, 2, 3, 4, 5]
  LET mx = 9223372036854775807
  FOR i = 1 TO 100
    LET b = collections::repeat(xs, 0, mx) TRAP(e)
      RECOVER []
    END TRAP
  NEXT
END FUNC
```

- Observed: `arena.0.alloc_calls 402`, `arena.0.free_calls 302`, `arena.0.live_bytes 8000`
  (80 bytes per call: the size of a copy of `xs`).
- Expected: `alloc_calls` = `free_calls`, `arena.0.live_bytes 0`.

Measured loop bodies (100 iterations unless noted):

| Loop body | `live_bytes` |
| --- | --- |
| `LET b = collections::repeat(xs, 0, mx) TRAP(e) … RECOVER []` | 8000 ✗ |
| `LET b = collections::repeat(xs, 0, mx - 2, 3) TRAP(e) …` | 8000 ✗ |
| `LET b = collections::repeat(xs, 0, 1000000000000) TRAP(e) …` (allocation fails, no overflow) | 8000 ✗ |
| `LET b = collections::repeat(ss, "q", mx) TRAP(e) …` (`ss = ["a", "b"]`) | 12800 ✗ |
| self-update `xs = collections::repeat(xs, 7, mx - 2, 3) TRAP(e) RECOVER xs`, 50 iterations | 4000 ✗ |
| same self-update with `RECOVER [1, 2, 3, 4, 5]` | 4000 ✗ |
| `LET b = collections::repeat(xs, 0, -1) TRAP(e) …` (`ErrInvalidArgument`) | 0 ✓ |
| `LET b = collections::repeat(xs, 0, 1, 99) TRAP(e) …` (`ErrIndexOutOfRange`) | 0 ✓ |
| self-update `xs = collections::insert(xs, 99, 1) TRAP(e) RECOVER xs` | 0 ✓ |

In every ✗ case the program output is right (`xs` keeps its 5 elements).

## Root Cause

Copying form: `src/codegen/builtins/collections/func_repeat.rs:lower_repeat` validates, then
builds `copy = copy_collection_tight(…)` into `repeat_copy` and calls
`src/codegen/collection/list/list_repeat.rs:lower_list_repeat_in_place` on it. That
function's `list_repeat_size_overflow` label (reached from `emit_checked_size_multiply` /
`emit_checked_size_add` and from a failed `emit_arena_alloc_call`) does
`raise_error_bare("ErrOutOfMemory")` with nothing dropping the copy, which no one else owns.

Self-update form, pinned: `xs = collections::repeat(xs, …) TRAP(e) RECOVER xs` does not take
the in-place arm at all (the TRAP makes it a value expression), so its rows are the copying
form's leak. The in-place arm (`try_inplace_repeat_assign`, reached when the call propagates
out of the function) leaks only for an element type that reaches a type cycle: it builds the
`count` graph copies first as a private list, and the failing second call dropped neither
that list nor, in the first call, its empty list (measured at main: `fillNodes` with
`repeat(nodes, nd, mx - 2, 1)` trapped by the caller, 2400 bytes over 50 iterations).

## Goal

- Every ✗ row reads `live_bytes 0`; ✓ rows and printed output unchanged.

## Blast Radius

- `lower_list_repeat_in_place` OOM raise — fixed by this bug (both callers).
- Other in-place grow helpers that `raise_error_bare("ErrOutOfMemory")` after a caller made a
  private copy (`insert`/`append` copying forms) — not measured: their OOM is hard to reach
  from source without a size overflow; an audit of `raise_error_bare("ErrOutOfMemory")`
  sites in `src/codegen/collection/list/**` should confirm each frees the copy first.

## Fix (as landed)

`lower_list_repeat_in_place` takes `private_buffer`: the block in `buffer_slot` is owned by
the call alone (the value path's copy, the arm's empty copies list), and the
`ErrOutOfMemory` raise (`list_repeat_size_overflow`) frees it with
`emit_free_pre_grow_buffer` first. An `elements` list is always private to the call and the
raise drops it whole. The borrowed buffer (`x` itself) stays untouched, the failure
atomicity every arm keeps. No existing golden moved (`scripts/test-fast.sh --artifact
collections` green).

## Fix Design

Drop the copy (`emit_owned_value_drop` on `repeat_copy`) before the raise in the copying
form — e.g. pass a cleanup slot into `lower_list_repeat_in_place`, or have `lower_repeat`
check the size itself before copying (the validation already runs first) so the copy is
never made for a call that will fail.

## Validation Plan

- Regression test: the proposed `--debug` runtime test over the table.
- Landing gate: per `.ai/testing-gates.md`.
