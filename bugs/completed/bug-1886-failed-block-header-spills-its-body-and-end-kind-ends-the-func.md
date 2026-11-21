# bug-1886: a block header that fails to parse (`IF x` without THEN, a deleted/misspelled `WHILE`/`FOR`, a bare `END`) spills its body into the function, and the block's own `END IF`/`END WHILE` then ends the FUNC with the false message "END must name the block kind it closes" — every later line is an "unexpected top-level statement"

> **Cause (coordinator, phase 40).** (1) a failed block header returns `None` so its body spills into the enclosing block; (2) `parse_function` (`src/ast/items.rs`) treats any `END` as its own and demands `FUNC`. Fix both with the END-pairing contract shared with 1681 and 1587: a failed header still parses its block to the matching `END <kind>`; a stray `END <other-kind>` in the function-body loop is reported once and skipped.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: MED
Class: Diagnostics (misleading message + cascade after one real error)

Status: Fixed (bug-staging-59, agent A)
Regression Test: tests/syntax/parser/failed-block-header-no-cascade-invalid
Found by: bug hunt 2026-11-11 (b4)

Two cooperating defects. (1) When a block header fails (`parse_if` cannot find `THEN`,
or the header keyword is missing so the line is an expression statement — see bug-1889), the
block statement returns `None` and its body lines are parsed as statements of the enclosing
block. (2) The function-body loop in `src/ast/items.rs:parse_function` takes **any** `END`
as the function's own end: `END IF` / `END WHILE` / `NEXT`-less `END` reach
`consume_keyword(Keyword::Func, "END must name the block kind it closes.")`, which fails with
a message that is false (the END *does* name a kind — the wrong one), `synchronize()`s, and
abandons the FUNC. Every remaining line, including the real `END FUNC`, is then reported as
`MFB_PARSE_UNEXPECTED_STATEMENT` "Expected an IMPORT, LET, MUT, FUNC, … declaration at the top
level." One mistake → one error per remaining line of the function.

