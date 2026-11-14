# bug-1966: statements after `RETURN` (or an IF/ELSE whose arms both diverge) are not type-checked by the source checker — their errors print as one bare `error: src/main.mfb:N: RULE: …` line, one per build, or not at all

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: LOW
Class: Diagnostics (unrendered/unnumbered diagnostic; errors hidden one at a time)

Status: Open
Regression Test: (proposed) tests/syntax/control-flow/dead-code-after-return-type-errors-invalid — the three programs below, golden: one standard located diagnostic (`./src/main.mfb:N error[2-203-0021 …]` + snippet) per bad statement, all in one build

Found by: bug hunt 2026-11-11 (g4)

Type errors in statements that follow a diverging statement in the same block (`RETURN`,
`FAIL`, `IF c THEN RETURN ELSE RETURN`, a covered MATCH whose arms all return, …) are not
reported by the source checker. They reach the merged-project gate instead, which renders
only the first one as a single bare line — `error: src/main.mfb:4: TYPE_CALL_ARGUMENT_MISMATCH: …`
— with no rule number, no `./` path, no snippet/caret, and stops. A second bad statement is
reported only after the first is fixed; if *any* located error exists elsewhere in the file
(even after the RETURN, from a checker that does walk the dead statements), the dead-code
errors are not reported at all until it is fixed.

**The single correct behavior a fix produces:** every statement in a function body is
checked by the source checker whether or not an earlier statement diverges, and each error is
reported in the standard located rendering (`./src/main.mfb:N error[<code> <RULE>]` + snippet),
all of them in one build. (Whether dead code after `RETURN` should additionally be
`UNREACHABLE_AFTER_EXIT`, as it is after `EXIT`/`CONTINUE` in a handler, is an owner
decision; this bug is only about the errors that already exist.)

References:

- `./mfb spec diagnostics` rule-codes table — every rule has a code; the standard rendering
  carries it. Same bare-rendering surface as bug-1701 (imported records) and completed bug-1062,
  different trigger.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
FUNC main() AS Nothing
  RETURN
  io::print(1)
END FUNC
```

- Observed: `error: src/main.mfb:4: TYPE_CALL_ARGUMENT_MISMATCH: Call to `io.print` has argument type(s) (Integer), expected String.` (exit 1; no code, no snippet)
- Expected: `./src/main.mfb:4 error[2-203-0021 TYPE_CALL_ARGUMENT_MISMATCH]: …` with the snippet,
  exactly as when the `RETURN` line is deleted.

Same with `IF TRUE THEN RETURN ELSE RETURN` (or the block form `IF … RETURN ELSE RETURN END IF`)
in place of `RETURN`, and with `LET x = collections::filter(0, LAMBDA(w AS Integer) -> TRUE)` as
the dead statement.

Errors hidden entirely:

```
IMPORT io
FUNC main() AS Nothing
  RETURN
  io::print(1)
  io::print(2)
  LET x AS Integer = "s"
END FUNC
```

- Observed: only `./src/main.mfb:6 error[2-203-0007 TYPE_BINDING_MISMATCH]` — lines 4 and 5 are
  not reported; after fixing line 6 the build shows line 4 (bare), then line 5 (bare).
- Expected: three located diagnostics (lines 4, 5, 6) in one build.

Found by the grammar fuzzer under `/tmp/bughunt/gfuzz/` (seed 3374; reduced program
`/tmp/bughunt/gfuzz/r_raw.mfb`, hand-minimized `/tmp/bughunt/gfuzz/c/raw14.mfb`,
`c/raw9.mfb`, `c/raw15.mfb`).

## Root Cause

`src/ir/shape/statements.rs:walk_statements_flow` returns at the first statement whose
`statement_flow` is `Flow::AlwaysReturns` ("the first diverging statement ends the walk (the
checker checked nothing after it)"), so the call-argument / operand / binding rules the shape
walk owns never see the tail of the block. The IR verifier (`ir::verify::check`, the
merged-project gate) still checks the lowered dead statements and reports the first failure
through its one-line `located_message` path, which is the bare rendering. The
`TYPE_BINDING_MISMATCH` in the second program comes from a pass that does walk the tail, which
is why it appears and suppresses the gate.

## Goal

- The programs above each print every error, located and rendered in the standard form.

### Non-goals (must NOT change)

- Programs with *valid* dead code after `RETURN` keep building (no new error is introduced
  by this fix).
- The `UNREACHABLE_AFTER_EXIT` behavior for `EXIT`/`CONTINUE` in inline handlers is unchanged.

## Blast Radius

- `src/ir/shape/statements.rs:walk_statements_flow` — fixed by this bug (walk the tail for
  diagnostics while still returning `AlwaysReturns`).
- Any other shape-walk early-exit on divergence (MATCH/IF arm bodies use the same function).
