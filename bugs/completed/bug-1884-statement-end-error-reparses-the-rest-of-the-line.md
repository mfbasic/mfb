# bug-1884: a statement that fails at its terminator is not resynchronized — the rest of the line is parsed as new statements, so one typo yields 3–4 diagnostics at one spot (often two identical), and `ELSE IF …` swallows the IF's own `END IF`

> **Cause (coordinator, phase 40).** `consume_statement_end` / `consume_simple_statement_end` (`src/ast/lexical.rs`) report and return `false` without consuming; every caller in `parse_statement` returns `Some(stmt)` anyway, so `parse_statement_block` never calls `synchronize()` and the rest of the line becomes new statements. Same root as 1885 (resync position after a failed statement) — fix `synchronize` use + `ELSE IF` once, with 1885.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (cascading errors after one real error)

Status: Fixed (bug-staging-59, agent A)
Regression Test: tests/syntax/parser/statement-end-error-single-diagnostic-invalid
Found by: bug hunt 2026-11-11 (b4)

`consume_statement_end` and `consume_simple_statement_end` (`src/ast/lexical.rs`) report
`MFB_PARSE_UNEXPECTED_TOKEN` when the token after a complete statement is not a newline /
`:` / EOF — and then return `false` without consuming anything. Every caller in
`src/ast/stmt.rs:parse_statement` ignores the `false` and returns `Some(statement)`, so the
block loop in `parse_statement_block` never calls `synchronize()`: the leftover tokens of the
same line are fed back into `parse_statement` as if they began a new statement. A leftover
`"hi")` is parsed as the expression statement `"hi"` (reporting the identical "Expected end
of statement after expression." a second time at the same column), then `)` fails
`parse_primary` (`MFB_PARSE_EXPECTED_EXPRESSION`) and the expression-statement fallback adds
`MFB_PARSE_UNEXPECTED_STATEMENT` "Statement is not recognized by the current parser." The
same mechanism turns `ELSE IF cond THEN` into `ELSE` + an error + a *nested* `IF` statement
that eats the outer IF's `END IF`, after which the outer IF is unterminated and the function
cascades (bug-1681's shape).

Measured over the mutation harness in `/tmp/bughunt/parse` (42 valid programs × 50
single-token mutants, `mfb build -q`): 765 of 2100 mutant logs carry the generic
"Statement is not recognized by the current parser." trailer and 146 contain two
consecutive byte-identical diagnostics (`grep -l 'not recognized' mutants/*/build.log | wc -l`;
`uniq -d` over the `error[` lines).

**Correct behavior:** when the terminator check fails, report once and `synchronize()` to the
end of the statement (newline / `:` / EOF) before returning, so the rest of the line is
discarded; `ELSE IF` is reported once ("Expected end of statement after ELSE" — or better, a
hint to write `ELSEIF`) and the IF still closes at its `END IF`. The generic
`MFB_PARSE_UNEXPECTED_STATEMENT` fallback must never follow a diagnostic already issued for
the same statement.

References:

- `mfb spec diagnostics` — one error per mistake is the house standard (bug-937's cascade fix).
- `bugs/bug-1587-…`, `bugs/bug-1681-…`, `bugs/bug-1640-…` — sibling parser cascades with
  different root causes (END ends the FUNC; missing END; depth guard).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64).

Repro 1 — a dropped `(`:

```
IMPORT io

FUNC main() AS Nothing
  io::print"hi")
  io::print("after")
END FUNC
```

- Observed (4 diagnostics, the first two byte-identical):
  ```
  src/main.mfb:4 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
                 Expected end of statement after expression.
  src/main.mfb:4 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
                 Expected end of statement after expression.
  src/main.mfb:4 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
                 Expected an expression.
  src/main.mfb:4 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
                 Statement is not recognized by the current parser.
  ```
- Expected: the first diagnostic only.

Repro 2 — `MUT i AS Integer := 0` (3 diagnostics at the `:=`: UNEXPECTED_TOKEN "Expected end
of statement after binding.", EXPECTED_EXPRESSION, UNEXPECTED_STATEMENT). Same for a stray
`)` (`io::print("hi"))`) and for `x := 1` as a statement.

Repro 3 — `ELSE IF` (a very common BASIC spelling):

```
IMPORT io

FUNC main() AS Nothing
  LET i = 1
  IF i = 1 THEN
    io::print("one")
  ELSE IF i = 2 THEN
    io::print("two")
  END IF
  io::print("after")
END FUNC
```

- Observed: 5 diagnostics — L7 "Expected end of statement after ELSE.", then L11
  `MFB_PARSE_EXPECTED_EXPRESSION` + `MFB_PARSE_UNEXPECTED_STATEMENT` at `END FUNC`, L12
  "IF block must end with END IF.", and L3 `MFB_PARSE_UNTERMINATED_BLOCK` — although the
  `END IF` is present on line 9.
- Expected: one diagnostic at line 7.

Contrast (works): `LET i 1` reports a single "Expected end of statement after binding." —
because nothing parseable is left on the line.

## Root Cause

- `src/ast/lexical.rs:consume_statement_end` / `consume_simple_statement_end` report and
  return `false` without advancing.
- `src/ast/stmt.rs:parse_statement` (assignment arm, qualified-assignment arm,
  expression-statement arm, the `LET`/`MUT`/`RES` parsers) discard the boolean and return
  `Some(_)`; `parse_statement_block` only synchronizes on `None`.
- `src/ast/stmt.rs:parse_if_tail` — after `ELSE` the failed terminator check is followed by
  `parse_statement_block(&[EndIf])` starting at `IF`, which parses a nested IF.
- The trailer: `src/ast/stmt.rs:parse_statement` reports `MFB_PARSE_UNEXPECTED_STATEMENT`
  whenever `parse_expression` returns `None`, even though `parse_primary` has already
  reported `MFB_PARSE_EXPECTED_EXPRESSION` for the same token.

## Goal

- Each repro above yields exactly one located diagnostic; `ELSE IF` leaves the IF closed by
  its `END IF` so nothing after it is reported.

### Non-goals (must NOT change)

- The inline-IF `allow_else_terminator` path (an `ELSE` on the same line ends the THEN
  statement) keeps its behavior.
- Do not re-baseline the goldens that pin today's cascades without a fix (`scripts/artifact-gate.sh <mfb> all` first).

## Blast Radius

- `src/ast/lexical.rs:consume_statement_end`, `consume_simple_statement_end` — fixed by this bug
  (synchronize on failure, or every caller does).
- `src/ast/items.rs` (FUNC header / `END FUNC` terminator), `src/ast/testing.rs`,
  `src/ast/link_items.rs` — same helpers; audit each caller's recovery.
- `src/ast/stmt.rs:parse_statement` generic `MFB_PARSE_UNEXPECTED_STATEMENT` — suppress when
  `parse_expression` already reported (compare `had_error` count before/after).

## Fix Design

Make the two helpers `synchronize()` after reporting (they already own the "statement is
over" decision), and gate the expression-statement fallback's `MFB_PARSE_UNEXPECTED_STATEMENT`
on "no diagnostic was issued while parsing this statement". For `ELSE IF`, detect
`Keyword::If` right after `ELSE` and report "Write ELSEIF" once, then parse it as an
`ELSEIF` clause so the block structure survives.

## Phases

### Phase 1 — failing test + audit

- [ ] Golden `tests/syntax/errors/statement-end-error-single-diagnostic-invalid` with the three
      repros in separate functions; confirm today's counts (4, 3, 5).
- [ ] Audit every `consume_statement_end` caller for its recovery.

### Phase 2 — the fix

- [ ] Synchronize in the helpers; gate the fallback trailer; `ELSE IF` clause.

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; inspect every
      changed golden — only cascade lines may disappear.

## Validation Plan

- Regression test: the golden above; the mutation harness count of "not recognized" trailers
  should drop to zero for mutants whose first error is a terminator error.
- Doc sync: `mfb spec diagnostics` if a new "Write ELSEIF" hint is added.

## Open Decisions

- Whether `ELSE IF` should be accepted as a spelling of `ELSEIF` (the spec grammar names only
  `ELSEIF`) or reported with a hint — recommend report-with-hint.

## Fix (bug-staging-59, agent A)

Shares one resync contract with bug-1885: after a failed statement the parser resumes at the
start of the next line, and the generic fallback is never added to a diagnostic the statement
already issued. One fix, three places:

- `src/ast/lexical.rs:consume_statement_end` / `consume_simple_statement_end` now report
  (unless the statement already reported) and `synchronize()` to the end of the line, so the
  leftovers are no longer fed back to `parse_statement` as new statements.
- `src/ast/parser.rs`: `diagnostics` counts every `report`/`report_at` (also the ones the depth
  latch swallows) and `statement_mark` holds its value when the simple statement being parsed
  began (`parse_simple_statement` wraps `parse_simple_statement_inner`). The statement-end
  check and the `MFB_PARSE_UNEXPECTED_STATEMENT` "not recognized" fallback stay silent when
  `diagnostics` is past the mark (the primary's `MFB_PARSE_EXPECTED_EXPRESSION` already
  spoke for that token).
- `src/ast/stmt.rs:parse_if_tail`: `ELSE IF` is reported once (`MFB_PARSE_UNEXPECTED_TOKEN`,
  "`ELSE IF` is not a clause; write `ELSEIF`.", at the `IF`) and read as the `ELSEIF` clause it
  stands for (`parse_elseif_clause`, the old ELSEIF code, unchanged), so the outer IF still
  closes at its `END IF`. Decision taken per the doc's "report with a hint" recommendation: the
  grammar names only `ELSEIF`, so the spelling is refused, not accepted.

Measured: `tests/syntax/parser/statement-end-error-single-diagnostic-invalid` (dropped `(`,
`MUT i AS Integer := 0`, stray `)`, `x := 1` as a statement, `ELSE IF` with a trailing `ELSE`)
reports exactly one located diagnostic per function; on the unfixed compiler the same file
reported 4, 3, 3, 3 and 5. Spec: `mfb spec diagnostics rule-codes`, "Parser recovery".

Existing goldens that move with this commit (cascade lines vanish only; none gains a line from
bug-1884 itself): `syntax/lexical/bracket-comma-invalid` (the three `[,]`/`[, 1]`/`[1,, 2]`
bindings lose their "Expected end of statement", duplicate "Expected an expression" and
"Statement is not recognized" trailers), `syntax/native/native-abi-return-slot-invalid` (the
`return` slot line loses "Expected end of statement after RETURN" and the native-body
"unexpected statement"), `syntax/functions/isolated_non_func_invalid` (the line-21 "Expected end
of statement after binding" that followed the same statement's "Expected an expression"),
`syntax/control-flow/while-wend-removed-invalid` (the "Statement is not recognized" trailer
after the line-6 "Expected an expression"), and `syntax/trap/inline-bare-trap-illegal-position`
(see the END-pairing commit: its inline-IF `TRAP` leftovers move again there). Not regenerated.
