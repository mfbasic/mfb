# bug-1554: `mfb spec tooling fmt` says "`OF` is itself a keyword", but `OF` is not in the lexer's keyword set — so `mfb fmt` leaves a lowercase `of` (`List of Integer`) as written while re-casing every other word of the type

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec drift; plus a formatter gap the drift hides)

Status: Open
Regression Test: `src/fmt/tests/mod.rs` unit test (new), e.g. `of_in_a_type_is_uppercased` — only if the owner decides fmt should case the contextual type words (Open Decisions)

Found by: bug hunt 2026-11-11 (c5)

`src/docs/spec/tooling/05_fmt.md` ("`Nothing` (type) vs `NOTHING` (value)") explains the
type-position test with: "(`OF` is itself a keyword but the test is on the lowercased word
text, because the previous-word tracker keys on text, not on keyword identity.)" That is
false: `OF` is not a keyword. `mfb spec language lexical-structure` lists the full keyword set
(AS CASE … WHILE WITH) without `OF`; `src/lexer/keywords.rs:lookup_keyword` has no `OF` arm
(52 `eq_ignore_ascii_case` arms, none for `"OF"`); and the formatter's own source comment says
the opposite of the spec: "`OF` is not a lexer keyword, so a plain keyword is not enough"
(`src/fmt.rs:scan_line`, `prev_word`). The spec contradicts the code it documents and the
language spec it cites.

The measured consequence is a formatter gap the sentence papers over: because `of` is not a
keyword, `mfb fmt` never re-cases it, so a type written `List of Integer` or `Map of Integer
TO Integer` is "formatted" with every other word uppercased and `of` left lowercase. In the
deformed-corpus run (`/tmp/bughunt/fmt2/resultsB.tsv`, 167 programs with all keyword-shaped
words lowercased) `of` was the single most common residual difference between
`fmt(deform(x))` and the canonical `x` — e.g. `MUT ints AS List of Integer = []` and `FUNC f
of (A, B)(…)`. The same holds for the other contextual type words `INCLUDES`, `STATE` and
`TO`'s partner in `MapEntry OF … TO …` (`TO` *is* a keyword and is cased; `OF` is not).

The correct behavior a fix produces: at minimum the spec sentence is corrected to "`OF` is a
contextual word, not a lexer keyword, which is why the test is on the lowercased word text".
Whether fmt should additionally uppercase `of`/`includes`/`state` when they appear in a type
position is an owner decision (below); the language convention is UPPERCASE for the words the
grammar spells in capitals.

References:

- `mfb spec tooling fmt` — the sentence quoted above (`src/docs/spec/tooling/05_fmt.md:103`).
- `mfb spec language lexical-structure` — "The full keyword set is: AS CASE CONTINUE DO ELSE
  ELSEIF FALSE FAIL EXIT FOR EACH FUNC IF IN IMPORT ISOLATED LET LAMBDA LOOP DIV MOD MATCH
  MUT NOTHING AND OR NOT NEXT XOR RETURN TESTING THEN TRUE END ENUM EXPORT PUBLIC PRIVATE
  PROPAGATE RECOVER RES STEP TO TYPE TRAP UNTIL UNION WHEN WHILE WITH."
- `src/lexer/keywords.rs:lookup_keyword`; `src/fmt.rs:scan_line` comment on `prev_word`.
- `mfb spec language grammar` `templateType` — `"OF"` as a terminal.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64.

```
printf 'IMPORT io\nfunc main() as Nothing\n  let xs as List of Integer = [1]\n  io::print(toString(len(xs)))\nend func\n' > /tmp/of.mfb
mfb fmt /tmp/of.mfb && cat /tmp/of.mfb
grep -c '"OF"' src/lexer/keywords.rs
mfb spec tooling fmt | grep -n 'OF is itself'
```

- Observed:

```
IMPORT io
FUNC main() AS Nothing
  LET xs AS List of Integer = [1]
  io::print(toString(len(xs)))
END FUNC
0
…(`OF` is itself a keyword but the test is on the lowercased word text, …)
```

  (`mfb build` of the result succeeds and prints `1`; the parser matches `of`
  case-insensitively.)
- Expected: the spec does not call `OF` a keyword; and — if the owner so decides — fmt emits
  `LET xs AS List OF Integer = [1]`.

## Root Cause

Spec text written from the fmt rule's point of view ("why is the test on text?") with the
wrong premise; `src/fmt.rs:scan_line` only re-cases words `lexer::lookup_keyword` recognizes,
and `OF`/`INCLUDES`/`STATE` are contextual identifiers in the lexer.

## Goal

- The fmt spec's `Nothing`/`NOTHING` paragraph states the true reason (contextual word).
- (Decision-dependent) `format_source("let xs as List of Integer = [1]\n", 2)` contains
  `List OF Integer`.

### Non-goals (must NOT change)

- The lexer's keyword set — `of`, `includes`, `state` must remain usable as identifiers
  (`LET of = 1` lexes today).
- Casing suppression after `.`/`::`.

## Blast Radius

- `src/docs/spec/tooling/05_fmt.md:103` — fixed here.
- `src/fmt.rs:scan_line` — only if the casing decision is "yes": uppercase `of` when the
  previous significant word is a type-ish word (`List`, `Set`, `Map`, `MapEntry`, `Thread`, an
  identifier followed by `(`…) — i.e. in the same type-position contexts the `Nothing` rule
  already tracks. `includes` after a `UNION … ` header; `state` after a type in a `RES`/param
  clause.

## Fix Design

Correct the sentence. For the optional casing change: extend `scan_line`'s `prev_word`
tracking with "the previous word was a type name or `)`" and uppercase `of` there; leave
`of` alone when it follows `.`/`::` or starts a statement (an identifier). Rejected: adding
`OF` to the lexer keyword set — it would break programs that use `of` as a name, which the
spec permits.

## Phases

### Phase 1 — spec fix

- [ ] Rewrite the parenthetical in `05_fmt.md`; render `mfb spec tooling fmt` to verify.

Acceptance: the topic no longer calls `OF` a keyword.
Commit: —

### Phase 2 — (optional) casing

- [ ] Unit test `of_in_a_type_is_uppercased`; `scan_line` rule; spec "Casing rules" bullet.

Acceptance: test passes; `mfb fmt --check` over `tests/**/src/*.mfb` copies changes no file
(all committed fixtures already write `OF`).
Commit: —

## Validation Plan

- Regression test(s): the unit test (Phase 2 only).
- Runtime proof: the repro's `cat` output.
- Doc sync: this *is* the doc fix.
- Landing gate: `cargo test fmt`; `cargo test --test spec_*` citation sweeps if the spec
  topic carries `[[path:symbol]]` anchors.
- Full tier: not needed for Phase 1.

## Open Decisions

- Should fmt uppercase contextual grammar words (`OF`, `INCLUDES`, `STATE`) in type
  positions? Recommended yes — the grammar spells them in capitals and every committed
  fixture writes them so; the risk is a false positive on an identifier literally named `of`
  immediately after a type name, which the grammar does not allow anyway.

## Summary

A one-sentence spec correction; the optional fmt casing rule is small but touches the
scanner's word-context tracking, which is where its only risk sits.
