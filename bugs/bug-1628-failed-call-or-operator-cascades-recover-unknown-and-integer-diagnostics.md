# bug-1628: a failed call under an inline TRAP cascades "RECOVER must supply a Unknown value", and a String `+` cascades a phantom `Integer` argument error reported before its cause

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostics: cascading / misleading)

Status: Open
Regression Test: (proposed) tests/syntax/diagnostics/cascade-after-call-and-operator-mismatch-invalid
Found by: bug hunt 2026-11-11 (G)

Two cascades, both from an error whose result type is not known:

1. A call with a wrong argument type under an inline `TRAP` with a bare `RECOVER` (the
   right form for an `AS Nothing` call) reports the real `TYPE_CALL_ARGUMENT_MISMATCH` and
   then a second error, `TYPE_RECOVER_TYPE_MISMATCH: RECOVER must supply a Unknown value for
   the trapped expression.` The internal type name `Unknown` reaches the user, and the
   second error is pure fallout.
2. `"[" + s` (String `+` String) reports `TYPE_BINARY_OPERATOR_MISMATCH` correctly, but
   the failed operator's result is typed `Integer`, so the enclosing `io::print(...)` also
   reports ``Call to `io.print` has argument type(s) (Integer), expected String.`` — and
   that cascade is printed **before** the root cause. A reader fixes the first error
   shown, and here the first error shown is the wrong one.

**Correct behavior:** one diagnostic per root cause. An expression that already failed
type checking is `Unknown`, and a check that sees `Unknown` stays silent (the
`Unknown`-from-a-reported-error rule bug-937 and bug-1491 apply).
Optionally, item 2's message gains a hint that `&` concatenates Strings.

References:

- bug-1491 (open) — related `Unknown` hygiene, different site.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build`:

```
IMPORT io
IMPORT fs

FUNC main() AS Nothing
  fs::deleteFile(42) TRAP(e)
    RECOVER
  END TRAP
  LET s AS String = "a"
  io::print("[" + s)
END FUNC
```

- Observed (verbatim, in this order):
  ```
  ./src/main.mfb:5 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to `fs.deleteFile` has argument type(s) (Integer), expected String.
  ./src/main.mfb:6 error[2-203-0067 TYPE_RECOVER_TYPE_MISMATCH]: … RECOVER must supply a Unknown value for the trapped expression.
  ./src/main.mfb:9 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to `io.print` has argument type(s) (Integer), expected String.
  ./src/main.mfb:9 error[2-203-0001 TYPE_BINARY_OPERATOR_MISMATCH]: … Operator `+` requires numeric operands, got String and String.
  ```
- Expected: exactly two errors — line 5 `TYPE_CALL_ARGUMENT_MISMATCH` and line 9
  `TYPE_BINARY_OPERATOR_MISMATCH`.

Seen in the wild during this hunt with `process::sendBytes(p, [1, 2, 3]) TRAP(e) …
RECOVER`: the three real `TYPE_LIST_ELEMENT_MISMATCH` errors came with the extra
`TYPE_CALL_ARGUMENT_MISMATCH` and the `RECOVER must supply a Unknown value` error.

## Root Cause

1. `src/ir/shape/statements.rs` (the `HirStatement::Recover` arm of the shape walk):
   `produces_value = !matches!(recover_type, ParameterType::Nothing)` treats an `Unknown`
   trap type as value-producing, so a valueless `RECOVER` emits the count-form
   `TYPE_RECOVER_TYPE_MISMATCH` with `recover_type.name()` = `Unknown`. It should not
   report when `recover_type` is `Unknown`.
2. `src/ir/verify/operands.rs` reports the operator mismatch, but the binary
   expression's result type (assigned elsewhere — guess: the arithmetic result-type rule
   falls back to `Integer` for non-numeric operands) is not `Unknown`, so the parent call's
   argument check fires. The call check runs/reports before the operand check, giving the
   reversed order.

## Goal

- The repro prints exactly the two expected errors, root causes only, in source order.
- No user-facing message contains the type name `Unknown`.

### Non-goals (must NOT change)

- Genuine RECOVER mismatches (`RECOVER` without a value for a `String` call) still report.

## Validation Plan

- Regression test: the repro as a `tests/syntax` invalid fixture with a golden of the two
  errors.
- Gate: the syntax goldens that currently pin the cascades will move — inspect each; only
  cascade lines may disappear.
