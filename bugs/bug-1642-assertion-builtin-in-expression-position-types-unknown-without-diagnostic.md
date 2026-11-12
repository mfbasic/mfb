# bug-1642: an assertion builtin in a non-statement position inside a TCASE (lambda body, call argument, LET initializer) is left `Unknown` with no root diagnostic

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (missing diagnostic; a clean `Unknown` reaches a builtin argument and a binding — bug-937's stop condition)

Status: Open
Regression Test: (proposed) golden `tests/syntax/testing/testing-expect-expression-position-invalid` — one assertion each as a `LET` initializer, a `toString(...)` argument, and a `LAMBDA` body, pinning exactly one located root diagnostic per line and no `TYPE_UNKNOWN_VALUE` / `TYPE_CALL_ARGUMENT_MISMATCH` cascade

Found by: bug hunt 2026-11-11 (H)

`mfb spec language test-framework` "Assertion builtins": "Each produces Nothing". The TESTING
lowering only honours that for a call that is the whole statement:
`src/ir/lower/statement.rs` expands `is_testing_call(callee)` inside the `HirStatement::Expression`
arm (`crate::testing::expand_expect(...)`) and nowhere else. An assertion in any other
position inside a TCASE — a `LET` initializer, a call argument, a `LAMBDA` body — is never
expanded and never rejected: `validate_expect_placement` (`src/testing/desugar/placement.rs`)
accepts it (it is textually inside the TCASE), the resolver does not report it (the name is
reserved for the desugar: `src/resolver/resolution/body.rs:438`), and the call types `Unknown`.
What the user sees is only the downstream cascade — `TYPE_UNKNOWN_VALUE "Initializer for
binding `x` does not have a known type."` or `TYPE_CALL_ARGUMENT_MISMATCH "Call to `toString`
has argument type(s) (Unknown)"` — with nothing pointing at the assertion. `.ai/codegen-invariants.md`
"Left unchecked in a type check means `Unknown`" and bug-937's cause note ("If a clean
`Unknown` (no error behind it) can reach a builtin on the source path, STOP and report") name
this hazard exactly.

The correct behavior a fix produces (one of two, decided below): a located root diagnostic at
the assertion stating that an assertion builtin is a statement and cannot be used as a value
(recommended), **or** the call types `Nothing` and expands in every position. Either way, no
`Unknown` escapes and the cascade disappears.

References:

- `mfb spec language test-framework` "Assertion builtins" — "Each produces Nothing; the first
  failed assertion aborts its case"; "The assertion builtins are valid only inside a TCASE body
  (using one elsewhere is TESTING_EXPECT_OUTSIDE_TCASE)".
- `bugs/bug-937-unknown-field-cascades-into-builtin-arg-and-binding-errors.md` — the
  one-error/one-report rule and the clean-`Unknown` stop condition.
- `.ai/codegen-invariants.md` "Left unchecked in a type check means `Unknown`".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
mfb init /tmp/pt4
cat > /tmp/pt4/src/main.mfb <<'EOF'
IMPORT io
FUNC main() AS Nothing
  io::print("main")
END FUNC
TESTING
  TGROUP "g"
    TCASE "lambda"
      LET f = LAMBDA(n AS Integer) -> expectInteger(n, 1)
      f(1)
    END TCASE
    TCASE "nested-arg"
      LET s = toString(expectInteger(1, 1))
    END TCASE
    TCASE "let"
      LET x = expectInteger(1, 1)
    END TCASE
  END TGROUP
END TESTING
EOF
mfb test /tmp/pt4
```

- Observed (header + detail lines only):
  ```
  pt4/src/main.mfb:8 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `f` does not have a known type.
  pt4/src/main.mfb:12 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: function call argument type does not match parameter type
                 Call to `toString` has argument type(s) (Unknown), expected Integer, Float[, Integer], …
  pt4/src/main.mfb:12 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `s` does not have a known type.
  pt4/src/main.mfb:15 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined
                 Initializer for binding `x` does not have a known type.
  ```
  No diagnostic names `expectInteger`; line 12 reports the same `Unknown` twice.
- Expected: one located diagnostic per assertion naming it (a `TESTING_*` rule: an assertion
  builtin is a statement and has no value), and nothing else.

Contrast cases (same binary):

- `expectInteger(1, 1) : expectInteger(2, 2)` as statements, inside `IF`/`FOR` bodies within a
  TCASE: expand and run (`[P]`).
- `LET g = LAMBDA(n AS Integer) -> io::print(toString(n))` in `main`: a `Nothing`-typed lambda
  body is legal and builds, so the lambda case above is not a lambda restriction.
- `expectInteger(1, 1)` in `main` (outside any TCASE): `TESTING_EXPECT_OUTSIDE_TCASE` — the
  placement check does report position when the position is "outside TCASE"; it has no notion
  of "inside TCASE but not a statement".

## Root Cause

`src/ir/lower/statement.rs` (the `HirStatement::Expression` arm, `is_testing_call(callee)` →
`expand_expect`) is the only place an assertion call is given meaning. An assertion call in
expression position reaches ordinary call lowering/typing with a callee that is neither a
user FUNC nor a general builtin, so `expression_type` yields `Unknown` with no report (the
resolver deliberately leaves the name alone — `src/resolver/resolution/body.rs:438` — "by
`crate::testing::validate_expect_placement`", which only checks the TCASE boundary). The
shape pass's assertion checks (`src/ir/shape/expressions.rs`, `is_equality_assert` …) run only
for the statement form too.

## Goal

- Every assertion-builtin call that is not a whole statement inside a TCASE body produces
  exactly one located diagnostic at the call; no `Unknown` from it reaches a binding, a
  builtin argument, or a lambda result.

### Non-goals (must NOT change)

- The statement form's lowering, the failure rendering (bug-879), and `TESTING_EXPECT_OUTSIDE_TCASE`.
- Do not fix this by making the resolver report `SYMBOL_UNKNOWN_IDENTIFIER` for the name — that
  would mis-describe a reserved builtin as an unknown function.

## Blast Radius

- `src/testing/desugar/placement.rs:walk_expression` — the natural owner: it already walks every
  expression position and knows the TCASE boundary; latent, same hazard — fixed by this bug.
- `src/ir/lower/statement.rs` assertion arm — unaffected (statement form stays).
- `src/ir/shape/expressions.rs` assertion checks — unaffected.

## Fix Design

Recommended: in `validate_expect_placement`, when walking a TCASE body, treat an assertion call
found anywhere other than as the direct `Statement::Expression` as a positional error and
report a new `TESTING_*` rule ("an assertion builtin is a statement; it has no value") at the
call line — the walker already has `found`/the line and reports `TESTING_EXPECT_OUTSIDE_TCASE`
in the sibling situation (fix the path per bug-1641 in the same pass). Rejected alternative:
expanding the assertion in expression position to a `Nothing`-typed block expression — the HIR
has no block-expression form, and "an assertion aborts its case" has no meaning mid-expression.
A new rule code needs a registry row (`mfb spec diagnostics rule-codes`, the 2-208 range) and a
spec sentence in `test-framework` "Assertion builtins".

## Phases

### Phase 1 — failing test

- [ ] Add the golden above; confirm it pins the current cascade (RED against the intended log).

### Phase 2 — the fix

- [ ] Report the positional error in `placement.rs`; add the rule and the spec sentence.

### Phase 3 — validation

- [ ] `testing-placement-invalid`, `testing-assert-invalid`, `testing-run-valid` goldens unchanged;
      the new golden pins one diagnostic per line.

## Validation Plan

- Regression test(s): the new golden; a unit test in `src/testing/desugar/mod.rs` next to
  `validate_flags_a_stray_assertion_outside_a_tcase`.
- Runtime proof: the reproduction prints three located root diagnostics and no `Unknown` text.
- Doc sync: `mfb spec language test-framework` (assertions are statements), `mfb spec
  diagnostics rule-codes` (new row).
- Landing gate: `cargo test testing::desugar`, `scripts/test-accept.sh` (syntax/testing).

## Summary

The desugar only recognises the statement form and nothing rejects the others, so the
assertion silently becomes `Unknown`. The fix is a positional check in the walker that
already exists; the only design choice is the rule's wording.
