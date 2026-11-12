# bug-1391: a mismatched `error(...)` call says "expected supported overload" instead of naming `(Integer, String)`

## Cause (coordinator, bug-staging-43)

**Rule:** a builtin's mismatch message lists exactly what its call checker accepts, from the one table both read.
**Where:** `error` is the one general builtin decided in `resolve_call` (`src/codegen/builtins/general/mod.rs`) instead
of `signature`, so `expected_arguments(ERROR)` is `None` and the message falls back to "supported overload".
**Fix changes:** add `ERROR`'s accepted forms to `signature` (Integer, String -> Error) and delete its `resolve_call`
arm; delete `exact()` if it then has no caller; flip the `expected_arguments(ERROR).is_none()` test.
Expected golden: `error_invalid/golden/build.log`. Registry builtins with the same placeholder (`money.toRate`,
`os.getConfigOr`, `process.poll`) are another table: file them, do not fix them here.

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Other (diagnostic text)

Status: Fixed (bug-staging-43, bs43-agent-a)
Regression Test: `codegen::builtins::general::tests::expected_arguments_all_arms` (flipped: `expected_arguments(ERROR)` is
`Some("Integer, String")`); `tests/syntax/general/error_invalid`'s `build.log` (coordinator regenerates)

Found by bs37-agent-b while fixing bug-837 (bug-staging-37). bug-837's rule is that a general builtin's mismatch message
lists exactly what its call checker accepts. bug-837 gave the seventeen overridable general builtins one table
(`general::signature`) that both `resolve_call` and `expected_arguments` read; `error`, the reserved primitive, kept
its own exact arm in `resolve_call` and has no entry in that table, so `expected_arguments("error")` is `None` and
both checkers (`ir::shape::expressions`, `ir::verify::compat`) fall back to the literal "supported overload". It was
left out of bug-837 on purpose: the bug doc settles the arms of `expected_arguments`, and `error` was not one, so
changing its message is an owner/coordinator call. The unit test
`codegen::builtins::general::tests::expected_arguments_all_arms` pins `expected_arguments(ERROR).is_none()`.

## Failing Reproduction

Measured 2026-11-08 with the bs37-agent-b compiler (main 851ed466e9 plus bug-837): `target/release/mfb build -ast -ir
tests/syntax/general/error_invalid` prints, for `error(100)`, `error(100, "message", 200)`, `error("bad", "message")`
and `error(100, 200)`:

```
Call to `error` has argument type(s) (Integer), expected supported overload.
```

- Expected (by bug-837's rule): `... expected Integer, String.`

## What is known

The fix is `error`'s `(Integer, String)` form joining `general::signature` (`Accepts::Integer, Accepts::String`, both
required, returning `Error`); `resolve_call` then has no special arm, and the message renders `Integer, String`. The
`arity` special case (`None` for `error`) is separate and unaffected. The goldens that move: the four lines of
`tests/syntax/general/error_invalid/golden/build.log` (and any other `Call to \`error\`` line; `grep -rln "Call to
\`error\`" tests` finds only that file).

## Fix (bs43-agent-a, bug-staging-43)

`ERROR` joined `general::signature` (`all(&[Accepts::Integer, Accepts::String])`, returning `Error`);
`resolve_call`'s `ERROR` arm and the `exact` helper (its only caller) are deleted, with `exact`'s own unit test
`helper_exact`. The `arity` special case (`None` for `error`) is unchanged. Measured: `target/release/mfb build -ast -ir
tests/syntax/general/error_invalid` prints `expected Integer, String.` for all four calls;
`cargo test --release --bin mfb -- codegen::builtins::general::tests::` 30/30 green; `scripts/test-fast.sh` green but
for bug-1491's recorded `func_thread_result_invalid` move.

### Expected golden moves (coordinator regenerates)

- `tests/syntax/general/error_invalid/golden/build.log` lines 7, 19, 31, 43: `expected supported overload.` ->
  `expected Integer, String.` (detail text only; rule set unchanged, so `build_replay` does not see it).

The registry builtins with the same placeholder (`money.toRate`, `os.getConfigOr`, `process.poll`;
`grep -rh "expected supported overload" tests --include=build.log`) are filed as bug-2002.
