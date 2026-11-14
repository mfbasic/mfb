# bug-1552: a failed `CSTRUCT` header inside a `LINK` block (missing `AS <Type>`) reports every field line and the closing `END` line as "A LINK block may only contain native FUNC and CSTRUCT declarations" — one mistake, one error per body line

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Diagnostics (cascading errors after one real error; the LINK-block instance of the header-spill pattern in bug-1886/bug-1887)

Status: Open
Regression Test: (proposed) `tests/syntax/native/native-cstruct-header-no-cascade-invalid/` — the repro must report one diagnostic at the `CSTRUCT` line (plus the genuine `RETURN 1 +` errors later in the file)

Found by: bug hunt 2026-11-11 (c5)

`src/ast/link_items.rs:parse_cstruct` reports a malformed header (`CSTRUCT Pt` without the
required `AS <Type>`), calls `synchronize()` — which skips to the end of **that line only** —
and returns `None`. The caller `parse_link_block` then `synchronize()`s once more (a no-op at
the newline) and re-enters its item loop, where each field line (`x CInt32`, `y CInt32`) and
the struct's own `END CSTRUCT`/`END FUNC` line is neither `FUNC`, `CSTRUCT` nor `END LINK`,
so each one gets `MFB_PARSE_UNEXPECTED_STATEMENT` "A LINK block may only contain native FUNC
and CSTRUCT declarations." The body of the construct that was already diagnosed is reported
line by line.

The correct behavior a fix produces: one diagnostic at the `CSTRUCT` header; the parser then
skips the struct body through its `END CSTRUCT` (or to the next `FUNC`/`CSTRUCT`/`END LINK`)
without further reports.

References:

- `mfb spec language native-libraries` / `mfb spec language grammar` `cstructDecl` —
  `CSTRUCT ident AS type { ident nativeType } END CSTRUCT`.
- bug-1886 (statement-block header spill), bug-1887 (top-level per-line cascade), bug-1550
  (TESTING per-line cascade) — same recovery pattern at different sites.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q`), macOS aarch64.

```
IMPORT io
LINK "demo" AS demoLink
  CSTRUCT Pt
    x CInt32
    y CInt32
  END FUNC
  FUNC other(h AS Integer) AS Integer
    SYMBOL "demo_other"
    ABI (h CInt32) AS r CInt32
  END FUNC
END LINK
FUNC main() AS Integer
  RETURN 1 +
END FUNC
```

- Observed:

```
main.mfb:3 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
main.mfb:4 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
main.mfb:5 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
main.mfb:6 error[1-102-0004 MFB_PARSE_UNEXPECTED_STATEMENT]: parser found an unexpected statement
main.mfb:13 error[1-102-0001 MFB_PARSE_EXPECTED_EXPRESSION]: parser expected an expression
main.mfb:14 error[1-102-0005 MFB_PARSE_UNEXPECTED_TOKEN]: parser found an unexpected token
```

- Expected: the line-3 header error ("CSTRUCT requires `AS <Type>` …"), then the genuine
  line-13/14 errors — four diagnostics, not six. Lines 4–6 are the body of the construct
  already reported.

Contrast cases (correct today, same binary): a *well-formed* `CSTRUCT Pt AS Point` closed by
`END FUNC` reports exactly one `MFB_PARSE_UNEXPECTED_TOKEN` at the `END FUNC` line (the "END
must name the block kind it closes" path); a LINK `FUNC` closed by `END FREE` likewise reports
once; a stray `LET x = 1` inside a LINK reports once. Only the failed-header path cascades.

## Root Cause

`src/ast/link_items.rs:parse_cstruct` — on a missing `AS`: `report(...)`, `self.synchronize()`,
`return None` (also the `?` on `consume_identifier` for the name). `parse_link_block`'s
`CSTRUCT` arm does `self.synchronize(); self.skip_separators(); continue;` and the loop's
fall-through arm reports every non-`FUNC`/`CSTRUCT`/`END LINK` line with
`MFB_PARSE_UNEXPECTED_STATEMENT`. `synchronize` (`src/ast/parser.rs`) stops at the first
`Newline`/`Colon`, so recovery is one physical line, not one construct.

## Goal

- The repro reports one diagnostic for the `CSTRUCT` header and none for lines 4–6.
- A failed LINK `FUNC` header (if reachable without a lexer error) recovers the same way.

### Non-goals (must NOT change)

- The header diagnostics' codes/messages.
- Well-formed LINK parsing; the `END must name the block kind` checks.

## Blast Radius

- `src/ast/link_items.rs:parse_cstruct` header failure + `parse_link_block` CSTRUCT arm —
  fixed here.
- `src/ast/link_items.rs:parse_link_function` header failure + the FUNC arm — same pattern;
  audit (a bad header there was only reachable via a lexer error in this hunt).
- `src/ast/testing.rs` — bug-1550; `src/ast/parser.rs:parse_file` — bug-1887.

## Fix Design

On a header failure inside `parse_cstruct`, after reporting, consume lines until `END
CSTRUCT` (consume it) or until a line starting `FUNC`/`CSTRUCT`/`END LINK` (leave it), then
return `None`; the caller's extra `synchronize()` becomes unnecessary. Expected golden shift:
any `tests/syntax/native/*-invalid` fixture pinning the cascade loses lines — inspect each.

## Phases

### Phase 1 — failing test

- [ ] Add the fixture above with the four expected diagnostics; confirm it fails today with
      six.

Acceptance: fails as documented.
Commit: —

### Phase 2 — the fix

- [ ] Construct-level skip in `parse_cstruct` (and `parse_link_function` if its header path
      can fail without a lexer error).

Acceptance: fixture passes; `src/ast/link_items.rs` unit tests pass.
Commit: —

### Phase 3 — validation

- [ ] `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`; inspect native goldens.

Acceptance: green or cascade-only removals.
Commit: —

## Validation Plan

- Regression test(s): the fixture; a unit test next to `cstruct_end_must_name_cstruct`.
- Runtime proof: the repro under `mfb build -q`.
- Doc sync: none expected.
- Landing gate: parser unit tests + `tests/syntax/native` goldens.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

A recovery-granularity fix at one site; the risk is confined to golden churn in native
`*-invalid` fixtures.
