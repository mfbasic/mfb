# bug-1548: `mfb fmt` opens a phantom block when a line starts with `tcase`/`tgroup` used as an ordinary identifier (`tcase = tgroup(tcase)`), over-indenting the rest of the file

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (formatter corrupts the indentation of a valid program; deterministic, so `--check` then "passes" on the wrong layout)

Status: Open
Regression Test: `src/fmt/tests/mod.rs` unit test (new), e.g. `tcase_assignment_opens_no_block`; plus a `tests/cli/cli_fmt_contextual_names.rs` project fixture whose `main.mfb` uses `tcase`/`tgroup` as a MUT and a function

Found by: bug hunt 2026-11-11 (c5)

`fmt::contextual_block_opener` treats any logical line whose **first whitespace-delimited
word** is `TGROUP` or `TCASE` (any case) as a test-block opener and pushes a `Block::Tcase` /
`Block::Tgroup` frame — whenever the line produced no other structural op. The parser's rule
(and the spec's) is that `TGROUP`/`TCASE` are contextual: they are recognized **only inside a
`TESTING` block** and are ordinary identifiers everywhere else. So a valid program that
assigns to a `MUT tcase`, or calls a user function `tgroup (…)` as a statement, gets a frame
pushed that nothing ever pops: every following line — including the function's own `END FUNC`
— is printed one level too deep, and the error compounds with each such line. The output is
stable, so a second `mfb fmt` (or `--check`) reports the mangled file as formatted.

The correct behavior a fix produces: `contextual_block_opener` only fires while the block
stack contains a `Block::Testing` (or `Tgroup`) frame, mirroring the parser; outside
`TESTING` a line-leading `tcase`/`tgroup` is an identifier and the line is printed at the
surrounding level with no stack effect.

References:

- `mfb spec language test-framework` "Structure": "Only TESTING is a reserved keyword.
  TGROUP and TCASE are contextual — they are recognized only inside a TESTING block, so
  existing programs that use them as identifiers are unaffected."
- `mfb spec tooling fmt` "Block-structure operation model": "TGROUP and TCASE are contextual
  identifiers … recognized word-wise from the start of a line by contextual_block_opener" —
  the spec text documents the current (unconditional) rule; it should be amended to say
  "inside a TESTING block" with the fix.
- `src/fmt.rs` doc comment on `MAX_NESTING_DEPTH`: "Every program the parser admits still
  formats" — the intent that fmt follows the parser's block model.
- bug-348 (origin of `contextual_block_opener`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

`src/main.mfb` (builds and prints `one` / `1`):

```
IMPORT io

FUNC tgroup(n AS Integer) AS Integer
  RETURN n + 1
END FUNC

FUNC main() AS Nothing
  MUT tcase = 0
  tcase = tgroup(tcase)
  IF tcase = 1 THEN
    io::print("one")
  END IF
  tgroup(3)
  io::print(toString(tcase))
END FUNC
```

```
mfb fmt src/main.mfb      → Formatted src/main.mfb
diff before after
```

- Observed (every line after `tcase = tgroup(tcase)` gains one indent level):

```
10,15c10,15
<   IF tcase = 1 THEN
<     io::print("one")
<   END IF
<   tgroup(3)
<   io::print(toString(tcase))
< END FUNC
---
>     IF tcase = 1 THEN
>       io::print("one")
>     END IF
>     tgroup(3)
>     io::print(toString(tcase))
>   END FUNC
```

  A second `mfb fmt` prints `Already formatted: 1 file(s) unchanged` — the wrong layout is
  the fixed point. The program still builds and prints `one` / `1` (indentation is not
  semantic), so the damage is purely to the source.
- Expected: `Already formatted: 1 file(s) unchanged` on the first run — the input is already
  in canonical form; `tcase = …` is an ordinary assignment statement.

Contrast cases (work today):

- `tgroup(3)` (no space before `(`): the first word is `tgroup(3)`, which does not equal
  `tgroup`, so no frame is pushed — the bug depends on a space after the name
  (`tcase = …`, `tgroup (3)`).
- `LET tcase = 1` / `MUT tcase = 0`: the line's first word is `LET`/`MUT`; unaffected.
- The same names inside a real `TESTING` block are opened and closed correctly (bug-348).

## Root Cause

`src/fmt.rs:format_source` — after `structural_ops` returns no ops for the logical line, it
calls `contextual_block_opener(trimmed)`, which compares only the first word of the line
against `TGROUP`/`TCASE` case-insensitively and returns a block to push. Nothing consults the
block stack, so the check is live outside `TESTING`, where the parser never treats the words
as keywords (`src/ast/parser.rs` dispatches `parse_testing_block` only on
`Keyword::Testing`; `src/ast/testing.rs:parse_test_group_inner` is the only place
`check_identifier_ci("TCASE")`/`("TGROUP")` is consulted). An `Open` with no matching `End`
leaves the frame on the stack for the rest of the file.

## Goal

- `mfb fmt` leaves the repro unchanged, and an unformatted variant of it formats to the
  canonical layout above (no extra level after line 9).
- Inside `TESTING … END TESTING`, `TGROUP "…"`/`TCASE "…"` still open frames and
  `END TGROUP`/`END TCASE` still close them (bug-348 tests stay green).

### Non-goals (must NOT change)

- Casing: `tcase`/`tgroup` are never re-cased (they are not lexer keywords).
- The parser's contextual rule itself.
- No golden re-baseline; the fmt unit tests in `src/fmt/tests/mod.rs` must keep passing.

## Blast Radius

- `src/fmt.rs:contextual_block_opener` + its call site in `format_source` — fixed here.
- `src/fmt.rs:classify` `K::Testing` arm — unaffected (`TESTING` is a real keyword).
- `src/fmt.rs:is_doc_start` / `is_link_start` — similar word-wise openers, but `DOC` requires
  only attribute words after it and `LINK` requires a string literal, so `doc = 1` and
  `link = "x"` do not misfire (checked: `is_doc_attr_rest("= 1")` is false). Unaffected.

## Fix Design

Pass the stack (or a `bool in_testing = stack.iter().any(|b| matches!(b, Block::Testing |
Block::Tgroup))`) into the contextual check and only push when inside a `TESTING` frame. A
`TCASE` is also only legal inside a `TGROUP`, but the looser "inside TESTING" test is enough
to mirror the parser's recognition rule and keeps malformed-but-inside-TESTING layouts
formatting as today. Update the `mfb spec tooling fmt` sentence to state the condition.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `src/fmt/tests/mod.rs::tcase_assignment_outside_testing_opens_no_block` with the
      repro source; assert `format_source(src, 2) == src`. Confirm it fails.
- [ ] Add a sibling test with `tgroup (3)` as a call statement.

Acceptance: both tests fail with the over-indented output.
Commit: —

### Phase 2 — the fix

- [ ] Gate `contextual_block_opener` on an enclosing `Block::Testing`/`Block::Tgroup` frame.
- [ ] Amend the fmt spec topic sentence quoted above.

Acceptance: the new tests pass; bug-348 tests pass.
Commit: —

### Phase 3 — validation

- [ ] `cargo test fmt` (unit + `tests/cli/cli_fmt_*`); run `mfb fmt --check` over
      `tests/**/src/*.mfb` copies to confirm no fixture changes layout.

Acceptance: green; no fixture diff.
Commit: —

## Validation Plan

- Regression test(s): the two unit tests above.
- Runtime proof: `mfb fmt` on the repro prints `Already formatted`.
- Doc sync: `src/docs/spec/tooling/*fmt*` "Block-structure operation model" sentence.
- Landing gate: `cargo test fmt`, `cargo test --test cli_fmt_multiline_brackets` et al.
- Full tier: the scheduled background run.

## Open Decisions

- Whether to also require a string literal after `TGROUP`/`TCASE` (as the parser's
  `consume_test_description` does) — recommended no: inside `TESTING` a missing description
  is a parse error and fmt should still indent the block shape.

## Summary

A one-condition fix in `format_source`/`contextual_block_opener`; the risk is only in keeping
bug-348's TESTING indentation intact, which its tests cover.
