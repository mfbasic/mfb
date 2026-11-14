# bug-1550: a misplaced line inside `TESTING`/`TGROUP` (a `TCASE` directly under `TESTING`, a bare `END`) reports every following line of the misplaced construct — one mistake, one `MFB_PARSE_TESTING_EXPECTED_*` per line

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (cascading errors after one real error; a wrong-kind `END` also yields a second, misleading error on the same line)

Status: Open
Regression Test: (proposed) `tests/syntax/parser/testing-misplaced-tcase-no-cascade-invalid/` and `tests/syntax/parser/testing-end-wrong-kind-invalid/` — each must report exactly one diagnostic for the one mistake (plus at most one for an orphaned closer)

Found by: bug hunt 2026-11-11 (c5)

The `TESTING` block parser recovers from an unexpected line with `synchronize()`, which skips
to the end of **that line only** (`src/ast/parser.rs:synchronize` advances until
`Newline`/`Colon`/`Eof`). Both loops — `parse_testing_block` ("may contain only TGROUP
groups") and `parse_test_group_inner` ("may contain only TCASE cases and nested TGROUP
groups") — then re-enter and report the *next* line of the same misplaced construct with the
identical diagnostic. A `TCASE` written directly under `TESTING` (a plausible mistake: the
spec's own first example nests it under a `TGROUP`) is therefore reported once per line of
its body plus its `END TCASE`; a bare `END` in a `TGROUP` is reported, then every line that
follows until `END TESTING` — including the real `END TESTING` and the function after it —
gets `MFB_PARSE_TESTING_EXPECTED_TGROUP`.

A second, smaller symptom in the same file: closing a `TCASE` with `END TGROUP` reports
`MFB_PARSE_UNEXPECTED_TOKEN` ("END must name the block kind it closes") and then, because
`consume_end_contextual` has consumed `END` but not `TGROUP`, the group loop sees the word
`TGROUP` and tries to parse a *new group* from it — adding a false
`MFB_PARSE_TESTING_DESCRIPTION` ("a TGROUP/TCASE requires a string-literal description") on
the same line.

The correct behavior a fix produces: one diagnostic per mistake, located at the mistake; the
rest of the misplaced construct (through its own `END TCASE`/`END TGROUP`) is skipped without
further reports; a wrong-kind `END` consumes its whole line.

References:

- `mfb spec language test-framework` "Structure" — `TESTING NEWLINE Group* END TESTING`,
  `Group := TGROUP <string> NEWLINE Member* END TGROUP`.
- bug-1887 (top-level per-line cascade), bug-1886 (statement-block header spill; its blast
  radius lists `src/ast/testing.rs` as "same pattern; audit") — this is that audit item,
  measured.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`), macOS aarch64.

### (a) `TCASE` directly under `TESTING`; a statement directly under `TGROUP`

```
IMPORT io
FUNC main() AS Nothing
  io::print("x")
END FUNC
TESTING
  TCASE "case directly in testing"
    expectInteger(1, 1)
  END TCASE
  TGROUP "g"
    LET x = 1
    TCASE "ok"
      expectInteger(1, 1)
    END TCASE
  END TGROUP
END TESTING
FUNC after() AS Integer
  RETURN 1 +
END FUNC
```

- Observed:

```
main.mfb:6 error[1-102-0010 MFB_PARSE_TESTING_EXPECTED_TGROUP]: a TESTING block may contain only TGROUP groups
main.mfb:7 error[1-102-0010 MFB_PARSE_TESTING_EXPECTED_TGROUP]: a TESTING block may contain only TGROUP groups
main.mfb:8 error[1-102-0010 MFB_PARSE_TESTING_EXPECTED_TGROUP]: a TESTING block may contain only TGROUP groups
main.mfb:10 error[1-102-0011 MFB_PARSE_TESTING_EXPECTED_TCASE]: a TGROUP may contain only TCASE cases and nested TGROUP groups
main.mfb:17 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
main.mfb:18 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
```

- Expected: one `MFB_PARSE_TESTING_EXPECTED_TGROUP` at line 6 (lines 7–8 are the body and
  closer of the construct already reported), one `MFB_PARSE_TESTING_EXPECTED_TCASE` at line
  10, and the genuine line-17/18 errors. Three diagnostics for one `TCASE` is the cascade.

### (b) bare `END` closing a `TGROUP`

```
TESTING
  TGROUP "g"
    TCASE "ok"
      expectInteger(1, 1)
    END TCASE
  END
END TESTING
FUNC after() AS Integer
  RETURN 1 +
END FUNC
```
(preceded by the same `IMPORT io` / `main` as above, so `END` is line 10)

- Observed: `TESTING_EXPECTED_TCASE` at 10, then `UNEXPECTED_TOKEN` **and**
  `TESTING_EXPECTED_TGROUP` at 11 (`END TESTING`), `TESTING_EXPECTED_TGROUP` at 12, 13, 14
  (the `FUNC after()` header, its `RETURN`, its `END FUNC`), `UNEXPECTED_TOKEN` at 15 — seven
  diagnostics; the real `RETURN 1 +` error is never reported as such.
- Expected: one diagnostic at line 10 ("END must name the block kind it closes (END
  TGROUP)"), then the file parses on; lines 13–14 report the genuine `RETURN 1 +` errors.

### (c) `END TGROUP` closing a `TCASE`

```
TESTING
  TGROUP "g"
    TCASE "wrong closer"
      expectInteger(1, 1)
    END TGROUP
  END TGROUP
END TESTING
```
(line 9 is the first `END TGROUP`)

- Observed: `main.mfb:9 MFB_PARSE_UNEXPECTED_TOKEN` **and**
  `main.mfb:9 MFB_PARSE_TESTING_DESCRIPTION: a TGROUP/TCASE requires a string-literal description`.
- Expected: only the first.

## Root Cause

- (a)/(b): `src/ast/testing.rs:parse_testing_block` and `parse_test_group_inner` — the
  `else` arms `report(...)` then `self.synchronize()`, which stops at the first
  `Newline`; the loop condition (`!is_end_block(Testing)` / `!is_end_contextual("TGROUP")`)
  is true for every body line of the misplaced construct, so each is reported in turn. In
  (b) the bare `END` is consumed line-wise, and `parse_test_group_inner`'s loop then runs
  past the group's real end: `END TESTING` is not `END TGROUP`, so the loop exits on
  `is_end_block(Testing)`, `consume_end_contextual("TGROUP")` eats `END` and reports on
  `TESTING`, and `parse_testing_block` then sees `TESTING`, `FUNC`, `RETURN`, `END` as
  non-`TGROUP` lines — the per-line cascade continues to the next `END TESTING`-shaped token
  or EOF.
- (c): `src/ast/testing.rs:consume_end_contextual` returns `false` after `consume_keyword(End)`
  succeeded but `consume_contextual(name)` failed, leaving the cursor on the wrong kind word;
  `parse_test_group_inner`'s loop then matches `check_identifier_ci("TGROUP")` on that word
  and calls `parse_test_group`, whose `consume_test_description` reports the false second
  error.

## Goal

- Repro (a) reports exactly 2 testing diagnostics (lines 6 and 10) plus the 2 genuine ones.
- Repro (b) reports 1 diagnostic at line 10 plus the 2 genuine ones.
- Repro (c) reports 1 diagnostic at line 9.

### Non-goals (must NOT change)

- The diagnostic codes/messages for the first report at each site.
- The TGROUP depth guard (`enter_stmt`, bug-193).
- Well-formed `TESTING` parsing and `mfb test` behavior.

## Blast Radius

- `src/ast/testing.rs:parse_testing_block` else-arm — fixed here (skip a misplaced `TCASE`
  through its `END TCASE`; skip an unknown line to the next `TGROUP`/`END TESTING`).
- `src/ast/testing.rs:parse_test_group_inner` else-arm — fixed here (same, through the
  construct's own `END`).
- `src/ast/testing.rs:consume_end_contextual` — fixed here (on a wrong kind word, `synchronize`
  to end of line before returning `false`).
- `src/ast/parser.rs:parse_file` top-level else-arm — bug-1887 (same pattern, separate doc).
- `src/ast/link_items.rs` LINK item loop — bug-1552 (same pattern, separate doc).

## Fix Design

In the two else-arms, when the offending line *starts a known construct* (`TCASE` under
`TESTING`), parse it with the normal case parser so its body is consumed and only the
placement error is reported; for any other line, after reporting, skip lines until the next
`TGROUP`/`TCASE`/`END TGROUP`/`END TESTING` token at line start instead of one line. In
`consume_end_contextual`, call `synchronize()` after the failed `consume_contextual`.
Expected golden shift: any `tests/syntax/**testing**-invalid` fixture pinning the cascade
loses lines; inspect each.

## Phases

### Phase 1 — failing tests + audit

- [ ] Add the two fixtures named above with the expected (de-cascaded) diagnostics; confirm
      they fail today with the outputs quoted here.

Acceptance: fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Recovery in the two loops; line-wise skip in `consume_end_contextual`.

Acceptance: fixtures pass; `src/ast/testing/tests.rs` green.
Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; inspect every changed
      `*-invalid` golden for removed cascade lines only.

Acceptance: green or intended-only deltas.
Commit: —

## Validation Plan

- Regression test(s): the two fixtures; a unit test in `src/ast/testing/tests.rs` for (c).
- Runtime proof: the three repros under `mfb build -q`.
- Doc sync: none expected (no contract change).
- Landing gate: parser unit tests, syntax goldens.
- Full tier: scheduled background run.

## Open Decisions

- Whether a misplaced `TCASE` under `TESTING` should be *accepted* with a warning (the test
  would still run) — recommended no; the spec grammar is explicit.

## Summary

Three small recovery fixes in `src/ast/testing.rs`; the risk is in golden churn for existing
TESTING-error fixtures, which must only lose cascade lines.
