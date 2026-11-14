# bug-1693: a user `FUNC` named like an assertion builtin (`FUNC expectEqual(label AS String, a AS Integer, b AS Integer)`) is accepted, but every call to it is taken as the assertion — `TESTING_EXPECT_OUTSIDE_TCASE` in `main`, `TESTING_EXPECT_ARITY` in a TCASE

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (a valid declaration is accepted but cannot be called; misleading diagnostics)

Status: Open
Regression Test: (proposed) `tests/rt-behavior/testing/user-func-named-expect-rt` (the 3-argument user `expectEqual` is callable from `main` and from a TCASE) — or, if the owner reserves the names, `tests/syntax/testing/user-func-named-expect-invalid` pinning one diagnostic at the declaration
Found by: bug hunt 2026-11-11 (g5)

The assertion names (`expectEqual`, `expectNEqual`, `expectInteger`, …, `expectTrap`,
`expectNTrap`) are "unqualified global builtins" (`mfb man testing`). A program may
declare its own `FUNC expectEqual(...)`. The declaration is accepted with no warning,
and a program that never calls it builds. But **every call** to that name is
intercepted as the assertion, whatever its arity and argument types:

- In `FUNC main`: `expectEqual("totals", 1, 2)` is `TESTING_EXPECT_OUTSIDE_TCASE` —
  "`expectEqual` is a test assertion and is valid only inside a TCASE body". The
  program's own helper can never be called.
- In a TCASE: the same call is `TESTING_EXPECT_ARITY` + `TESTING_EXPECT_INCOMPARABLE`
  + `TYPE_BINARY_OPERATOR_MISMATCH` (three errors on one line, the last from the
  expansion's generated `=`).

Other global builtins do not behave this way. A user `FUNC typeName(a AS Integer, b AS
Integer) AS String` is an ordinary overload, and `typeName(1, 2)` calls it and prints
`user`. The language therefore lets a user overload a global builtin name, except for
these twelve names, where the overload is accepted at declaration and refused at every
call. §22 states that only `TESTING` is reserved, and that TGROUP/TCASE are contextual
"so existing programs that use them as identifiers are unaffected". A program with an
existing `expectEqual` helper (a common name in validation code) is affected.

**Correct behavior** (owner decision; the first is recommended for consistency with
`typeName`): a user `FUNC` whose signature does not match an assertion form is an
ordinary overload. `expectEqual("totals", 1, 2)` calls it, in `main` and in a TCASE.
The assertion expansion applies only to calls that resolve to the builtin. The
alternative is to reserve the twelve names and reject the declaration with one located
diagnostic at the `FUNC` line, and to say so in §22. Either way, no declaration may be
accepted and then be impossible to call.

References:

- `mfb spec language test-framework` "Structure": "Only TESTING is a reserved keyword.
  TGROUP and TCASE are contextual … so existing programs that use them as identifiers
  are unaffected."
- `mfb man testing`: "These are unqualified global builtins: you write them as bare
  names".
- `mfb spec language functions` "Overloading": user overloads by signature.
- bug-1481 (open): generated driver names collide with user functions. That is a
  different set of names (`__mfb_test_case_<n>`), with the same class of hazard.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

' An application helper that predates the test framework.
FUNC expectEqual(label AS String, a AS Integer, b AS Integer) AS Nothing
  IF a <> b THEN
    io::print(label & ": mismatch")
  END IF
END FUNC

FUNC main() AS Nothing
  expectEqual("totals", 1, 2)
END FUNC
```

```
$ mfb init n9   # src/main.mfb as above
$ cd n9 && mfb build -q .; echo "exit=$?"
src/main.mfb:11 error[2-208-0001 TESTING_EXPECT_OUTSIDE_TCASE]: assertion builtins are valid only inside a TCASE body
               `expectEqual` is a test assertion and is valid only inside a TCASE body.
exit=1
```

The same helper called from a TCASE (`expectEqual("totals", 1, 2)`) under `mfb test`:

```
./src/main.mfb:16 error[2-208-0002 TESTING_EXPECT_ARITY]: assertion builtin called with the wrong number of arguments
./src/main.mfb:16 error[2-208-0003 TESTING_EXPECT_INCOMPARABLE]: expectEqual/expectNEqual operands must be comparable with `=`
./src/main.mfb:16 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: binary operator operands have incompatible types
```

- Expected (recommended option): both builds succeed; `main` prints `totals:
  mismatch`.

Contrast: with the call in `main` replaced by `io::print("unused")`, the program builds
(`Wrote executable to ./build/n9.out`), so the declaration itself is accepted. A user
`FUNC typeName(a AS Integer, b AS Integer) AS String` called as `typeName(1, 2)` prints
`user`.

## Root Cause

Every stage keys the assertion on the bare **name**, before any overload resolution:

- `src/testing/desugar/placement.rs:validate_expect_placement` reports any call named
  like an assertion outside a TCASE.
- `src/resolver/resolution/body.rs` (the `is_testing_call(callee)` arm) skips
  resolution for the name, so the user function is never selected.
- `src/ir/shape/calls.rs:check_call_shape` routes the name to `check_expect_call`, and
  `src/ir/lower/statement.rs` expands it (`crate::testing::expand_expect`).

No stage asks whether a visible user function with a matching signature exists.

## Goal

- Under the chosen option, the repro has exactly the behavior stated, and the plain
  assertion forms are unchanged.

### Non-goals (must NOT change)

- The assertion builtins' behavior inside TCASE bodies when no user overload matches.
- Package-qualified calls (`pkg::expectEqual(...)`), which do not go through these
  bare-name checks.

## Blast Radius

- The four sites in Root Cause — all key on `codegen::builtins_testing::is_testing_call`.
- `src/codegen/builtins/general` builtins — unaffected (they resolve through the
  overload set, as the `typeName` contrast shows).

## Open Decisions

- Overloadable (recommended; matches every other global builtin) vs. reserved names with
  a declaration-site diagnostic.
