# bug-1896: a misspelled argument name (`TYPE_UNKNOWN_ARGUMENT_NAME`) cascades a `TYPE_CALL_ARITY_MISMATCH` that miscounts the call ("has 0 argument(s)" for a one-argument call), and on a builtin also an `(Unknown)` mismatch printed first

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (diagnostics: cascading / wrong fact)

Status: Open
Regression Test: (proposed) tests/syntax/functions/unknown-argument-name-no-cascade-invalid — `f(b := 1)` with `f(a AS Integer)`, `f(1, b := 2)` with two parameters, and `len(strings::left(s := "abc", n := 1))`; golden pins one `TYPE_UNKNOWN_ARGUMENT_NAME` per bad name and nothing else
Found by: bug hunt 2026-11-11 (g7)

When a named argument does not match any parameter, the call gets the correct
`TYPE_UNKNOWN_ARGUMENT_NAME`. Whenever the misnamed argument was the one meant for a required
parameter, the call then also gets a `TYPE_CALL_ARITY_MISMATCH` whose detail is false. It
counts only the arguments that matched a parameter: `f(b := 1)` "has 0 argument(s)", and
`f(1, b := 2)` "has 1 argument(s)". The reader is told they passed fewer arguments than they
wrote. The fix for the first error (spell the name right) also clears the second, so the
second is pure fallout. On a builtin the cascade grows: the failed call is `Unknown`, so the
enclosing `len(...)` reports ``has argument type(s) (Unknown)``, which is printed **before**
the root cause and leaks the internal type name. Then the line also gets a
`TYPE_UNKNOWN_VALUE`. That is five errors for two typos.

**The single correct behavior a fix produces:** one `TYPE_UNKNOWN_ARGUMENT_NAME` per
misspelled name and no arity error for that call. Optionally the detail names the
parameter the argument probably meant ("did you mean `a`?"). The call's result is still
typed from its declared return type (the callee is known), so no `Unknown` cascade follows.

References:

- `mfb spec diagnostics rule-codes`: `2-203-0059 TYPE_UNKNOWN_ARGUMENT_NAME`, `2-203-0022
  TYPE_CALL_ARITY_MISMATCH`.
- bug-937 (open), the one-error-one-report rule. bug-1628 (open) is the sibling
  "cascade printed before its cause". bug-1766 (open) covers the `strings.left` dot spelling
  in the detail.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64, `mfb build -q .`:

```
FUNC f(a AS Integer) AS Integer
  RETURN a
END FUNC
FUNC main() AS Integer
  RETURN f(b := 1)
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:5 error[2-203-0059 TYPE_UNKNOWN_ARGUMENT_NAME]: call argument name does not match any parameter
                 Call to `f` does not have a parameter named `b`.
  ./src/main.mfb:5 error[2-203-0022 TYPE_CALL_ARITY_MISMATCH]: function call has the wrong number of arguments
                 Call to `f` has 0 argument(s), expected 1 to 1.
  ```
- Expected: the first diagnostic only.

`IMPORT strings` + `RETURN len(strings::left(s := "abc", n := 1))` (the real names are
`value`, `count`, per `mfb man strings left`) gives, in this order: ``TYPE_CALL_ARGUMENT_MISMATCH
Call to `len` has argument type(s) (Unknown), …``, two `TYPE_UNKNOWN_ARGUMENT_NAME`,
``TYPE_CALL_ARITY_MISMATCH Call to `strings.left` has 0 argument(s), expected 2.``,
`TYPE_UNKNOWN_VALUE RETURN value does not have a known type.`

Contrast (no cascade): `f(a := 1, b := 2)` (an extra misnamed argument) and `f(b := 2)` when
`a` has a default both report only `TYPE_UNKNOWN_ARGUMENT_NAME`.

Probes: `/tmp/bughunt/rules/cases/TYPE_UNKNOWN_ARGUMENT_NAME*.mfb`.

## Root Cause

`src/ir/shape/calls.rs`, the declared-function arity block that builds
`"Call to `{callee}` has {supplied} argument(s), expected {required} to {}."`. It computes
`supplied` from the `ordered` slots that matched a parameter, and `missing_required` from the
same slots. A misnamed argument is dropped from both, so the required parameter it was
meant for looks missing. The unknown-name error was already emitted for that argument, but
nothing suppresses the arity check. The builtin path, `src/ir/shape/calls.rs:check_builtin_arity`,
receives the count *after* the misnamed arguments were dropped ("has 0 argument(s), expected
2"). It also sets `call_typed_unknown = true`, so the call becomes `Unknown` instead of its
declared `String`, and `len`'s overload check fires on it (the bug-937 class). Note that
`check_builtin_arity` prints `expected 2` when min == max, while the declared-function form
prints `expected 1 to 1`. The two arity texts differ for the same situation.

## Goal

- The three probe lines yield exactly one `TYPE_UNKNOWN_ARGUMENT_NAME` per misspelled name
  and nothing else.

### Non-goals (must NOT change)

- A genuine arity error (`f(1, 2)` → "has 2 argument(s)") and `TYPE_UNKNOWN_ARGUMENT_NAME` itself.

## Blast Radius

- `tests/syntax/collections/func_collection_getOr_invalid` and other goldens that pin a
  wrong argument name are expected to change.
