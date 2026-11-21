# bug-1769: a type error in a binding's initializer is never reported when the binding later feeds a source-generic call — only the cascade "cannot infer template arguments from `Unknown`" appears (monomorphization aborts the front end before `ir::verify` runs)

> **Cause (coordinator, phase 41).** Same cause as 1544 (front end monomorphizes before it verifies and a monomorphization failure returns early, dropping the verify-stage root error): one fix in the front-end sequencing, shared by both bugs. This doc pins the mechanism; 1544 is the lambda-body instance.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Correctness (diagnostic missing; the reported error names the wrong line and an unfollowable fix)

Status: Fixed (bug-staging-60, agent B)
Regression Test: tests/syntax/monomorph/template-cascade-keeps-root-error-invalid
Found by: bug hunt 2026-11-11 (f6)

When a `LET g = <call>` initializer has an ordinary type error (wrong arity, wrong argument
type) and `g` is later passed — directly or through `keys`/a lambda capture — to a
*source-generic* helper (`collections::sort`, `sortBy`, `groupBy`, …) or a user template,
the build reports **only** the template call's inference failure on the later line
("cannot infer template arguments from `Unknown`" / "cannot infer template argument(s) `U`
… Supply them at a position the arguments determine"). The real error on the initializer
line is never printed. Replace the template call with a native helper (`len(keys(g))`,
`g + 1.0`) and the root error is reported normally (plus the expected `TYPE_UNKNOWN_VALUE`
cascade). The user is sent to the wrong line with advice that cannot be followed.

This generalizes bug-1544 (which observed the same suppression for an error *inside a
lambda body* passed to a source generic) and pins the mechanism: the front end
monomorphizes before it verifies, and a monomorphization failure returns early.

**The single correct behavior a fix produces:** the initializer's own diagnostic
(`TYPE_CALL_ARITY_MISMATCH: Call to collections.groupBy has 2 argument(s), expected 3.` on
line 5 in the first repro; `TYPE_CALL_ARGUMENT_MISMATCH: Call to collections.get has argument
type(s) (List OF Float, String) …` on line 5 in the second) is reported whether or not the
binding later reaches a template call; the inference cascade may follow it but never
replaces it.

References:

- `mfb spec diagnostics rule-codes` — `TYPE_CALL_ARITY_MISMATCH`/`TYPE_CALL_ARGUMENT_MISMATCH`
  are reported at the offending call; a cascade (`TYPE_UNKNOWN_VALUE`) follows the root.
- `src/cli/build/front_end.rs` module doc: "parse, the TESTING lowering, resolve, monomorphize,
  re-resolve, entry validation, the shape pass, lowering, and `ir::verify` — one sequence".
- bug-1544 (open): the lambda-body instance of the same suppression; its Root Cause is
  "Not pinned. Hypothesis: template inference runs before the IR verifier … and aborts the
  build without the verifier ever visiting the lambda" — this document confirms that
  hypothesis with a non-lambda trigger.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Repro 1 — wrong arity hidden:

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET xs AS List OF Float = [1.5, 2.5, 1.25]
  LET g = collections::groupBy(xs, LAMBDA(x AS Float) -> x)
  io::print(toString(len(collections::sort(collections::keys(g)))))
END FUNC
```

- Observed (complete diagnostic output):
  ```
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections::sort` cannot infer template arguments from `Unknown`.
  ```
- Expected: the line-5 root error. Measured by changing line 6 to
  `io::print(toString(len(collections::keys(g))))` (no template call), which reports:
  ```
  ./src/main.mfb:5 error[2-203-0022 TYPE_CALL_ARITY_MISMATCH]: function call has the wrong number of arguments
                 Call to `collections.groupBy` has 2 argument(s), expected 3.
  ./src/main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `g` does not have a known type.
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `toString` has argument type(s) (Unknown) ...
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `len` has argument type(s) (Unknown) ...
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: ... `collections.keys` has argument type(s) (Unknown) ...
  ```

Repro 2 — wrong argument type hidden behind a lambda capture:

```
IMPORT io
IMPORT collections
FUNC main() AS Nothing
  LET xs AS List OF Float = [1.5, 2.5, 1.25]
  LET g = collections::get(xs, "zero")
  io::print(toString(collections::get(collections::sortBy(xs, LAMBDA(x AS Float) -> x + g), 0)))
END FUNC
```

- Observed (complete):
  ```
  ./src/main.mfb:6 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections::sortBy` cannot infer template argument(s) `U` from its arguments (they appear only in the return type). Supply them at a position the arguments determine.
  ```
- Expected: the line-5 root error, as reported when line 6 is `io::print(toString(g + 1.0))`:
  ```
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `collections.get` has argument type(s) (List OF Float, String), expected List OF T, Integer or Map OF K TO V, K.
  ./src/main.mfb:5 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `g` does not have a known type.
  ```

Contrast: an error the *resolver* reports (`LET g = nosuch(xs)` then `sort(g)`) is not
hidden — `SYMBOL_UNKNOWN_IDENTIFIER: Callable nosuch is not a top-level function` appears —
because resolve runs before monomorphization.

## Root Cause

`src/cli/build/front_end.rs:front_end` runs the stages in the order its module doc states:
resolve → `monomorph::monomorphize_project(location, &generic_hir)?` (the `?` returns
`Err(())` as soon as the monomorphizer reports) → … → `ir::verify_source_diagnostics`. The
arity/argument-type rules live in `ir::verify` (`src/ir/verify/calls.rs`, which emits
`TYPE_CALL_ARITY_MISMATCH` and `TYPE_CALL_ARGUMENT_MISMATCH`), so when a binding's initializer
is ill-typed, the monomorphizer sees the binding as `Unknown`, fails to bind the template
(`src/monomorph/lower/instantiate.rs:report_binding_failure`, `TemplateBindFailure::Mismatch`
/ `Unbound`), and the front end returns before verify ever runs over the function. With no
template call in the function, monomorphization succeeds and verify reports the root error.

## Goal

- Both repros report their line-5 root diagnostic (the cascade may also appear).

### Non-goals (must NOT change)

- The inference rules; the wording of a genuine inference failure.
- Resolver-stage diagnostics, which already precede monomorphization.

## Blast Radius

- Every source-generic member (`sort`, `sortBy`, `groupBy`, `any`, `all`, `findIndex`, …,
  the spec's "Source generics" list) and every user `FUNC … OF T` call site — fixed by this
  bug.
- bug-1544's lambda-body case — the same early return; a fix here should be measured against
  its repro too.
- Native helpers — unaffected (typed by verify, which still runs when monomorphization
  succeeds).

## Fix Design

Either (a) run `ir::verify`'s type rules over the generic HIR (or a verify-lite pass for
call arity/argument types) before monomorphization, so the root error is collected and
reported alongside the inference failure; or (b) on a monomorphization failure, continue to
verify the functions that did not need instantiation and report both. (a) is preferred: it
also fixes bug-1544's lambda-body case. Rejected: teaching the monomorphizer to re-derive
the type-check messages — two censuses of one rule (cf. bug-811's lesson in
`src/ir/fallible.rs`).

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add tests/syntax/diagnostics/template-cascade-keeps-root-error-invalid with both repros;
      golden records the current (cascade-only) output and is marked failing.
- [ ] List the diagnostics `ir::verify` owns that a monomorphization failure can hide.

Acceptance: the test fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Reorder or split the front end so the root diagnostic is produced before the early
      return; keep the inference message as a follow-on.

Acceptance: both repros print their line-5 root error; bug-1544's repro reports the lambda
body's error.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Re-baseline only the syntax goldens whose output gains the root error; run
      `scripts/test-accept.sh` in full before any re-baseline.

Acceptance: gates green; every golden delta is an added root diagnostic, never a removed one.
Commit: —

## Validation Plan

- Regression test(s): the syntax test above.
- Runtime proof: n/a (compile-time diagnostics).
- Doc sync: `mfb spec diagnostics` if the stage order is documented there; otherwise none.
- Landing gate: landing tier plus `tests/syntax` scope.

## Open Decisions

- Whether the inference cascade should be suppressed entirely when the argument's type is
  `Unknown` because of an earlier error (recommended: keep it but after the root).

## Summary

Risk is in the front-end stage ordering; the diagnostics content itself already exists.

## Fix (bug-staging-60, agent B; bug-1544 and bug-1769 are ONE fix)

Cause confirmed: `front_end` took `monomorph::monomorphize_project(..)?` and returned
at the first refusal, so `ir::shape` / `ir::verify` never ran over the partial program.
The monomorphizer now returns a `MonomorphOutcome` (`src/monomorph/mod.rs:
monomorphize_project_checked`). A refusal of a template call whose argument type the
monomorphizer cannot vouch for (a type with an `Unknown` part: a binding whose initializer
is ill-typed; or a lambda, whose type comes from a body `ir::verify` judges) is
`RefusedOverUncheckedArgument(partial project)`; the front end then skips the second
resolver pass (it would call the refused template "not a top-level function", a cascade of
the refusal), runs entry validation, shape, lowering and `ir::verify` as usual, and fails
the build at the end whatever they found. Every other refusal (limits, ambiguity, a
template whose known argument types do not bind) still stops at the refusal exactly as
before, so no genuine-refusal output moves except as listed below.

Order of the output: the refusal first (it is rendered when found), then shape's and
verify's stream: the lambda body's / initializer's root error at its own line, then the
cascade verify itself prints for a native helper in the same position (a duplicate call
mismatch, `TYPE_UNKNOWN_VALUE`).

Regression tests (new fixtures, goldens created with `scripts/test-fast.sh --accept`):
`tests/syntax/collections/generic-hof-lambda-body-error-invalid` (1544: `any`, `all`,
`findIndex`, a user template, `+` body, and a `filter` line whose errors survive) and
`tests/syntax/monomorph/template-cascade-keeps-root-error-invalid` (1769: both repros).

Existing golden that moves: `tests/syntax/monomorph/template-func-argument-mismatch-spelling-invalid`
gains one line, `TYPE_CALL_ARGUMENT_MISMATCH` "Call to `toString` has argument type(s)
(Unknown)" at the consumer of the refused call. The refused call there has a lambda
argument, so the checks now run, and the refused call's result is `Unknown` to its
consumer, a cascade of the refusal (the same one a native helper's refusal prints).
Not edited: the coordinator proves and regenerates it.
