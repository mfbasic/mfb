# bug-1586: `expectTrap(10 / z)` is rejected as `TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE` ("got a non-call") although an inline `TRAP` accepts and traps the same expression

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (valid assertion rejected; stale gate after the inline-`TRAP` surface widened)

Status: Open
Regression Test: (proposed) tests/rt-behavior/testing/expect-trap-operator-rt — `expectTrap(10 / z)`, `expectTrap(10 / z, errorCode::ErrInvalidArgument)`, `expectNTrap(10 / one)`
Found by: bug hunt 2026-11-11 (E)

`expectTrap`/`expectNTrap` are specified to accept the same uniform surface as an
inline `TRAP`, and their gate's own comment says it "rejects exactly what an inline
`TRAP` rejects". Since the owner decision of 2026-10-05 (§8.6 rule 11), an inline
`TRAP` is legal on **any** well-typed expression and traps every raising operator
in it — `LET d = 1 / z TRAP(e)` builds and runs the handler. The assertion gate was
not updated: any argument that is not syntactically a call is refused, so the
natural test for a divide-by-zero or overflow (`expectTrap(10 / z)`,
`expectTrap(big + 1, errorCode::ErrOverflow)`) cannot be written. The message ("got
a non-call") and the man page's reason ("A bare value or a constant is a compile
error, because nothing in it could ever trap") are both wrong for an operator that
can trap.

**Correct behavior:** `expectTrap(expr)` accepts every expression an inline `TRAP`
accepts; `expectTrap(10 / z)` passes when `z = 0`, and with
`errorCode::ErrInvalidArgument` checks the code. (Whether a provably infallible
argument such as a literal or package constant should remain a compile error is the
open decision below.)

References:

- `mfb spec language test-framework` "Assertion builtins": "`expectTrap`/`expectNTrap` evaluate their argument under a trap guard built on the inline-`TRAP` machinery, so they accept **any call** it accepts — the same uniform surface (§8.6) ... The only rejection is a scrutinee with no runtime call to trap — a non-call or a package constant".
- `mfb spec language error-model` §8.6 rule 11: "A `TRAP` is legal on **any well-typed expression** ... (owner decision 2026-10-05, review 3.1 Option 1) ... so whether a program compiles never depends on how precisely fallibility is inferred."
- `mfb man testing expectTrap` ("expression has to be a call").

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb test`, macOS aarch64):

```
IMPORT io
IMPORT errorCode
FUNC main() AS Nothing
  io::print("m")
END FUNC
FUNC zero() AS Integer
  RETURN 0
END FUNC
TESTING
  TGROUP "g"
    TCASE "div op"
      LET z = zero()
      expectTrap(10 / z)
    END TCASE
    TCASE "div op code"
      LET z = zero()
      expectTrap(10 / z, errorCode::ErrInvalidArgument)
    END TCASE
  END TGROUP
END TESTING
```

- Observed (exit 1, no tests run):
  ```
  ./src/main.mfb:13 error[2-208-0006 TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE]: expectTrap/expectNTrap require a call (not a package constant) to trap-guard
                 `expectTrap` requires a call to trap-guard (got a non-call).
  ```
  (and the same at line 17)
- Expected: both cases `[P]`.

Contrast: in the same compiler `LET a = 1 / z TRAP(e) ... RECOVER 0 END TRAP` with `z = 0` builds and the handler gets
`77050002 Argument value is not valid for the requested operation. @<line>:13`.

## Root Cause

`src/ir/shape/expressions.rs:check_trap_guardable` accepts only an
`HirExpression::Call` whose callee is not a package constant. Its doc comment
("rejects exactly what an inline `TRAP` rejects (plan-26-C)") describes the
pre-2026-10-05 inline-`TRAP` rule; the inline gate was widened
(`src/ir/lower/inline_trap.rs:lower_inline_trap`, advisory
`TYPE_INLINE_TRAP_DEAD_HANDLER` for an infallible expression) and this one was not.

## Goal

- `expectTrap`/`expectNTrap` accept an operator expression; a raising operator is trapped and its code checked.

## Open Decisions

- Accept every well-typed expression, as an inline `TRAP` now does (recommended: the spec's "same uniform surface"), keeping the compile error only for a provably trap-free argument (literal, package constant) vs. mirroring inline `TRAP` exactly (an advisory warning instead of an error). Either way update §22, `mfb man testing expectTrap`/`expectNTrap`, and the rule's message.

## Validation Plan

- Regression test: the repro plus `expectNTrap(10 / one)` passing.
- Doc sync: §22 "Assertion builtins", `mfb man testing expectTrap`, `mfb man testing expectNTrap`, the `TESTING_EXPECT_TRAP_REQUIRES_FALLIBLE` rule text.
