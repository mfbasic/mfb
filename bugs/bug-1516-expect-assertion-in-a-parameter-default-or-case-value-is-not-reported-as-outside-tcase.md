# bug-1516: an `expect*` assertion in a parameter default or a `CASE` value is not reported as `TESTING_EXPECT_OUTSIDE_TCASE` — the build fails with an unrelated type error instead

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics quality (wrong diagnostic)

Status: Open
Regression Test: (proposed) tests/syntax/testing/expect-outside-tcase-in-default-and-case-value (two programs; each expects TESTING_EXPECT_OUTSIDE_TCASE at the assertion's line)

Found by: bug hunt 2026-11-11 (a5)

An assertion builtin (`expectEqual`, `expectInteger`, …) outside a `TCASE` body is
`TESTING_EXPECT_OUTSIDE_TCASE` ("`expectEqual` is a test assertion and is valid only inside a
TCASE body."). The placement check finds it in function bodies, function `TRAP` bodies, inline
handlers, guards, lambdas and top-level initializers, but not in a parameter default or a
`CASE` value. Those programs are rejected later with a type error that does not mention the
real problem (`Default value for `g` has type FUNC() AS Unknown`, `Default value for `x` does
not have a known type`, `CASE pattern has type Integer, expected Nothing`).

**The single correct behavior a fix produces:** each program below reports
`TESTING_EXPECT_OUTSIDE_TCASE` at the assertion's line, as the lambda-in-`LET` twin does.

References:

- `mfb spec language test-framework`: "The assertion builtins are valid only inside a TCASE
  body (using one elsewhere is TESTING_EXPECT_OUTSIDE_TCASE)."
- `src/testing/desugar/placement.rs:validate_expect_placement` doc: "every other item —
  top-level bindings and ordinary FUNC bodies — is walked for stray assertion calls".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

Default (`/tmp/bughunt/walkers/c/x1`):

```
IMPORT io
FUNC run(g AS FUNC() AS Nothing = LAMBDA() -> expectEqual(1, 2)) AS Nothing
  g()
END FUNC
FUNC main() AS Nothing
  run()
  io::print("done")
END FUNC
```

- Observed: `./src/main.mfb:2 error[2-203-0027 TYPE_DEFAULT_VALUE_MISMATCH]: default parameter value has the wrong type / Default value for `g` has type FUNC() AS Unknown, expected FUNC() AS Nothing.`
- Expected: `src/main.mfb:2 error[2-208-0001 TESTING_EXPECT_OUTSIDE_TCASE] … `expectEqual` is a test assertion and is valid only inside a TCASE body.`

`/tmp/bughunt/walkers/c/x5`, `FUNC run(x AS Integer = len(toString(expectEqual(1, 2))))` —
`error[2-203-0043 TYPE_UNKNOWN_VALUE] … Default value for `x` does not have a known type.`

CASE value (`/tmp/bughunt/walkers/c/x4`): `LET n = NOTHING` / `MATCH n` /
`CASE 1, expectEqual(1, 2) : io::print("x")` —
`error[2-203-0049 TYPE_MATCH_PATTERN_MISMATCH] … CASE pattern has type Integer, expected Nothing.`

Contrast (`/tmp/bughunt/walkers/c/x3`): `LET g = LAMBDA() -> expectEqual(1, 2)` in `main` —
`src/main.mfb:3 error[2-208-0001 TESTING_EXPECT_OUTSIDE_TCASE] … valid only inside a TCASE body.`

## Root Cause

`src/testing/desugar/placement.rs`: `validate_expect_placement` walks `function.body`,
`function.trap` and binding initializers but never `function.params[].default`, and
`walk_statement`'s `Statement::Match` arm walks the scrutinee, `case.guard` and `case.body`
but not `MatchPattern::Literal` / `OneOf` values.

## Goal

- Both programs report `TESTING_EXPECT_OUTSIDE_TCASE` at line 2 / line 5.

## Blast Radius

- `placement.rs:validate_expect_placement`, `placement.rs:walk_statement` — fixed by this bug.

## Summary

Two missing traversals in the placement check.
