# bug-1942: `LAMBDA(i AS Integer) -> i = 2` is parsed as an assignment-bodied lambda; the program fails with three cascading errors and the one root-cause diagnostic comes last with no hint that `=` was read as assignment

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (diagnostic ordering/cascade; misleading parse)

Status: Open
Regression Test: (proposed) tests/syntax/lambda/equality-body-read-as-assignment-invalid — the three programs below, golden pinning one located diagnostic each (first, not last) that names the `(a = b)` spelling

Found by: bug hunt 2026-11-11 (X)

A lambda body of the form `name = <expr>` is an assignment (documented in `mfb man lambda`:
"An assignment-bodied lambda ... its result type is Nothing"). The lookahead is purely
syntactic — `Identifier` followed by `=` — so the overwhelmingly common predicate shape
`LAMBDA(x AS T) -> x = needle` (filter, any, all, findIndex, …) is read as "assign `needle` to
the parameter `x`", typed `FUNC(T) AS Nothing`, and refused. The refusal is correct in
isolation (a parameter is immutable), but the user sees:

1. a `TYPE_CALL_ARGUMENT_MISMATCH` saying the lambda is `FUNC(P) AS Nothing` where
   `FUNC(T) AS Boolean` was expected,
2. a `TYPE_UNKNOWN_VALUE` for the binding,
3. one more `TYPE_CALL_ARGUMENT_MISMATCH` (`toString` of `Unknown`) on the next line,
4. and only then `TYPE_ASSIGN_REQUIRES_MUT: Binding `i` is immutable and cannot be assigned.`

Nothing in any of the four says the `=` was taken as an assignment or that `(x = needle)` is
the spelling for equality (which does work). Diagnostics 2 and 3 are the `Unknown`-behind-a-
reported-error cascade; diagnostic 4 is the root cause and is emitted after them because it
is found while checking the lambda body, after the call site that uses the lambda's type.

**The single correct behavior a fix produces:** one diagnostic, first, at the lambda,
stating that an `identifier = expr` body is an assignment and that the parameter cannot be
assigned, with the hint "to compare, write `(i = 2)`"; the call-site mismatch and the
`Unknown` cascade are suppressed behind it.

References:

- `./mfb man lambda` — "An assignment-bodied lambda may only assign a local binding"; "Use an
  assignment as the body (its result type is Nothing, matching FUNC(T) AS Nothing)".
- `.ai/codegen-invariants.md` "Left unchecked in a type check means `Unknown`" / bug-937 (an
  `Unknown` that follows a reported error must not produce a second report).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET c = collections::filter([1, 2, 2], LAMBDA(i AS Integer) -> i = 2)
  io::print(toString(len(c)))
END FUNC
```

- Observed (order as printed):
  ```
  ./src/main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ...
                 Call to `collections.filter` has argument type(s) (List OF Integer, FUNC(Integer) AS Nothing), expected List OF T, FUNC(T) AS Boolean.
  ./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `c` does not have a known type.
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ...
                 Call to `toString` has argument type(s) (Unknown), expected ...
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ...
                 Call to `len` has argument type(s) (Unknown), expected ...
  ./src/main.mfb:4 error[2-203-0048 TYPE_ASSIGN_REQUIRES_MUT]: assignment target must be mutable
                 Binding `i` is immutable and cannot be assigned.
  ```
- Expected: one located diagnostic at line 4 (the lambda) naming the assignment reading and
  the `(i = 2)` spelling; no `Unknown` cascade.

Same mechanism with a declared type:

```
  LET f AS FUNC(Integer) AS Boolean = LAMBDA(i AS Integer) -> i = 2
