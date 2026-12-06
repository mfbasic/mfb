> **Cause (coordinator, phase 51).** Cause 1 (coloring) is fixed (bug-2470). What remains: `construct.rs:lower_set_literal` inlines `lower_map_set_in_place` (probe, grow, insert) once per element, about 3.1 KB of code each, where a distinct-constant `Map` literal is packed data (`lower_map_literal`); `lower_checked_map_literal` has the same shape. Fix: constant literals become packed data and the rest share ONE emitted insert (a loop or a call), so code per element is bounded; semantics (order, duplicate collapse, bug-847's collision raise) unchanged; no size cut-offs.

# bug-1547: large collection literals compile superlinearly (register-allocation coloring), and a `Set` literal inlines a full hash insert per element (~3 KB of code each)

Last updated: 2026-12-05
Effort: large (3h–1d)
Severity: MED
Class: Other (compile-time and code-size performance)

Status: Fixed (2026-12-05, bug-staging-70)
Regression Test: `tests/codegen/codegen_collection_literal_budget.rs` — instructions per element of constant and computed `Set` literals and a checked `Map` literal (`-vv` `lower_function` count between 100 and 400 elements), and the values, order, duplicate collapse and collision raise the literals build

Found by: bug hunt 2026-11-11 (C)

A program with one literal of a few thousand elements — a lookup table, a code list, the
"one row per region" layout `mfb man types list` shows — takes seconds to minutes to build,
and a `Set` literal makes a multi-megabyte executable. Two separate causes:

1. **List/Map literal: quadratic register-allocation coloring.** The literal's elements are
   all live values in one straight-line function, and the `coloring` span grows ~5× per
   doubling of the element count.
2. **Set literal: one inlined hash insert per element.** `lower_set_literal` calls
   `lower_map_set_in_place` once per element, emitting the full probe/grow/insert sequence
   each time — about 3.2 KB of machine code per element, and ~5 ms of `lower_function` CPU per
   element.

**The single correct behavior a fix produces:** building an N-element literal costs roughly
linear time and code in N with a small constant (a constant `Set`/`Map` literal should be
built from a packed data table or by a loop over one, as the distinct-constant `Map` literal
already is packed), so a 4000-element literal builds in well under a second.

References:

- `mfb man types list` — "A long literal can run over several lines" (`LET codes AS List OF
  String = [ "AED", "AFN", … ]`): long literals are an advertised use.
- `src/docs/spec/language/12_collections.md` — the packed one-allocation layout for constant
  map literals (`lower_map_literal`), which a constant `Set` literal does not get.

> **Update (bug-staging-68, bug-2470).** Cause 1 (List/Map literal coloring) is fixed: the term was
> `regalloc::analysis::analyze` noting every live value at every instruction (bug-2470, now
> `bugs/completed/`). Re-measured with that fix, `coloring` of a `List OF Integer` literal at N = 1,000 /
> 2,000 / 4,000 / 8,000 / 16,000 / 32,000 is 14.8 / 33.8 / 74.2 / 165 / 425 / 814 ms (was 74 / 265 / 1,072 ms at the first
> three), and `Map OF Integer TO Integer` N = 250 / 500 / 1,000 is 9 / 21 / 43 ms; a `Set OF Integer`
> literal's `coloring` is now linear too (154 / 300 / 661 ms at N = 250 / 500 / 1,000). Cause 2 stays open:
> the `Set` literal still inlines one hash insert per element (executable 727,476 / 1,536,564 / 3,171,252
> bytes at N = 250 / 500 / 1,000, about 3.1 KB per element; `lower_function` 689 / 1,327 / 2,770 ms).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64, `mfb build -vv` (the dev Mac was heavily loaded —
load average 60–90 — so `real` is inflated; `user` and the profiler's per-span times are the
comparable numbers). Program: `LET xs = [0, 1, …, N-1]` then `io::print(toString(collections::sum(xs)))`
(list), or `LET s = Set OF Integer { 0, 1, …, N-1 }` then `io::print(toString(len(s)))` (set):

| Literal | N | `user` s | `lower_function` | `coloring` | executable bytes |
| --- | --- | --- | --- | --- | --- |
| List OF Integer | 1000 | 0.27 | 302.6 ms | 238.9 ms | — |
| List OF Integer | 2000 | 0.81 | 1445.2 ms | 1280.5 ms | — |
| List OF Integer | 4000 | 3.01 | 7070.0 ms | 6636.4 ms | 545,848 |
| Set OF Integer | 500 | 2.32 | 2731.8 ms | 840.2 ms | 1,553,080 |
| Set OF Integer | 1000 | 4.70 | 5302.3 ms | 1152.8 ms | — |
| Set OF Integer | 2000 | 10.58 | 13007.7 ms | 3038.5 ms | 6,556,216 |
| Map OF Integer TO Integer (constant keys) | 2000 | — | — | — | 793,528 |
| (hello world, for scale) | — | — | — | — | 83,508 |

Also measured (wall clock, same loaded machine): a 4000-element `List OF String` literal
30.5 s, a 4000-element `Set OF Integer` 81 s, a 4000-entry constant `Map OF Integer TO
Integer` did not finish within 120 s. By contrast 4000 straight-line statements
`t = t + i` build in 1.85 s.

## Root Cause

- Set: `src/codegen/collection/layout/builder_collection_layout/construct.rs:lower_set_literal`
  loops over the elements and, for each, emits `lower_value_stored` + `store_value_at` +
  `lower_map_set_in_place(…)` inline; nothing is shared between elements, and the per-element
  sequence carries the grow path. Code size and every later MIR pass scale with it.
- List / Map: `lower_collection_values` / `lower_map_literal` keep each lowered element in its
  own vreg/stack slot until the packed block is written (`slots` vectors), so N values are
  simultaneously live and the interference graph the colorer
  (`register allocation` → `coloring`) builds is O(N²). Hypothesis: storing each element into
  the block as it is produced (or spilling to a fixed scratch) bounds liveness.

## Goal

- The table's N=4000 rows each build in < 1 s `user`; the `Set` executable grows by tens, not
  thousands, of bytes per constant element; program output unchanged.

### Non-goals (must NOT change)

- Literal semantics: source-order evaluation, duplicate collapse for `Set`, the bug-847
  run-time collision raise for non-constant `Map` keys.

## Blast Radius

- `lower_set_literal` — fixed by this bug.
- `lower_collection_values` (List literal), `lower_map_literal` (packed constant map),
  `lower_checked_map_literal` (non-constant keys, also one `lower_map_set_in_place` per entry —
  same code-size shape as Set) — fixed by this bug.
- Global (`LET` at top level) literals — not measured (the run was cut short by load).

## Validation Plan

- Regression test: the proposed budget test (time ratio + byte-per-element bound).
- Byte-identity / artifact goldens for small literals will change if the lowering changes;
  that delta is intended (`.ai/testing-gates.md`).

## Resolution (2026-12-05)

Cause 1 was fixed by bug-2470. Cause 2:

- A `Set` literal whose distinct elements are known before run time (every element a
  constant, or fewer than two elements: `ir::map_keys::distinct_set_literal_positions`, the
  line `map_literal_keys_can_collide` already draws for a map) is laid out packed by
  `lower_collection_values`, as a distinct-constant `Map` literal is; constant repeats are
  left out at compile time.
- Every other `Set` literal, and the checked `Map` literal, evaluates its operands into one
  run of frame words and runs ONE emitted insert in a loop
  (`builder_collection_layout/map_literal.rs:emit_literal_insert_loop`). A computed `Set`
  literal now also ends with the shrink-to-fit step, so it is exact as
  `mfb spec memory collections` already said.

Measured on macOS aarch64 (`mfb build -vv`, `big`'s row in the `largest lower_function`
table, elements 100 -> 400; before = the same test run against the unfixed tree):

| literal | instructions per element, before -> after |
| --- | --- |
| `Set OF Integer`, constants | 686 -> 49 (a constant `Map OF Integer TO Integer` is 57) |
| `Set OF Integer`, computed (`k + i`) | 697 -> 13 |
| `Set OF String`, computed (`toString(k + i)`) | 774 -> 41 |
| `Map OF Integer TO Integer`, computed keys | 726 -> 15 |

Executable bytes per element, N 100 -> 400: constant `Set` about 2.9 KB -> 220 B (a constant
`Map` is 275 B). `/usr/bin/time -p mfb build` at N = 4000 on a machine with load average
about 30: `user` 1.36 s constant `Set`, 0.34 s computed `Set`, 0.40 s checked `Map`
(1.79 s for the constant `Map`, whose lowering did not change); the `Set` rows of the table
above took 10 s and more.

Left as it is: the Goal's "tens of bytes per constant element" is not reached for a
constant literal (about 220 B for a `Set`, 275 B for a `Map`): the packed layout is still
written by per-element code. Reaching it means emitting the whole block as read-only data
for every constant list, map and set literal, which is a separate change.

Goldens: none move. The only fixture with native goldens whose IR holds an affected literal
is `tests/syntax/app/app-mouse-surface` (two empty `Set OF Integer {}` in canvas functions
the program does not reach); its four `.app.ncodesum` values are unchanged (built with
`mfb build -ncode --app` per target and compared by sha256), and
`scripts/artifact-gate.sh <mfb> collections` reports 0 diffs.
