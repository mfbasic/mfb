# bug-879: `mfb test` equality-failure detail renders Float/Fixed/Money with 2 decimals, so a failing `expectFloat` reads "expected 0.30, got 0.30"

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Footgun

Status: Fixed (bug-staging-38, agent a)
Regression Test: tests/rt-behavior/testing/expect-float-failure-detail-rt (new) — name suggested

`expectFloat(0.1 + 0.2, 0.3)` correctly fails (the values differ), but the reported detail is
`X expected 0.30, got 0.30` — the two printed values are identical, so the report gives no clue why
the case failed. The same holds for `expectEqual`/`expectNEqual` on `Float`, and for `Fixed`/`Money`
values that differ beyond the second decimal; `expectNFloat`'s "expected values to differ, but both
were 0.30" can likewise hide distinct inputs.

Correct behavior: the detail renders each operand losslessly enough to distinguish two unequal
values (e.g. shortest round-trip for `Float`, full exact digits for `Fixed`), so that "expected X,
got Y" never shows X = Y for a failing equality.

References:

- src/docs/spec/language/22_test-framework.md "Running": "The failure `<detail>` reports the kind: an assertion mismatch (`expected …, got …`)".
- Found during B05 hardening of language/22_test-framework.

## Failing Reproduction

```
FUNC main() AS Nothing
END FUNC
TESTING
  TGROUP "g"
    TCASE "float"
      expectFloat(0.1 + 0.2, 0.3)
    END TCASE
  END TGROUP
END TESTING
```

`mfb test <proj>`

- Observed: `  * [F] float` / `    X expected 0.30, got 0.30  (src/main.mfb:6)`.
- Expected: e.g. `X expected 0.3, got 0.30000000000000004`.

Contrast: Integer/String mismatches print distinguishable values (`X expected 5, got 4`).

## Root Cause

`src/testing/desugar/expect.rs:expand_eq` builds the detail as `"expected " & toString(e) & ", got " & toString(a)`
using the one-argument `toString`, whose `Float`/`Fixed`/`Money` default is two decimal places.

## Goal

- For numeric non-integer operands the desugar renders with a precision that distinguishes any two unequal values.

### Non-goals (must NOT change)

- Pass/fail semantics (`=`/`<>`), and Integer/String/Byte rendering.

## Blast Radius

- `expand_eq` negated branch ("expected values to differ, but both were …") — same rendering; fix together.

## Cause (coordinator, bug-staging-38)

Rule: an equality failure's detail renders each operand so that two unequal values never print the same
(`mfb spec language test-framework` "Running"). Coordinator decisions on the spelling: Float operands render in
the shortest form that round-trips (the formatter `json::stringify` already uses for a number); Fixed and Money
render their exact value (Fixed: `toString(x, 32)` after 878, trailing zeros removed down to one decimal place;
Money: its stored digits). It lives in the desugar's detail builder (`src/testing/desugar/expect.rs:expand_eq`,
the positive and negated branches); the fix asks one rendering function per numeric type there. Integer,
String and Byte rendering do not change.

## Fix (bug-staging-38)

- **Rule restored where it lives.** `expand_eq` (`src/testing/desugar/expect.rs`)
  renders each operand through `render`, one renderer per numeric type: `Float` ->
  `__mfb_expect_render_float` (`json::stringify(json::JsonNum[x])`, the shortest
  round trip), `Fixed` -> `__mfb_expect_render_fixed` (`toString(x, 32)`, trailing
  zeros removed down to one decimal place), `Money` -> `__mfb_expect_render_money`
  (`toString(x, 5)`, its stored digits); every other type keeps `toString`. Both the
  positive and the negated branch. Each operand is rendered by its own type (lowering
  types each argument at the `expand_expect` call in `src/ir/lower/statement.rs`), so
  `expectEqual(1, 1.5)` reads `expected 1.5, got 1`.
- The renderers are generated `FUNC`s (`expect_render_helpers`) appended to the
  driver's file by `desugar_project`, which also adds `IMPORT json` and
  `IMPORT strings` there (as it adds `io`, and coverage adds `collections`/`fs`).
- **Deleted:** the one-argument `toString` of a numeric operand in both detail
  builders.
- Measured details (`tests/rt-behavior/testing/expect-float-failure-detail-rt`):
  `expected 0.3, got 0.30000000000000004`; `expected 3.000000000000001e-30, got
  3.0000000000000003e-30`; `expected 0.333333333022892475128173828125, got
  0.33333333325572311878204345703125`; `expected 3.0, got 2.0` (Fixed); `expected
  1.12302, got 1.12301`; `both were 0.5`; Integer `expected 5, got 4` unchanged.

### Tests

- RED -> GREEN: `tests/rt-behavior/testing/expect-float-failure-detail-rt` (its
  `.testrun`; the pre-fix compiler printed `expected 0.30, got 0.30` and five other
  indistinguishable pairs).

### Goldens expected to move (not regenerated here)

- `syntax/testing/testing-run-valid/golden/testing_run.testrun` line 13:
  `expected 3.00, got 2.00` -> `expected 3, got 2` (`expectFloat`; the shortest
  round trip of 3.0 is `3`).