```

- Observed: `TYPE_BINDING_MISMATCH: Binding `f` has initializer type FUNC(Integer) AS Nothing,
  expected FUNC(Integer) AS Boolean.` then `TYPE_ASSIGN_REQUIRES_MUT`.

Contrast cases that work today:

- `LAMBDA(i AS Integer) -> (i = 2)` — parenthesized: equality, `FUNC(Integer) AS Boolean`,
  filter returns 2 elements.
- `LAMBDA(i AS Integer) -> i <> 2` and `LAMBDA(p AS P) -> p <> needle` — `<>` has no
  assignment reading, so they type as Boolean.
- `forEach(items, LAMBDA(x AS Integer) -> total = total + x)` with `MUT total` — the intended
  assignment-bodied use, unaffected.

## Root Cause

`src/ast/expr/mod.rs:parse_lambda` decides `assign_target` from a two-token lookahead
(`Identifier`, `Equal`) with no knowledge of whether the identifier is a parameter of the
lambda (never assignable) or a local that could be. The verifier then reports the call-site
type mismatch while checking the enclosing statement, and reaches the lambda body — where
`TYPE_ASSIGN_REQUIRES_MUT` fires — afterwards (`src/ir/verify/ops.rs` / the lambda body walk),
so the root cause is printed last. The `TYPE_UNKNOWN_VALUE` and the `Unknown`-argument
mismatches on the next line are the bug-937 class cascade behind the first report.

## Goal

- When the lookahead identifier is one of the lambda's own parameters, the parser (or the
  lowering) reports the assignment reading at the lambda with the `(a = b)` hint and does not
  produce a `Nothing`-typed lambda that the call site then reports.
- No `Unknown` cascade from a lambda whose body was already reported.

### Non-goals (must NOT change)

- Assignment-bodied lambdas over a local `MUT` (the documented `forEach` idiom) keep working.
- The statement-level `identifier =` assignment lookahead.
- Do not change the language so that `-> x = y` means equality; the man page documents the
  assignment reading. Only the diagnostic changes.

## Blast Radius

- `src/ast/expr/mod.rs:parse_lambda` — fixed by this bug (parameter-name check and hint).
- `src/ir/verify` call-argument mismatch vs lambda-body check ordering — fixed by this bug
  (suppress the call-site mismatch when the lambda body already reported, or type the lambda
  `Unknown` so the bug-937 rule suppresses the follow-ons).
- `mfb man lambda` — add the one sentence: "`-> a = b` is an assignment; write `-> (a = b)` to
  compare."

## Fix Design

Cheapest correct shape: in `parse_lambda`, when `assign_target` names one of `params`, emit a
parse-time diagnostic (new rule or `TYPE_ASSIGN_REQUIRES_MUT` with the hint) and treat the
body as the equality expression so inference proceeds and no cascade follows. Alternative
(rejected as larger): reorder verifier passes so lambda bodies are checked before the enclosing
call — fixes the order but not the missing hint.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the syntax fixture with the three shapes (filter predicate, declared `FUNC` binding,
      `any`/`all` predicate); record today's five-diagnostic golden as the failing baseline.

Acceptance: fixture shows the cascade and the last-position root cause.
Commit: —

### Phase 2 — the fix

- [ ] Parameter-name check and hint in `parse_lambda`; ensure no `Nothing` lambda type leaks to
      the call site.
- [ ] Man page sentence.

Acceptance: one diagnostic per program, first, with the hint; `forEach` assignment fixtures
unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-baseline only the new fixture; syntax and lambda golden gates.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the new syntax fixture.
- Runtime proof: the contrast `(i = 2)` program still prints `2`.
- Doc sync: `mfb man lambda`.
- Landing gate: syntax golden gate, `tests/rt-behavior/lambda*`.
- Full tier: the scheduled background run.

## Open Decisions

- Whether to fold the hint into `TYPE_ASSIGN_REQUIRES_MUT` or add a dedicated rule id —
  recommend a dedicated id so the fixture can pin it.

## Summary

The parse is documented; the bug is the user experience of the most common predicate shape: a
late, hint-less root cause behind three cascades. The fix is local to the lambda parser plus
cascade suppression.
