# bug-1553: `mfb fmt` measures DOC `EXAMPLE` indentation in bytes, so a line indented with a multibyte space (U+00A0) is shifted by its byte width and its whitespace is rewritten to ASCII spaces — fmt and the DOC renderer (`dedent`, bug-19) disagree on the example's shape

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (formatter alters a DOC EXAMPLE's relative indentation and bytes; spec says the relative indent is preserved)

Status: Open
Regression Test: `src/fmt/tests/mod.rs` unit test (new), e.g. `example_relative_indent_counts_chars`

Found by: bug hunt 2026-11-11 (c5)

`src/fmt.rs:flush_example` computes each example line's leading indentation as
`line.len() - line.trim_start().len()` — a **byte** count — both for the common minimum and
for each line's offset from it, then emits `" ".repeat(prefix + rel)` followed by
`line.trim()`. `str::trim_start` strips every Unicode `White_Space` character, so a line
indented with U+00A0 (NO-BREAK SPACE, 2 bytes in UTF-8) counts 2 columns per character and
the original whitespace characters are replaced by ASCII spaces. The DOC renderer's `dedent`
(`src/ast/doc_items.rs:dedent`) was changed by bug-19 to count **chars** for exactly this
input ("A char prefix is also the semantically intended common indentation"), so after
`mfb fmt` the example that `mfb doc` renders is no longer the one the author wrote: the
relative indent changes, and the NBSPs are gone.

The correct behavior a fix produces: `flush_example` counts leading whitespace in chars
(matching `dedent`), so a line indented one NBSP deeper than its neighbor ends up one column
deeper, not two. (Whether the preserved relative whitespace should be re-emitted
character-for-character rather than as ASCII spaces is an open decision below; the spec says
only "relative indent preserved".)

References:

- `mfb spec tooling fmt` "DOC blocks": "EXAMPLE source is not re-cased and is anchored with
  flush_example: each line is shifted to level while preserving its indentation relative to
  the least-indented line in the example".
- `src/ast/doc_items.rs:dedent` doc comment (bug-19): "A char prefix is also the semantically
  intended 'common indentation'."
- `tests/rt-behavior/lexical/bug19_doc_dedent_multibyte_whitespace/src/main.mfb` — the
  committed fixture whose EXAMPLE mixes a space and an NBSP; it is the repro.
- bug-926 (tabs in EXAMPLE collapse to one space) — the sibling byte/char-width issue for
  `\t`; the owner's decision there was that EXAMPLE code is formatted like real source.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
f=tests/rt-behavior/lexical/bug19_doc_dedent_multibyte_whitespace/src/main.mfb
sed -n 10,11p $f | od -An -tx1          # 20 61 0a | c2 a0 c2 a0 62 0a
cp $f /tmp/x.mfb && mfb fmt /tmp/x.mfb  # → Formatted /tmp/x.mfb
sed -n 10,11p /tmp/x.mfb | od -An -c
```

- Observed: the source EXAMPLE lines are `" a"` (one space, 1 column) and `"\u{a0}\u{a0}b"`
  (two NBSPs = 4 bytes, 2 columns), so `b` is one column deeper than `a`. The formatted lines
  are `"    a"` (4 spaces: the base) and `"       b"` (7 spaces: 4 + (4 bytes − 1 byte)); the
  NBSPs are gone and `b` is now **three** columns deeper than `a`.
- Expected: `b` one column deeper than `a` (relative indent counted in characters, as
  `dedent` counts it): `"    a"` and `"     b"` (5 spaces).

Contrast: an EXAMPLE indented only with ASCII spaces keeps its relative indent exactly
(bytes = chars); the committed fixture still builds and prints `7` after fmt because the
EXAMPLE text is not executed.

## Root Cause

`src/fmt.rs:flush_example` — `line.len() - line.trim_start().len()` (bytes) for `min` and
`lead`; `" ".repeat(prefix + rel)` re-emits ASCII spaces. `src/ast/doc_items.rs:dedent` uses
`l.chars().take_while(|c| c.is_whitespace()).count()`.

## Goal

- `flush_example` on `[" a", "\u{a0}\u{a0}b"]` at level 2/indent 2 yields `"    a"` and a
  `b` line exactly one column deeper than `a`.
- ASCII-only examples format byte-identically to today.

### Non-goals (must NOT change)

- DOC body prose handling, `EXAMPLE`/`END EXAMPLE` matching, the DOC renderer.
- bug-926's tab decision (tabs are a separate open bug).

## Blast Radius

- `src/fmt.rs:flush_example` — fixed here.
- `src/fmt.rs:format_doc_block` body lines (`raw.trim()`) — prose; whitespace is not
  significant there. Unaffected.
- `src/fmt.rs:format_source` continuation lines (`cased.trim_end()`) — leading whitespace is
  preserved verbatim, so an NBSP there survives. Unaffected.

## Fix Design

Count leading whitespace with `chars().take_while(char::is_whitespace).count()` for both
`min` and `lead`, mirroring `dedent`. Re-emission stays `" ".repeat(prefix + rel)` unless
the open decision below says otherwise. Update the fmt spec sentence to say "relative
indentation (in characters)".

## Phases

### Phase 1 — failing test

- [ ] `src/fmt/tests/mod.rs::example_relative_indent_counts_chars` with the NBSP input;
      confirm it fails (7 vs 5 columns).

Acceptance: fails as documented.
Commit: —

### Phase 2 — the fix

- [ ] Char-based counts in `flush_example`; spec wording.

Acceptance: test passes; `cargo test fmt` green; the bug-19 fixture formats with `b` one
column deeper than `a`.
Commit: —

### Phase 3 — validation

- [ ] `mfb fmt --check` over copies of `tests/**/src/*.mfb` — only the bug-19 fixture changes
      (and only lines 10–11).

Acceptance: as stated.
Commit: —

## Validation Plan

- Regression test(s): the unit test.
- Runtime proof: `od -c` of the formatted fixture lines.
- Doc sync: `src/docs/spec/tooling/05_fmt.md` "DOC blocks".
- Landing gate: `cargo test fmt`.
- Full tier: scheduled background run.

## Open Decisions

- Re-emit the preserved relative whitespace characters verbatim (keeping NBSPs) vs. as ASCII
  spaces — recommended ASCII spaces (consistent with bug-926's "EXAMPLE code is formatted
  like real source" decision and with "fmt never emits a tab"); the count must be in chars
  either way.

## Summary

A units fix (bytes → chars) in one helper so fmt and the renderer agree on an example's
shape; risk is nil beyond the one fixture's expected two-line shift.
