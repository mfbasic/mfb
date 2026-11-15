# bug-1509: a function whose only failure is in a MATCH `CASE` value is judged total, so an inline `TRAP` around a nested call to it never catches the error — the program dies with an uncaught 7-705-0003

> **Cause (coordinator, phase 27).** Rule: the fallibility oracle answers "can this function raise?" over EVERY expression the function evaluates (`ir/fallible.rs`); `ir/verify/trap_init.rs:op_may_fail` already walks CASE patterns, so the two oracles disagree (doc, measured).
> Place: `src/ir/fallible.rs:statement_escapes`, `HirStatement::Match` arm: it judges the scrutinee, each guard and each body but never the expressions inside `HirMatchPattern::Literal(expr)` / `OneOf(exprs)`.
> Fix: judge those pattern expressions with `expression_escapes` like every other evaluated expression, in that arm only; no new oracle, no list of shapes. Programs without a computed `CASE` value must lower byte-identically (doc non-goal).
> Deletes: nothing.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Correctness (inline TRAP bypassed; a handled error kills the program)

Status: Fixed (bug-staging-46, phase 27)
Regression Test: tests/runtime/rt_inline_trap_nested_call.rs:a_case_value_failure_in_a_nested_callee_reaches_the_handler (the program below with `CASE 1, toInteger(s)` and `CASE 0 + toInteger(s)`, each at `-O0`/`-O1`/`-O2`; expects `trapped 77050003` / `9`)

Found by: bug hunt 2026-11-11 (a5)

`f` below can fail: its `CASE 1, toInteger(s)` value parses `s` at run time. The inline
`TRAP` in `main` covers "every fallible call inside that expression", so `f("x")`'s
failure must run the handler. Instead the program terminates with an uncaught
`Error: 7-705-0003` located inside `f`. The handler never runs.

The lowering oracle that decides which calls inside a trapped expression need their own
`CallResult` check (`ir/fallible.rs`) does not look at `CASE` values, so it proves `f`
total; the nested `f("x")` stays a plain `Call`, and its error propagates past the handler.

**The single correct behavior a fix produces:** the handler runs: the program prints
`trapped 77050003` then `9`, exactly as it does when the same `toInteger(s)` sits in an
`IF` condition inside `f`.

References:

- `mfb spec language error-model` §8.4 / rule 11: an inline TRAP "covers every fallible call
  inside that expression, not only its outermost one".
- `src/ir/fallible.rs` module doc: "Over-approximating only ever adds a check whose error
  branch is dead; under-approximating would silently drop the error on the floor, which is
  exactly the bug this exists for."
- `mfb spec language pattern-matching` — value arms; computed values are accepted by the
  checker (see bug-1507 Open Decisions).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q -O0 .`, also `-O1`,
`-O2`; macOS aarch64), `/tmp/bughunt/walkers/c/f7`:

```
IMPORT io
FUNC f(s AS String) AS Integer
  LET n = 3
  MATCH n
    CASE 1, toInteger(s) : RETURN 1
    CASE ELSE : RETURN 0
  END MATCH
END FUNC
FUNC main() AS Nothing
  LET v = toString(f("x") + 1) TRAP(e)
    io::print("trapped " & toString(e.code))
    RECOVER "9"
  END TRAP
  io::print(v)
END FUNC
```

- Observed (exit 255):
  ```
  Thread:   0x00000000
  Error:    7-705-0003
  Message:  Text parse or non-finite numeric representation conversion failed.
  Location: src/main.mfb:5:13
  ```
- Expected (exit 0): `trapped 77050003` then `9`.

Same result with a single computed value, `CASE 0 + toInteger(s) : RETURN 1`
(`/tmp/bughunt/walkers/c/f6`).

Contrast (correct today):

- `/tmp/bughunt/walkers/c/f5`: `f`'s body `IF n = toInteger(s) THEN RETURN 1 END IF / RETURN 0`
  — prints `trapped 77050003` / `9`.
- `/tmp/bughunt/walkers/c/f1`: the un-nested `LET v = f("x") TRAP(e)` — handled (the root
  call of a trapped expression is always checked).
- A failure in a `WHEN` guard is seen (`statement_escapes` walks guards).

## Root Cause

`src/ir/fallible.rs:statement_escapes`, `HirStatement::Match` arm: it judges the scrutinee,
each `case.guard` and each `case.body`, and reads `case.pattern` only to bind a `Union`
pattern's local. `HirMatchPattern::Literal(expr)` and `HirMatchPattern::OneOf(exprs)` are
never passed to `expression_escapes`. A function whose only escaping operation is in a
`CASE` value therefore stays out of the fallible set, `Fallibility::call_is_fallible` answers
"total", and `ir/lower/inline_trap.rs` (the `chain_can_fail` / `trap_hoist_kind` decision)
lowers the nested call as a plain `Call` with no `CallResult` check.

The IR-level census `ir/verify/trap_init.rs:op_may_fail` does walk patterns, so the two
fallibility oracles disagree on this program.

## Goal

- The repro prints `trapped 77050003` / `9` at every `-O` level; `f` is in the fallible set.

### Non-goals (must NOT change)

- Programs without computed `CASE` values lower byte-identically (the oracle's
  "common single-call shape lowers byte-identically" contract).

## Blast Radius

- `fallible.rs:statement_escapes` Match arm — fixed by this bug.
- `audit/collect/source.rs` has the same pattern omission in its own (reporting) census —
  bug-1512.
- `ir/verify/trap_init.rs:op_may_fail` — walks patterns; unaffected.

## Fix Design

In the `Match` arm, `expression_escapes` each `Literal`/`OneOf` value before the case's
guard and body. Keep the union-binding insertion as is.

## Summary

A one-arm fix; the observable is serious (a handled error kills the program) but needs a
computed CASE value inside a callee.

## Fix

Measured cause: the Cause note holds. `src/ir/fallible.rs:statement_escapes`, `Match` arm,
now judges every `CASE` value (`HirMatchPattern::Literal` / `OneOf`) with
`expression_escapes`, before the case's guard and body, exactly as the scrutinee is judged;
the `Union` binder insertion is unchanged and `Else`/`Union` patterns carry no value. No new
oracle; `trap_init`'s IR census already walked the same values.

RED (HEAD build `/tmp/bs46-a-head-mfb` via `MFB_TEST_EXE`):
`cargo test --release --test rt_inline_trap_nested_call -- a_case_value_failure_in_a_nested_callee_reaches_the_handler`
failed: exit 255, uncaught `Error: 7-705-0003` located in `f`. GREEN with the fix: 1 passed.

Spec: `mfb spec language error-model` §8.6a now states that the "can fail" census covers
every evaluated expression, a `MATCH` scrutinee, each `CASE` value and each `WHEN` guard
included.

Goldens expected to move: none known. Only a function whose sole raising operation sits in
a computed `CASE` value changes verdict (its callers' trapped calls gain a `CallResult`
check); a literal/negative-literal/identifier value is total under `expression_escapes`, so
every other program lowers byte-identically. That no corpus fixture has such a function is
a guess (not swept).
