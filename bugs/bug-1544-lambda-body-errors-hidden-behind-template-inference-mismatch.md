# bug-1544: an error inside a lambda passed to a source-generic helper (`collections::any`, `all`, `findIndex`, …) is never reported; only "cannot infer template arguments from FUNC(…) AS …" appears

> **Cause (coordinator, phase 41).** Monomorphization runs before `ir::verify` in the front end and returns early on its own failure (`cannot infer template arguments from FUNC(…)` / `from Unknown`), so the verify-stage root error (a lambda body's error in 1544, an initializer's arity/argument error in 1769) is never printed. One cause for both: when monomorphization fails because an argument type is Unknown/erroneous, the root diagnostics of the arguments must still be reported (run the verify-stage checks over the user source before the template-inference refusal, or report the source diagnostics collected so far with it). Fix once at the front-end sequencing, 1544 and 1769 together.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (diagnostic missing / misleading)

Status: Open
Regression Test: (proposed) tests/syntax/collections/generic-hof-lambda-body-error-invalid — one call per shape below, golden showing the root rule code at the lambda body

Found by: bug hunt 2026-11-11 (C)

When a lambda argument's body has its own error, a call to a native helper
(`collections::filter`) reports that root error (plus a cascade), but a call to a
source-generic helper — `collections::any`, `all`, `findIndex`, `sortBy`, … (every member the
spec lists as "Source generics") or a user template `FUNC f OF T` — reports only
`TYPE_CALL_ARGUMENT_MISMATCH: Call to `collections::any` cannot infer template arguments from
`FUNC(String) AS Nothing``. The lambda's own error is dropped.

The most common way to hit it is the predicate `LAMBDA(v AS String) -> v = "d"`: per the
grammar its body is an *assignment* to the parameter `v` (`mfb spec language functions`
§closures: assigning "the lambda's own parameter" is `TYPE_ASSIGN_REQUIRES_MUT`), so its type
is `FUNC(String) AS Nothing`. With `filter` the user is told `Binding `v` is immutable and
cannot be assigned`, which points at the fix (`(v = "d")`); with `any` they get only the
inference error, whose `AS Nothing` gives no clue why.

**The single correct behavior a fix produces:** the lambda body's root diagnostic
(`TYPE_ASSIGN_REQUIRES_MUT`, `TYPE_BINARY_OPERATOR_MISMATCH`, …) is reported for a template
call exactly as it is for a native-helper call; the inference mismatch, if still emitted, is
not the only report.

References:

- `src/docs/spec/language/06_functions.md` (closures) — "an assignment-bodied lambda that
  targets one … in any position, is `TYPE_ASSIGN_REQUIRES_MUT` at the assignment, exactly
  like assigning the lambda's own parameter."
- `.ai/codegen-invariants.md` "Left unchecked in a type check means `Unknown`" / bug-937 —
  a cascade must not stand in for a missing root cause.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, `mfb build`:

```
IMPORT io
IMPORT collections

FUNC main() AS Nothing
  LET xs = ["a", "b", "c", "d"]
  LET s = collections::any(xs, LAMBDA(v AS String) -> v = "d")
  io::print(toString(s))
END FUNC
```

- Observed (complete diagnostics):
  ```
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections::any` cannot infer template arguments from `FUNC(String) AS Nothing`.
  ```
- Expected: `TYPE_ASSIGN_REQUIRES_MUT` — ``Binding `v` is immutable and cannot be assigned.`` at
  line 6 (what the same lambda gets under `collections::filter` or `LET f = LAMBDA…`).

Measured contrasts (each alone in `main`):

| Call | Diagnostics |
| --- | --- |
| `collections::filter(xs, LAMBDA(v AS String) -> v = n)` | `TYPE_ASSIGN_REQUIRES_MUT` + call mismatch + cascade ✓ (root present) |
| `LET f = LAMBDA(v AS String) -> v = "d"` | `TYPE_ASSIGN_REQUIRES_MUT` ✓ |
| `collections::filter(xs, LAMBDA(v AS String) -> v + 1)` | call mismatch, `TYPE_BINARY_OPERATOR_MISMATCH` (`+` on String and Integer) ✓ |
| `collections::any(xs, LAMBDA(v AS String) -> v + 1)` | only `cannot infer template arguments from FUNC(String) AS Integer` ✗ |
| `collections::findIndex(xs, LAMBDA(v AS String) -> v = "d")` | only the inference error ✗ |
| `collections::all(xs, LAMBDA(v AS String) -> v = "d")` | only the inference error ✗ |
| user `FUNC myAny OF T(xs AS List OF T, p AS FUNC(T) AS Boolean)`, `myAny(xs, LAMBDA(v AS String) -> v = "d")` | only the inference error ✗ |
| `collections::any(xs, LAMBDA(v AS String) -> (v = "d"))` | builds, prints `TRUE` ✓ |

Also observed: in one file holding the `myAny`, `any` and `filter` lines together, only the two
inference errors are printed and the `filter` line's errors disappear too (guess: the
template phase failing stops the later verifier pass that reports them).

## Root Cause

Not pinned. Hypothesis: template inference (`src/ir/…` monomorphization, the site that formats
"cannot infer template arguments from") runs before the IR verifier that reports lambda-body
errors, types the lambda from its (erroneous) body, fails to unify `FUNC(String) AS Nothing`
with `FUNC(T) AS Boolean`, and aborts the build without the verifier ever visiting the lambda.
A native helper is checked by the verifier directly, so its lambda body is visited.

## Goal

- Every ✗ row reports the lambda body's root rule code at the lambda's line.

## Fix Design

Either verify lambda-argument bodies before (or independently of) template inference, or —
when inference fails against a lambda whose body produced an error — report the body's error
instead of (or before) the mismatch. Consider also a hint on the mismatch when the lambda is
assignment-bodied (`AS Nothing`) and a `Boolean` was expected: "the body `v = …` is an
assignment; write `(v = …)` to compare".

## Validation Plan

- Regression test: the proposed syntax fixture (golden diagnostics).
- Landing gate: syntax golden suite per `.ai/testing-gates.md`.