bug-1587 documents defect (2) for one trigger (an inline `TRAP` handler's `END TRAP`); this
bug covers the general triggers the mutation harness hit most — in `/tmp/bughunt/parse` 61
`kw-delete` and 44 `kw-misspell` mutants cascaded this way — and defect (1), which a fix for
(2) alone does not remove (the body would still be spilled and `END IF` still stray).

**Correct behavior:** a failed header still parses its block to the matching `END <kind>` (so
the body stays inside and the END is consumed), and an `END <other-kind>` met by the
function-body loop is reported once ("END IF closes no open block") and skipped without
ending the function.

References:

- `mfb spec diagnostics` — one error per mistake.
- `bugs/bug-1587-…` — the inline-TRAP instance of defect (2); same code site.
- `bugs/bug-1681-…` — the mirror case (END missing); fixing both means an `END <kind>`
  always pairs with the innermost open block of that kind.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`, macOS aarch64).

Repro 1 — missing THEN:

```
IMPORT io

FUNC main() AS Nothing
  LET i = 1
  IF i = 1
    io::print("one")
  END IF
  io::print("after")
END FUNC
```

- Observed (4 diagnostics):
  ```
  src/main.mfb:5 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: IF statements must include THEN.
  src/main.mfb:7 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: END must name the block kind it closes.
  src/main.mfb:8 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: Expected an IMPORT, LET, MUT, FUNC, TYPE, UNION, ENUM, RESOURCE, or LINK declaration at the top level.
  src/main.mfb:9 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: Expected an IMPORT, LET, MUT, FUNC, … at the top level.
  ```
- Expected: the line-5 diagnostic only.

Repro 2 — `WHILE` deleted (mutant `bug147_set_error_path_leak__kw-delete__L26`): the header
line `i < 5000` is accepted silently as an expression statement (bug-1889), the body runs
into the function, `END WHILE` at line 38 gets "END must name the block kind it closes.", and
lines 39–43 are each "unexpected statement … at the top level". No diagnostic names line 26.

Repro 3 — bare `END` in a body (`io::print("a")` / `END` / `io::print("b")` / `END FUNC`):
"END must name the block kind it closes." at the bare END (correct), then two top-level
cascade errors for the lines that follow (incorrect).

Contrast (works): the same mistake inside a `WHILE` body, where `parse_statement_block`'s
terminator list does not include a stray `END IF`, reports the stray END only once.

## Root Cause

- `src/ast/items.rs:parse_function` — the `check_keyword(Keyword::End)` arm consumes `END`,
  requires `FUNC`, and on failure `synchronize()`s and returns `None`: the function is over
  and the top-level loop (`src/ast/parser.rs:parse_file`) reports each body line.
- `src/ast/stmt.rs:parse_if` (and the WHILE/FOR/DO/MATCH header parsers) return `None` on a
  header error without consuming the block, so the body spills.
- The message text "END must name the block kind it closes." (`src/ast/lexical.rs`,
  `src/ast/items.rs:117`) is reused for a mismatched kind, where it is false.

## Goal

- Repro 1: exactly one diagnostic. Repro 2: one diagnostic for the missing header (bug-1889
  decides its text) and the `END WHILE` either pairs or is reported once as stray; no
  top-level cascade. Repro 3: one diagnostic.

### Non-goals (must NOT change)

- `END FUNC` closing a function, `END TRAP` closing a function-level TRAP, and the LINK
  block `END <kind>` checks.
- No golden re-baseline before a fix (`scripts/artifact-gate.sh <mfb> all` first).

## Blast Radius

- `src/ast/items.rs:parse_function` END arm — fixed here (report "END IF does not close an
  open block" and continue the body loop; shared with bug-1587).
- `src/ast/stmt.rs:parse_if`, `parse_while`, `parse_for`, `parse_do`, `parse_match` header
  failures — fixed here (parse the body to the block's END before returning).
- `src/ast/testing.rs` TCASE/TESTING END handling — same pattern; audit.

## Fix Design

Header parsers: on a header error, report, then still call `parse_statement_block` with the
block's terminators and consume the END, returning `None` (or a best-effort statement).
Function body loop: on `END <not FUNC>`, report once with the kind named, consume to end of
line, continue. Expected golden shift: cascade lines disappear from existing `*-invalid`
goldens that pin this shape (inspect each; nothing covered may gain lines).

## Phases

### Phase 1 — failing test + audit

- [ ] Golden `tests/syntax/errors/failed-block-header-no-cascade-invalid` with the three repros.
- [ ] Audit header parsers and END consumers per Blast Radius.

### Phase 2 — the fix

- [ ] Header parsers consume their block on header failure.
- [ ] `parse_function` tolerates a stray `END <kind>`.

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

## Validation Plan

- Regression test: the golden; rerun the harness's `kw-delete`/`kw-misspell` mutants — no
  `END must name the block kind it closes` followed by top-level cascades.
- Doc sync: none expected.

## Open Decisions

- Whether bug-1587 and this bug land as one change (recommended: yes for defect (2)).

## Fix (bug-staging-59, agent A)

Fixed by the END-pairing change in the bug-1681 commit (one design; see its "Fix" section for the
code). The two defects here: (1) a failed block header returns before its body, so the body
spilled into the enclosing block: `IF`, `ELSEIF`, `MATCH`/`CASE`, `FOR`, `FOR EACH`, `WHILE`,
`DO` now parse their body and END after a failed header (`src/ast/block_stmts.rs`), an `IF`
header line carrying an inline statement (a `THEN` followed by something, or tokens after a
condition with no `THEN`) being the one shape that is not a block header; (2) `parse_function`
took any `END` for its own and demanded `FUNC`: it now takes only `END FUNC` (or a bare `END`
that is the last thing in the body), and any other END reaches `reject_stray_closer`: reported
once ("END IF closes no open block.", or "END must name the block kind it closes." for a bare
`END` mid-body) and skipped, never ending the function.

Measured: `tests/syntax/parser/failed-block-header-no-cascade-invalid` (IF without THEN, a
`WHILE` with no condition, a `WHILE` header ending in a dangling operator, FOR without TO,
ELSEIF without THEN, MATCH with no subject, a stray `END IF`, a bare `END` mid-body) reports one
diagnostic per mistake and no top-level cascade; the unfixed compiler cascaded on every one of
them. Repro 2 of the bug (a deleted `WHILE`) is the bug-1889 case (the header line is a valid
expression statement): its `END WHILE` is now reported once as stray, but the missing `WHILE`
line itself is still not named because that needs bug-1889's check (see that doc).
