# bug-1943: `mfb man collections find` parameter table says the needle is "compared with =", contradicting its own Description (Float matches by exact bit pattern, `-0.0` does not find `0.0`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (man drift — page contradicts itself and the measured behavior)

Status: Open
Regression Test: (proposed) rendering check of `mfb man collections find` — the `item` row no longer says "compared with ="; optionally extend tests/rt-behavior/collections/* with a `find([0.0], -0.0)` ErrNotFound pin

Found by: bug hunt 2026-11-11 (X)

The `item` parameter row of `mfb man collections find` reads "The element to look for,
compared with =; or a List OF T to look for as a contiguous sublist". Under `=`, `-0.0 = 0.0`
is `TRUE` (`./mfb spec language types` §4.1 Float rules, `mfb man types comparisons`). The
page's Description paragraph says the opposite and is what the compiler does: "Float elements
compare by exact bit pattern, so -0.0 does not match 0.0". A reader who stops at the table
expects `find([0.0], -0.0)` to return 0; it raises `ErrNotFound`.

**The single correct behavior a fix produces:** the parameter row describes the same equality
as the Description — collection element matching (bitwise for `Float`), not `=` — or simply
defers to it ("matched as described below").

References:

- `./mfb man collections find` — Description: "Float elements compare by exact bit pattern, so
  -0.0 does not match 0.0; record elements compare field by field."
- `./mfb man types comparisons` table: List `collections::contains` — "exact bit pattern /
  distinct"; `=` and `<>` — "numerical value / equal".
- `./mfb spec language types` §4.1 equality-context table (same rows).
- `mfb man collections contains` and `replace` already word their parameter rows correctly
  ("Float matches by exact bit pattern, so -0.0 does not find a stored 0.0").

## Failing Reproduction

mfb at HEAD 41f8ed5e24.

Text (`/tmp/bughunt-target/release/mfb man collections find | grep -n "compared with ="`):

```
28:│             │           │           │           │ compared with =; or a List │
34:│             │           │           │           │ compared with =; or a List │
```

Behavior (`mfb build -q .` then run):

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET z AS Float = 0.0
  LET nz AS Float = -0.0
  io::print(toString(z = nz))
  LET i AS Integer = collections::find([z], nz) TRAP(e)
    io::print("find(-0.0) in [0.0]: ErrNotFound " & toString(e.code))
    RECOVER -1
  END TRAP
END FUNC
```

- Observed: `TRUE` then `find(-0.0) in [0.0]: ErrNotFound 77050004`.
- Expected by the table's wording ("compared with ="): index `0`. Expected by the Description,
  the spec and the implementation: `ErrNotFound` — the behavior is right; the table row is the
  side that is wrong.

## Root Cause

The registry descriptor prose for `collections::find`'s `item` parameter —
`src/codegen/builtins/collections/func_find.rs` lines 118 and 146 (both overloads), `desc:
"The element to look for, compared with `=`; or a `List OF T` ..."` (`grep -n 'compared with'
src/codegen/builtins/collections/func_find.rs`) — was written before the collection-matching
contract was split from operator `=` (bug-845 / the §4.1 context table) and was not updated
when the page's Description paragraph was.

## Goal

- The `item` row reads e.g. "The element to look for, matched with the element equality
  described below (Float by exact bit pattern); or a List OF T ...".

### Non-goals (must NOT change)

- `find`'s behavior. Do not make `find` use `=` to match the table.

## Blast Radius

- `collections::find` descriptor prose — fixed by this bug.
- `collections::contains`, `replace`, `distinct` prose — unaffected (already say bitwise).

## Fix Design

Edit the one descriptor field; render `mfb man collections find` to verify (the compiler never
reads this prose, `.ai/man-content.md`).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Grep every `collections` descriptor for "compared with =" and list the hits here.

Acceptance: list complete.
Commit: —

### Phase 2 — the fix

- [ ] Reword the `item` row(s).

Acceptance: `mfb man collections find` shows the new wording; no other page changes.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Any man-render golden that pins this page is re-baselined for exactly this row.

Acceptance: gate green.
Commit: —

## Validation Plan

- Regression test(s): man-render golden if one exists for this page.
- Runtime proof: the program above keeps printing `ErrNotFound`.
- Doc sync: this is the doc sync.
- Landing gate: `scripts/artifact-gate.sh <mfb> man` (or the equivalent man gate).
- Full tier: not needed.

## Open Decisions

- None.

## Summary

Prose-only; the risk is nil. The implementation and the spec agree; one table cell does not.
