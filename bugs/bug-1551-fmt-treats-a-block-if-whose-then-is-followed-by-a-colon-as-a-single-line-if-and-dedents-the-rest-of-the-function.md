# bug-1551: `mfb fmt` treats a block `IF … THEN :` (THEN followed only by a `:` separator, which the parser reads as a multi-line IF) as a single-line IF — its body is not indented and its `END IF` pops the enclosing FUNC, dedenting the rest of the function to column 0

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (formatter/parser disagree on which IF form a valid line is; the formatter then mis-nests the whole remainder of the function)

Status: Open
Regression Test: `src/fmt/tests/mod.rs` unit test (new), e.g. `if_then_colon_is_a_block_if`

Found by: bug hunt 2026-11-11 (c5)

The parser decides between the inline and block forms of `IF` by asking whether a *statement
end* follows `THEN` (`src/ast/stmt.rs:parse_if_statement`: `if !self.is_statement_end() {
inline } else { block }`), and `is_statement_end` is true for `Newline`, `Colon` **and** `Eof`.
So `IF a = 1 THEN :` followed by a body and `END IF` is a legal block IF — the compiler accepts
it and runs the body (it also arose 3× in the b4 mutation corpus as `IF … THEN : :`, all
ACCEPTED). The formatter's rule (`src/fmt.rs:structural_ops`) is different: an `IF` opens a
block only when `THEN` is the line's **last significant token**; a trailing `:` is a
`Sig::Other`, so the line is classified as a single-line IF and opens nothing. The body is
then printed at the FUNC level, and the `END IF` — which the parser requires — is an
`Op::End` with no matching frame: it pops the `Func` frame instead, and every line to the end
of the function (including its `END FUNC`) is printed at column 0. The result is stable, so
`--check` accepts the mangled layout.

The correct behavior a fix produces: fmt uses the parser's test — `IF` opens a block when
the tokens after `THEN` are nothing, or only `:` separators (optionally followed by a
comment); any other token after `THEN` is the inline form.

References:

- `src/ast/stmt.rs:parse_if_statement` + `src/ast/parser.rs:is_statement_end` — the
  parser's rule (the `Colon` arm).
- `mfb spec tooling fmt` "Single-line vs multi-line IF": "A multi-line IF is recognized only
  when the first keyword is IF and the line's last significant token is THEN." — documents
  the current rule; it diverges from the parser and should be aligned with the fix.
- `mfb spec language control-flow` — the two IF forms.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

`src/main.mfb` — builds, prints `block` then `after`:

```
IMPORT io
FUNC main() AS Nothing
  LET a = 1
  IF a = 1 THEN :
    io::print("block")
  END IF
  io::print("after")
END FUNC
```

```
mfb build -q . && ./build/p1.out     → block / after   (so the parser reads a block IF)
mfb fmt src/main.mfb                 → Formatted src/main.mfb
diff before after
```

- Observed:

```
5,7c5,7
<     io::print("block")
<   END IF
<   io::print("after")
---
>   io::print("block")
> END IF
> io::print("after")
```

  (`END IF` popped the FUNC frame; `io::print("after")` and — in a longer function — every
  further statement sit at column 0. A second `mfb fmt` reports `Already formatted`.)
- Expected: `Already formatted: 1 file(s) unchanged` — the input is the canonical layout of a
  block IF.

Contrast cases (correct today): `IF a = 1 THEN` (no colon) and `IF a = 1 THEN ' comment`
both open a block; `IF a = 1 THEN io::print("x")` is inline and opens nothing.

## Root Cause

`src/fmt.rs:structural_ops`:

```rust
let multiline_if =
    first_kw == Some(Keyword::If) && matches!(sig.last(), Some(Sig::Kw(Keyword::Then)));
```

`scan_line` records `:` as `Sig::Other` (the `':'` arm), so `sig.last()` is `Other`, not
`Then`, and `classify` returns `None` for the `IF`. The `END IF` later becomes
`Op::End(Some(If))`, and `apply_ops` pops whatever is on top (`Block::Func`).

## Goal

- The repro is left unchanged by `mfb fmt`; `IF c THEN : :` (two separators) likewise.
- Inline IFs (`IF c THEN stmt`, `IF c THEN stmt ELSE stmt`) still open nothing.

### Non-goals (must NOT change)

- The parser's rule. (Whether `IF c THEN : stmt` *should* be a block IF is a language
  question; fmt must simply agree with the parser as it stands.)
- Casing or any other fmt rule.

## Blast Radius

- `src/fmt.rs:structural_ops` `multiline_if` — fixed here.
- `ELSEIF c THEN :` — same tokenization; `Op::Else` has no stack effect, so unaffected.
- `CASE x :`? `CASE` is matched as `Op::Case` regardless of trailing tokens — unaffected.

## Fix Design

Compute `multiline_if` as: first keyword `If`, and after the last `Then` every remaining
`Sig` is a `:` separator. The scanner does not currently distinguish `:` from other
punctuation in `Sig`; add a `Sig::Colon` variant (emitted by the single-`:` arm only) and test
`sig[then_idx+1..].iter().all(|s| matches!(s, Sig::Colon))`. Update the fmt spec sentence.

## Phases

### Phase 1 — failing test

- [ ] `src/fmt/tests/mod.rs::if_then_colon_is_a_block_if` — `format_source(repro, 2) ==
      repro`. Confirm it fails with the dedented output.

Acceptance: fails as documented.
Commit: —

### Phase 2 — the fix

- [ ] `Sig::Colon`; `multiline_if` per the design; spec sentence.

Acceptance: test passes; existing fmt tests pass.
Commit: —

### Phase 3 — validation

- [ ] `cargo test fmt`; `mfb fmt --check` over copies of `tests/**/src/*.mfb` — no fixture
      changes layout.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the unit test above.
- Runtime proof: `mfb fmt` on the repro prints `Already formatted`.
- Doc sync: `src/docs/spec/tooling/05_fmt.md` "Single-line vs multi-line IF".
- Landing gate: `cargo test fmt` + `tests/cli/cli_fmt_*`.
- Full tier: scheduled background run.

## Open Decisions

- None.

## Summary

A one-predicate change in `structural_ops`; the risk is in not regressing the inline-IF
detection, which the existing fmt tests pin.
