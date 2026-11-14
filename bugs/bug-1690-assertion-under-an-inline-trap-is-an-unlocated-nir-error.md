# bug-1690: an assertion builtin carrying an inline `TRAP` (`expectInteger(1, 2) TRAP(e) … END TRAP` in a TCASE) passes every check and fails the build in the backend with the unlocated `error: NIR call target 'expectInteger' does not resolve`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (internal backend error with no rule code or location for a source mistake)

Status: Open
Regression Test: (proposed) golden `tests/syntax/testing/testing-expect-inline-trap-invalid` — `expectInteger`, `expectTrap` and `expectNTrap`, each with an inline TRAP, must each report one located diagnostic at its line, and no `NIR call target` line
Found by: bug hunt 2026-11-11 (g5)

Inside a TCASE, an assertion written as a statement with an inline TRAP handler gets past
parsing, the placement check, the shape check and type checking. Lowering then leaves it
as an ordinary call to a function named `expectInteger` (or `expectTrap`,
`expectNTrap`, …), and the backend stops with `error: NIR call target 'expectInteger'
does not resolve`. The message has no rule code and no file or line. It names an
internal IR layer and gives no sign that the TRAP is the problem. A user who wants to
"catch" an assertion failure (to log it, or to make the failure non-fatal) sees an
apparent compiler crash.

**Correct behavior** (one of two, owner's choice; the first is recommended): a located
diagnostic at the assertion, for example "an assertion builtin cannot carry an inline
TRAP: its failure ends the case". Assertions are reserved to the driver, and §22 says
"the first failed assertion aborts its case", so a handler that recovers from one would
break that rule. The alternative is to expand the assertion and wrap the expansion in
the handler, which makes assertion failures catchable. Either way, no `NIR call target`
error.

References:

- `mfb spec language test-framework` "Assertion builtins": "Each produces Nothing; the
  first failed assertion aborts its case"; "A failed assertion raises the reserved
  internal error code 77069001 … recognized only by the driver".
- `mfb spec language error-model` §8 rule 11: an inline TRAP is legal on "a bare
  expression statement" — which is why nothing upstream rejects it.
- bug-1642 (open): the sibling case of an assertion in a value position (LET
  initializer, call argument, lambda body). That one types `Unknown` with only cascades.
  This one passes every check and reaches the backend. The root cause is shared (below),
  but bug-1642's proposed fix ("an assertion builtin is a statement") does not cover
  this form, because a trapped bare call **is** a statement.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```basic
IMPORT io

FUNC main() AS Nothing
  io::print("main")
END FUNC

TESTING
  TGROUP "g"
    TCASE "assertion under an inline TRAP"
      expectInteger(1, 2) TRAP(e)
        RECOVER NOTHING
      END TRAP
    END TCASE
  END TGROUP
END TESTING
```

```
$ mfb init n6   # src/main.mfb as above
$ cd n6 && mfb test .; echo "exit=$?"
error: NIR call target 'expectInteger' does not resolve
exit=1
```

The same single line, with the name changed, for `expectTrap(toInteger("x"), 5)
TRAP(e) / RETURN / END TRAP` and `expectNTrap(toInteger("x")) TRAP(e) / RETURN / END
TRAP`. `mfb build` of the same project succeeds (TESTING is dropped before lowering), so
the error appears only under `mfb test`.

- Expected: one located diagnostic at line 10, rule-coded (see Correct behavior).

Contrast: without a handler, `expectInteger(1, 2)` expands and reports `X expected 2,
got 1  (src/main.mfb:10)`. With a handler that only prints (no `RECOVER`), the type
checker reports `TYPE_INLINE_TRAP_FALLS_THROUGH` before lowering.

## Root Cause

`src/ir/lower/statement.rs`, the `HirStatement::Expression` arm, expands an assertion
only when the statement's expression **is** `HirExpression::Call { callee, … }` with
`is_testing_call(callee)`. A trapped statement's expression is `HirExpression::Trapped
{ … }` wrapping that call, so the match misses. The statement falls through to the
`HirExpression::Trapped` branch (`lower_inline_trap`), which lowers the inner call as a
regular call to a function that does not exist. The resolver deliberately leaves the
name unresolved (`src/resolver/resolution/body.rs`, reserved for the desugar), and
`src/ir/shape/expressions.rs:check_expect_call` validates only the arguments, not the
position. So the first component to notice is NIR call resolution.

## Goal

- The repro (and its two variants) reports one located, rule-coded diagnostic; no
  `NIR call target` error.

### Non-goals (must NOT change)

- Plain assertion statements and their reports.
- The inline-TRAP rules for ordinary calls.

## Blast Radius

- `src/ir/lower/statement.rs` Expression arm — the only expansion site; `Trapped`
  wrapping of a testing call is the unhandled shape.
- `src/testing/desugar/placement.rs:validate_expect_placement` or
  `src/ir/shape/expressions.rs` — the natural place for the new diagnostic (it already
  sees every testing call with its line).
- bug-1642 — same "expanded only in one position" root. Fix together so every
  non-expandable position gets a root diagnostic.

## Fix Design

In the shape walk, when an assertion call is the scrutinee of an inline TRAP (the HIR
`Trapped` node), emit a TESTING_* diagnostic at the call's line (a new rule, or
`TESTING_EXPECT_OUTSIDE_TCASE`'s family with a dedicated message). Register it in the
rules table and the diagnostics spec.

## Validation Plan

- Golden named above.
- Doc sync: `mfb spec language test-framework` "Assertion builtins" (state that an
  assertion cannot carry an inline TRAP) and `mfb spec diagnostics rule-codes` for the
  new rule.
