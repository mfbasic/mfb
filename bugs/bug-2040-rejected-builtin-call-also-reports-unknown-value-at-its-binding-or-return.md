# bug-2040: a package call rejected with `TYPE_CALL_ARGUMENT_MISMATCH` also reports `TYPE_UNKNOWN_VALUE` at the `LET`/`RETURN` that consumes it

Last updated: 2026-11-14
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic quality: one mistake, two errors)

Status: Open
Regression Test: (proposed) tests/syntax/strings/rejected-call-no-unknown-cascade-invalid — the program below, golden: exactly one `TYPE_CALL_ARGUMENT_MISMATCH` per line

Filed by bs45-agent-a while fixing bug-1650 (bug-staging-45, phase 26); not fixed there.

One wrong argument to a registry package member produces two errors on the same line:
the mismatch, and a `TYPE_UNKNOWN_VALUE` for the binding or `RETURN` that receives the
rejected call's (unknown) result. The second says nothing the first did not, and it fires
even when the binding is explicitly typed (`LET a AS String = …`), whose type is known.
`.ai/codegen-invariants.md` ("Left unchecked in a type check means `Unknown`") asks that
the root report be the only one.

## Failing Reproduction

mfb at `5996ccb071` (`/tmp/bs45a/mfb-base`, the bs45-agent-a starting point), macOS
aarch64, `mfb build -q .`, probe `/tmp/bs45a/c1`:

```
IMPORT io
IMPORT strings
FUNC up() AS String
  RETURN strings::upper(5)
END FUNC
FUNC main() AS Nothing
  LET a AS String = strings::upper(6)
  io::print(up() & a)
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … Call to `strings.upper` has argument type(s) (Integer), expected String.
  ./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE]: … RETURN value does not have a known type.
  ./src/main.mfb:7 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: … (Integer), expected String.
  ./src/main.mfb:7 error[2-203-0043 TYPE_UNKNOWN_VALUE]: … Initializer for binding `a` does not have a known type.
  ```
- Expected: only the two `TYPE_CALL_ARGUMENT_MISMATCH` lines.

The same pair appears for every `astrings::` call bug-1650 now rejects
(`tests/syntax/io/print-non-text-argument-invalid`, source lines 28, 32 and 36).

## Root Cause

Not traced (guess): the rejected call's type resolves to `Unknown`, and the
`RETURN`/initializer known-type rule in `ir::verify` runs on it without asking whether the
call itself was already reported.
