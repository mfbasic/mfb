# bug-1517: an inline `TRAP(e)` handler that reads `e` only in a MATCH `CASE` value fails the build unlocated — "NIR local reference 'e' does not resolve"

> **Cause (coordinator, phase 37).** `inline_trap.rs:ops_read_local` walks Match scrutinee, guard and body but not `case.pattern` (`Literal`/`OneOf`), so a handler that reads `e` only in a CASE value drops the `e` binding. Fix: walk the pattern values in that walker. Other walkers with the same omission (1506/1507/1508/1513) are separate rows, not in this phase.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed (2026-11-16)
Regression Test: tests/rt-behavior/trap/inline-trap-error-read-in-case-value-rt (`CASE 0 + e.code` and `CASE 1, 0 + e.code` read only `e`; the non-matching else arm)

Found by: bug hunt 2026-11-11 (a5)

plan-64-I elides the handler's `Bind e = ResultError(...)` when the handler never reads
`e`. The "does the handler read `e`" test does not look at `CASE` values, so a handler whose
only read of `e` is `CASE 0 + e.code` (or `CASE 1, e.code`) gets no binding for `e`, and the
native back end stops with `error: NIR local reference 'e' does not resolve` — no file, no
line.

**The single correct behavior a fix produces:** `e` is bound whenever any expression of the
handler reads it, so the program below prints `code matched` then `0`.

References:

- `mfb spec language error-model` §8.4: the handler's `(e)` binding is the caught `Error`,
  readable anywhere in the handler block.
- `mfb spec language pattern-matching` — value arms (computed values accepted by the
  checker; see bug-1507 Open Decisions).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64),
`/tmp/bughunt/walkers/c/er2`:

```
IMPORT io
FUNC main() AS Nothing
  LET v = toInteger("zz") TRAP(e)
    MATCH 77050003
      CASE 0 + e.code : io::print("code matched")
      CASE ELSE : io::print("no match")
    END MATCH
    RECOVER 0
  END TRAP
  io::print(toString(v))
END FUNC
```

- Observed (exit 1): `error: NIR local reference 'e' does not resolve`
- Expected: builds; prints `code matched` then `0`.

`CASE 1, e.code` (`/tmp/bughunt/walkers/c/er1`) — same error.

Contrast (`/tmp/bughunt/walkers/c/er3`): `LET c = e.code` first, then `CASE 0 + c` — builds,
prints `code matched` / `0`. A read of `e` in a `WHEN` guard is seen (the walker visits
guards).

## Root Cause

`src/ir/lower/inline_trap.rs:ops_read_local` (consumed as `handler_reads_err` in the inline
TRAP lowering) walks every op's values and nested bodies, and in `IrOp::Match` the scrutinee,
`case.guard` and `case.body` — but not `case.pattern` (`IrMatchPattern::Literal` / `OneOf`).
With no other read, `handler_reads_err` is false, the `Bind e = ResultError(...)` is dropped,
and the pattern's `Local("e")` has no definition.

## Goal

- The repro builds at `-O0..-O3` and prints `code matched` / `0`.

### Non-goals (must NOT change)

- The plan-64-I elision for handlers that genuinely never read `e`.

## Blast Radius

- `inline_trap.rs:ops_read_local` — fixed by this bug.
- Same `Match`-pattern omission elsewhere: bug-1507, bug-1508, bug-1509, bug-1511.

## Fix Design

Walk `Literal`/`OneOf` values with `value_reads`. The general fix for the family is one
`IrOp` value enumerator (`verify::visit_ops_values` already visits patterns) reused by every
"does this op tree read X" question.

## Summary

One arm.

## Resolution (bug-staging-56)

`ops_read_local` now walks `case.pattern` (`Value` and `OneOf` values) beside the guard and body.

Measured while fixing: the report's `CASE 1, e.code` / bare `CASE e.code` spellings pass this fix and
then stop at a DIFFERENT, pre-existing error, `native code enum member 'e.code' does not resolve`; the
same error occurs without any TRAP on a plain record field (`MATCH 3 / CASE 1, p.code`), which is
bug-1513. The fixture therefore uses the computed value `0 + e.code`, the report's primary repro.

Goldens expected to move: none.
