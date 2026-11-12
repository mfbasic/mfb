# bug-2002: `money::toRate`, `os::getConfigOr` and `process::poll` mismatches say "expected supported overload"

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic text)

Status: Open
Regression Test: (proposed) the three fixtures' `build.log` lines name the accepted argument lists

Filed by bs43-agent-a from bug-1391's cause note (bug-staging-43), which fixed `error` (the general table) and
deferred these: they are registry builtins, another table.

## Failing Reproduction

`grep -rh "expected supported overload" tests --include=build.log` (measured at bug-1391's fix) finds, besides nothing
else now that `error` is fixed:

- `tests/syntax/money/money_rate_invalid` — 2 x ``Call to `money.toRate` ... expected supported overload.``
- `tests/syntax/os/func_os_getConfigOr_invalid` — 1 x `os.getConfigOr`
- `tests/syntax/process/process_poll_invalid` — 3 x `process.poll`

## Cause

`builtins::expected_arguments(canonical)` returns `None` for these members, so `ir::shape::expressions`
(`check_builtin_call`'s `expected_overloads`) and `ir::verify::compat` fall back to the literal "supported overload".

## Correct behavior

bug-837/1391's rule: a builtin's mismatch message lists exactly what its call checker accepts, from the one table
both read.
