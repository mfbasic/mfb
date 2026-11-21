# bug-1885: a binary operator left dangling at the end of a line (`i = i + 1 +`) consumes the newline, so the whole next line is silently discarded — an `END IF`/`END WHILE` there is lost and the block cascades to end-of-file

> **Cause (coordinator, phase 40).** `parse_primary` (`src/ast/expr/mod.rs`) advances before matching, so its error arm has already eaten the `Newline` terminator and the following `synchronize()` discards the next line. Fix: do not consume a `Newline`/EOF/terminator token in the error arm. Shares the resync contract with 1884 (a failed statement resumes at the start of the next line).

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Diagnostics (misplaced primary error + cascade; a following statement silently dropped)

Status: Fixed (bug-staging-59, agent A)
Regression Test: tests/syntax/parser/dangling-operator-keeps-next-line-invalid
Found by: bug hunt 2026-11-11 (b4)

`FileParser::parse_primary` (`src/ast/expr/mod.rs`) does `let token = self.advance().clone()`
before matching, and its fallback arm reports `MFB_PARSE_EXPECTED_EXPRESSION` on the token
it has already consumed. When the missing operand sits at the end of a line, that token is the
`Newline` — the statement terminator. The statement fails, `parse_statement_block` calls
`synchronize()`, and `synchronize` now runs from the *first token of the next line* to the
next newline: the following statement is thrown away without any diagnostic. If that
statement was `END IF` / `END WHILE` / `NEXT`, the block never closes and the function
cascades exactly as in bug-1681 ("Expected an expression" at `END FUNC`, "IF block must end
with END IF." at EOF, `MFB_PARSE_UNTERMINATED_BLOCK` on the `FUNC` line).

In the mutation harness (`/tmp/bughunt/parse`, 42 valid programs, `mfb build -q`), 267
"append `+` to a line" mutants produced 27 multi-error cascades and 12 misplaced first
errors; every one traces to the swallowed next line.

**Correct behavior:** a missing operand at end of line reports once, at the operator or the
newline, and the parser resumes at the start of the next line, so the next statement is
parsed (and its own errors reported) and the enclosing block still closes.

References:

- `mfb spec diagnostics` — one error per mistake.
- `bugs/bug-1681-…` — the downstream shape (missing END) this bug manufactures; distinct root cause.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64).

Repro 1 — the next line is `END IF`:

```
IMPORT io

FUNC main() AS Nothing
  MUT i AS Integer = 0
  IF i = 0 THEN
    i = i + 1 +
  END IF
  io::print("after")
END FUNC
```

- Observed (5 diagnostics):
  ```
  src/main.mfb:6 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
  src/main.mfb:9 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
  src/main.mfb:9 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
  src/main.mfb:10 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: IF block must end with END IF.
  src/main.mfb:3 error[1-102-0006 MFB_PARSE_UNTERMINATED_BLOCK]: Function block reached end-of-file before its END statement.
  ```
- Expected: the line-6 diagnostic only.

Repro 2 — proof the next line is discarded unread:

```
IMPORT io

FUNC main() AS Nothing
  MUT i AS Integer = 0
  i = i + 1 +
  LET = 5
  io::print("after")
END FUNC
```

- Observed: only `src/main.mfb:5 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]`. The
  invalid `LET = 5` on line 6 is never reported.
- Contrast: delete line 5 and `LET = 5` alone reports `MFB_PARSE_INVALID_IDENTIFIER`
  "Binding name must be an identifier." at line 5.

The same happens with `LET b = TRUE AND` followed by `END IF`, and with `WHILE i < 5000 +`
(the header's dangling operator eats the first body line).

## Root Cause

`src/ast/expr/mod.rs:parse_primary` — the fallback `_ =>` arm reports on a token that
`self.advance()` already consumed. When that token is `TokenKind::Newline` (or `Colon`), the
statement terminator is gone; `src/ast/stmt.rs:parse_statement_block`'s
`synchronize()` (`src/ast/parser.rs:synchronize`, "advance until newline/colon/EOF") then
skips the entire following line. The EOF arm above it deliberately does *not* advance
(bug-89), which shows the intended shape.

## Goal

- Repro 1 yields exactly one diagnostic (line 6); repro 2 yields the line-5 error and the
  line-6 `MFB_PARSE_INVALID_IDENTIFIER`.

### Non-goals (must NOT change)

- bug-89's EOF guard in `parse_primary`.
- The bracket rule (§2.6): inside an open `(`/`[`/`{` there is no Newline token, so
  `f(a +⏎ b)` keeps parsing across lines.

## Blast Radius

- `src/ast/expr/mod.rs:parse_primary` fallback arm — fixed by this bug (peek, report, do not
  consume when the token is a statement terminator; or un-advance).
- `src/ast/expr/mod.rs` grouped-expression arm (`consume_kind(RParen, …)`) — same consumed-token
  hazard inside brackets is harmless (no Newline tokens there); unaffected.
- Any other `advance()`-then-report site in `src/ast/**` — audit with
  `grep -n 'advance().clone()' src/ast` and check whether the token can be a terminator.

## Fix Design

In the fallback arm, if the consumed token is `Newline`/`Colon`/`Eof`, step the cursor back
(`self.current -= 1`) before reporting, or restructure to `peek()`/match/`advance()` so
terminators are never consumed by a failed primary. Expect goldens whose cascades shrink.

## Phases

### Phase 1 — failing test + audit

- [ ] Golden `tests/syntax/errors/dangling-operator-keeps-next-line-invalid` with both repros.
- [ ] Audit `advance().clone()` sites per Blast Radius.

### Phase 2 — the fix

- [ ] `parse_primary` leaves terminators unconsumed.

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; every golden delta must
      be only vanished cascade lines.

## Validation Plan

- Regression test: the golden above; rerun the harness's `trailing-plus` mutants — zero
  `MISPLACED`.
- Doc sync: none expected.

## Open Decisions

- Report location: at the dangling operator (previous token) rather than at the newline would
  read better; either is acceptable.

## Fix (bug-staging-59, agent A)

`parse_primary` (`src/ast/expr/mod.rs`) steps the cursor back over a `Newline`/`Colon` its
`advance()` just took before reporting `MFB_PARSE_EXPECTED_EXPRESSION`: a failed primary never
consumes the statement terminator, so the statement fails at the dangling operator and the
parser resumes at the start of the NEXT line (bug-89's EOF guard and the bracket rule are
untouched). Shares the "a failed statement resumes at the next line" contract with bug-1884.

Report location: the line terminator (the end of the dangling operator's own line).

Measured: `tests/syntax/parser/dangling-operator-keeps-next-line-invalid` (repro 1: one
diagnostic at the dangling-operator line and the `END IF` still closes; repro 2: the line-5
error plus the line-6 `MFB_PARSE_INVALID_IDENTIFIER`) is RED on the unfixed compiler (the next
line was discarded; 5 cascade diagnostics) and green now; the loop-header form
(`WHILE i < 5000 +`) is pinned by `tests/syntax/parser/failed-block-header-no-cascade-invalid`
(bug-1886's fixture). Existing goldens expected to move from this change alone: none
(`test-accept.sh` over the 23 fixtures whose golden carries an `MFB_PARSE_` rule passes).
