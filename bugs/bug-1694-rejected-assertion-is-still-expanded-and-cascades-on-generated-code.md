# bug-1694: an assertion already rejected by its TESTING_* check is still expanded and type-checked, adding a second error about code the user never wrote (`Operator \`<>\` requires compatible comparable operands, got Integer and String` for `expectTrap(boom(), "5")`)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (one mistake, two errors; the second describes the synthesized expansion)

Status: Open
Regression Test: (proposed) golden `tests/syntax/testing/testing-expect-rejected-no-cascade-invalid` — the repro must report exactly `TESTING_EXPECT_CODE_TYPE` at 15, `TESTING_EXPECT_INCOMPARABLE` + 2×`TESTING_EXPECT_NOT_PRINTABLE` at 19, `TESTING_EXPECT_INCOMPARABLE` at 22, and no `TYPE_*` diagnostics
Found by: bug hunt 2026-11-11 (g5)

The assertion argument checks (`TESTING_EXPECT_CODE_TYPE`, `TESTING_EXPECT_INCOMPARABLE`,
`TESTING_EXPECT_ARITY`) run in the shape pass and report the user's mistake correctly.
The same call is then expanded into its MFBASIC desugaring (`LET $a = …`, `IF $a = $e
THEN FAIL …`, or for `expectTrap` with a code `IF $code <> expected …`) and that
generated code goes through the type checker. The comparison the user never wrote is
rejected a second time, with an ordinary `TYPE_*` rule. These second errors:

- name an operator that does not appear in the source (`expectTrap(boom(), "5")` →
  "Operator `<>` requires compatible comparable operands, got Integer and String"),
- are printed after all shape-pass diagnostics, so the error list is out of line order
  (15, 19, 22, then 15, 19, 22 again),
- double the error count for each rejected assertion.

bug-937 sets the rule that one source error makes one
report. The same pattern appears with a user FUNC named like an assertion (bug-1693):
its arity error gets `TYPE_BINARY_OPERATOR_MISMATCH` from the expansion.

**Correct behavior:** an assertion call that drew a TESTING_* argument diagnostic is not
expanded (or its expansion is not verified). The repro reports exactly the shape-pass
diagnostics, in line order, and no `TYPE_REQUIRES_COMPARABLE` /
`TYPE_BINARY_OPERATOR_MISMATCH`.

References:

- `mfb spec language test-framework` "Assertion builtins": the TESTING_* rules are
  *the* diagnostics for these argument errors.
- `bugs/bug-937-unknown-field-cascades-into-builtin-arg-and-binding-errors.md` (one-error/one-report rule).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

FUNC boom() AS Integer
  FAIL error(5, "boom")
  RETURN 0
END FUNC

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "g"
    TCASE "string code"
      expectTrap(boom(), "5")
    END TCASE
    TCASE "incomparable lists"
      LET a AS List OF Integer = [1]
      expectEqual(a, a)
    END TCASE
    TCASE "wrong operand types"
      expectEqual("a", 1)
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n10   # src/main.mfb as above
$ cd n10 && mfb test . 2>&1 | grep -E '^\./|^ {15}'
./src/main.mfb:15 error[2-208-0005 TESTING_EXPECT_CODE_TYPE]: expectTrap expected-code argument must be an Integer
               `expectTrap` expected-code argument must be an Integer; got String.
./src/main.mfb:19 error[2-208-0003 TESTING_EXPECT_INCOMPARABLE]: expectEqual/expectNEqual operands must be comparable with `=`
               `expectEqual` operands must be comparable with `=`; got List OF Integer and List OF Integer.
./src/main.mfb:19 error[2-208-0004 TESTING_EXPECT_NOT_PRINTABLE]: expectEqual/expectNEqual operands must be printable for the failure message
               `expectEqual` operands must be printable (a scalar, String, Byte, or List OF Byte); got List OF Integer.
./src/main.mfb:19 error[2-208-0004 TESTING_EXPECT_NOT_PRINTABLE]: expectEqual/expectNEqual operands must be printable for the failure message
               `expectEqual` operands must be printable (a scalar, String, Byte, or List OF Byte); got List OF Integer.
./src/main.mfb:22 error[2-208-0003 TESTING_EXPECT_INCOMPARABLE]: expectEqual/expectNEqual operands must be comparable with `=`
               `expectEqual` operands must be comparable with `=`; got String and Integer.
./src/main.mfb:15 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: binary operator operands have incompatible types
               Operator `<>` requires compatible comparable operands, got Integer and String.
./src/main.mfb:19 error[2-203-0061 TYPE_REQUIRES_COMPARABLE]: operation requires a comparable type
               Operator `=` requires compatible comparable operands, got List OF Integer and List OF Integer.
./src/main.mfb:22 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: binary operator operands have incompatible types
               Operator `=` requires compatible comparable operands, got String and Integer.
```

- Observed: the last three diagnostics (verbatim above).
- Expected: only the first five.

Contrast: `expectInteger(1, 1.0)` reports only `TESTING_EXPECT_TYPE_MISMATCH`. The
expansion's `1 = 1.0` is numerically valid, so nothing cascades. The cascade appears
exactly when the generated comparison is itself ill-typed.

## Root Cause

`src/ir/shape/expressions.rs:check_expect_call` emits the TESTING_* diagnostics but does
not mark the call as rejected. `src/ir/lower/statement.rs` (the `HirStatement::Expression`
arm) expands every `is_testing_call` statement unconditionally through
`src/testing/desugar/expect.rs:expand_expect`. `expand_eq` builds `$a = $e` and
`expand_trap` builds the code comparison with `<>`. The IR verifier then type-checks
that synthesized comparison (`TYPE_REQUIRES_COMPARABLE` /
`TYPE_BINARY_OPERATOR_MISMATCH`). The unit test
`src/ir/shape/tests/packages_links_testing_and_fields.rs:expect_equal_operands_must_be_comparable_and_printable`
inspects only the shape pass's codes, so it does not see the verifier's additions.

## Goal

- The repro reports exactly the five shape-pass diagnostics.

### Non-goals (must NOT change)

- The TESTING_* rules, their per-operand emission, and their text (text changes for
  enums/`List OF Byte` are bug-1692).
- Valid assertions' expansion.

## Blast Radius

- `expand_eq` (`=` and `<>`), `expand_trap` (code comparison) — the generated
  comparisons that can be ill-typed.
- bug-1693's in-TCASE symptom (`TESTING_EXPECT_ARITY` + `TYPE_BINARY_OPERATOR_MISMATCH`)
  — same cascade.

## Fix Design

Have the shape pass record rejected assertion calls (by HIR call identity or line) and
let lowering emit nothing for them. Or have `expand_expect` return an empty expansion
when operand types are incompatible, as it already does when an argument is missing.
Since the build fails anyway, dropping the expansion changes no runtime behavior.
