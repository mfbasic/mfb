# bug-1646: `astrings::removeAttribute` over part of a losing span changes the resolved attribute outside the range — the surviving flank gets a higher start and outranks the span that was winning

> **Cause (coordinator, phase 33).** Rule: `astrings::removeAttribute` over part of a span must not change which attribute wins outside the removed range (`mfb man astrings removeAttribute`); precedence is decided by `start` first, then `seq` (`__astrings_isWinner`).
> Place: `src/codegen/builtins/astrings/helper_split_span.rs:__astrings_splitSpan` builds the right flank as `AttrSpan[re + 1, s.endIndex, s.seq, ...]` ("flanks keep s's seq"), but its new higher `start` outranks any non-matching span whose start is at or before the removed range, because `func_remove_attribute.rs:__astrings_removeAttribute` splits only the matching spans (the ranged `clearAttributes` splits every covering span, so it is correct by accident).
> Fix: the doc's Option 1 (it keeps every documented result and fixes only the split case; read the doc's Phase 1-2: the failing fixture first, the audit of every `AttrSpan[...]` constructor, then the change in `helper_split_span.rs`). Option 2 changes the documented semantics and needs the owner: do not take it.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (silent wrong result)
Found by: bug hunt 2026-11-11 (h5)

Status: Fixed (bs52 agent A; Option 1)
Regression Test: tests/rt-behavior/astrings/remove-loser-flank-precedence-rt (golden `build.log` carries the program output)

Read-time resolution picks, per attribute member, the covering span with the **highest
start** (ties to the later insertion). `removeAttribute` and the ranged `clearAttributes`
split a straddling span into flanks that keep the span's `seq` but get a **new start**
(`re + 1`). A right flank therefore starts later than every span that began at or before
the removed range, so a span that was *losing* at every index becomes the *winner* over
its whole right flank the moment any sub-range of it is removed. Removing an attribute that
was not even visible at scalar 0 silently changes the font size of scalars 1..9.

The single correct behavior: `removeAttribute(a, s, e, attr)` changes the resolved
attributes only inside `[s, e]`; at every index outside the range `getAttributes` and
`toMarkdown` answer exactly as they did before the call. The man page promises as much —
"with attr removed over the inclusive range [start, endIndex]"; "the part before start
and/or the part after endIndex **survives**" — a flank that survives with a different
precedence has not survived.

References:

- `mfb man astrings removeAttribute` — "returns a new AttributedString with attr removed
  over the inclusive range [start, endIndex] ... A matching span that straddles the range is
  split: the part before start and/or the part after endIndex survives, and the overlap is
  dropped."
- `mfb man astrings addAttribute` / `getAttributes` — "Where spans of the same attribute
  member overlap, the one with the higher start wins; when their starts are equal, the one
  added later wins."
- `mfb spec stdlib astrings` §"Ranges and storage", §"Read-time resolution"
  (`src/docs/spec/stdlib/15_astrings.md`): the only precedence consequence the spec names is
  the opposite one, "removing a covering winner can reveal a lower-start loser".
- plan-89-B (attribute model and mutation; `planning/completed/plan-89-B-attribute-model-and-mutation.md`).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project
`/tmp/bughunt/text/b1646` (`mfb build -q . && ./build/b1646.out`):

```
IMPORT astrings
IMPORT io

FUNC main() AS Integer
  MUT a AS AttributedString = astrings::fromString("0123456789")
  a = astrings::addAttribute(a, 0, 9, astrings::fontSize(10))
  a = astrings::addAttribute(a, 0, 9, astrings::fontSize(20))
  io::print("before:  " & astrings::toMarkdown(a))
  io::print("rm@0:    " & astrings::toMarkdown(astrings::removeAttribute(a, 0, 0, astrings::fontSize(10))))
  io::print("rm@5:    " & astrings::toMarkdown(astrings::removeAttribute(a, 5, 5, astrings::fontSize(10))))
  io::print("rm@9:    " & astrings::toMarkdown(astrings::removeAttribute(a, 9, 9, astrings::fontSize(10))))
  io::print("clear@5: " & astrings::toMarkdown(astrings::clearAttributes(a, 5, 5)))
  RETURN 0
END FUNC
```

- Observed:
  ```
  before:  ::;20::0123456789
  rm@0:    ::;20::0::;10::123456789
  rm@5:    ::;20::012345::;10::6789
  rm@9:    ::;20::0123456789
  clear@5: ::;20::01234::;-::5::;20::6789
  ```
  `getAttributes` agrees with the rendering (probe `/tmp/bughunt/text/tb`, `sizeAt` per index):
  `removeA@5: 20 20 20 20 20 20 10 10 10 10`, `removeA@0: 20 10 10 10 10 10 10 10 10 10`.
- Expected: every `rm@` line equals `before:` — `::;20::0123456789`. Size 10 was not the
  resolved value anywhere before the call, and the call named a single scalar, so no scalar's
  resolved size may change. (`clear@5` is right: both spans split identically, so the two
  right flanks tie on start and the later-inserted size 20 still wins.)

Contrast cases that work today (same probe):

- `rm@9` — only a *left* flank survives; it keeps its original start, so the ranking is
  unchanged.
- Removing the **winner** (size 20) over `5..5` reveals size 10 at 5 and leaves 20 elsewhere —
  the documented "reveal" case (`tests/rt-behavior/astrings/mutate-split-rt`).
- The ranged `clearAttributes`, `strings::replace`, `left`/`right`/`mid`, `repeat` and `&`
  all re-cut or shift *every* span by the same edit, so the relative order of equal-start
  spans survives (`hs-*` and `replace5x` rows of the probe).

## Root Cause

`src/codegen/builtins/astrings/helper_split_span.rs:__astrings_splitSpan` builds the right
flank as `AttrSpan[re + 1, s.endIndex, s.seq, ...]` — the comment says "Flanks keep `s`'s
seq", but precedence is decided first by `start`
(`src/codegen/builtins/astrings/helper_is_winner.rs:__astrings_isWinner`: `t.start > s.start`
wins before `seq` is consulted). The flank's new `start` therefore outranks any span whose
start lies at or before the removed range, regardless of insertion order.
`func_remove_attribute.rs:__astrings_removeAttribute` only splits the spans that
structurally match `attr`, so the non-matching spans keep their old starts and the ranking
between the two groups changes. The ranged `clearAttributes`
(`func_clear_attributes.rs`) splits every covering span, so the ranking is preserved by
accident; that is why `clear@5` is correct.

## Goal

- After `removeAttribute(a, s, e, attr)`, for every index `i` outside `[s, e]`,
  `getAttributes(result, i)` equals `getAttributes(a, i)` (same members, same values, same
  order) and `toMarkdown` renders those scalars identically. Inside the range the matching
  spans are gone and the documented "reveal" still happens.

### Non-goals (must NOT change)

- The documented resolution rule for spans as the program *added* them (higher start wins,
  ties to later insertion) and the "removing a covering winner reveals a lower-start loser"
  behaviour pinned by `tests/rt-behavior/astrings/mutate-split-rt`.
- The never-merge-on-write storage model; the `AttrSpan` record layout read by
  `term::drawText`.
- Do not "fix" this by trimming losers on write — the spec forbids it and the reveal case
  depends on them.

## Blast Radius

- `helper_split_span.rs:__astrings_splitSpan` (called from `__astrings_removeAttribute`) —
  fixed by this bug.
- `func_clear_attributes.rs` ranged path — same helper, same new-start flanks, but every
  covering span is split so the ranking survives; latent, must keep working (covered by the
  `clear@5` contrast).
- `helper_remap_segment.rs` / `helper_window_spans.rs` / `helper_shift_spans.rs`
  (`strings::` Tier-B overloads, `&`) — move every span by the same edit; unaffected
  (`hs-*` rows above).

## Fix Design

Precedence must be a property of the span the program added, not of where its surviving
piece happens to start. Two shapes, pick one:

1. Keep the span's **original start** as the ranking key: give `AttrSpan` an `origin`
   (the start the program passed to `addAttribute`), copy it unchanged into both flanks in
   `__astrings_splitSpan`, and rank on `(origin, seq)` in `__astrings_isWinner`. Window and
   shift helpers must shift `origin` by the same delta they apply to `start` so a slice keeps
   relative order (they already shift every span uniformly, so relative order is preserved
   either way).
2. Rank on `seq` alone (insertion order), dropping start from the comparison. Simpler, but it
   changes the documented "higher start wins" rule for spans the program added with
   different starts — a man/spec change the owner has to approve. Rejected unless the owner
   wants the simpler model.

Option 1 keeps every documented result and fixes only the split case.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add `tests/rt-behavior/astrings/remove-loser-flank-precedence-rt` with the program
      above (plus the different-start rows below); its `build.log` carries the Expected
      block. Before the fix it printed `rm@0: ::;20::0::;10::123456789`,
      `rm@5: ::;20::012345::;10::6789` and the wrong `b*` rows listed under Audit.
- [x] Audit every `AttrSpan[...]` constructor in `src/codegen/builtins/astrings/` for the
      start/seq it assigns; record the verdicts here (Audit below).

Acceptance: the fixture fails with the Observed output; audit complete.
Commit: —

### Phase 2 — the fix

- [x] Implement Option 1 in `helper_split_span.rs`, `helper_is_winner.rs`, and the
      window/shift helpers; `readSpans`/`writeSpans` copy the list whole (no per-field
      native reader), so only the two field-identical `AttrSpan` declarations change
      (`astrings/mod.rs` and `validation.rs`).
- [x] Update `mfb man astrings removeAttribute` / `clearAttributes` / `getAttributes` and
      `mfb spec stdlib astrings` §"Ranges and storage", §"Read-time resolution".

Acceptance: the Phase 1 fixture passes; `mutate-split-rt`, `attribute-model-rt`,
`tier-b-*-rt` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/artifact-gate.sh <mfb> all` and `scripts/test-accept.sh`; confirm the only
      golden delta is the new fixture.

Acceptance: gates green.
Commit: —

## Audit (bs52 agent A): every `AttrSpan[...]` constructor

`grep -rn "AttrSpan\[" src/codegen/builtins/` lists ten, all in `astrings/`:

| Constructor | start it assigns | seq | Verdict before the fix |
|---|---|---|---|
| `helper_encode_attr.rs` (3 arms; `addAttribute`, and `removeAttribute`'s match target) | the caller's `start` | caller's | correct (a span as added) |
| `helper_split_span.rs` left flank | `s.start` | `s.seq` | correct (start unchanged) |
| `helper_split_span.rs` right flank | `re + 1` (new) | `s.seq` | **wrong**: outranks every span with start <= re (this bug; also the ranged `clearAttributes`, whose flanks tie at `re + 1` and then rank by seq) |
| `helper_window_spans.rs` (`left`/`right`/`mid`/`trim*`/`strip*`) | `max(s.start, w0) - w0` (clipped) | `s.seq` | **wrong** for a left-clipped span: every span clipped at `w0` ties at 0 and ranks by seq |
| `helper_remap_segment.rs` (`replace`) | `n0 + (max(s.start, o0) - o0)` (clipped) | `s.seq` | **wrong** the same way per kept segment |
| `helper_shift_spans.rs` (`padLeft`) | `s.start + delta` | `s.seq` | correct (uniform shift) |
| `helper_repeat.rs` | `s.start + offset` | `s.seq` | correct (uniform shift per copy; copies are disjoint) |
| `helper_concat.rs` (`&`) | `s.start + aLen` | `s.seq` | correct (uniform shift; operands disjoint) |

Measured with the pre-fix compiler (the bs52-agent-a tree at c0c323b78c) on the fixture's
different-start string `b` (size 30 over 3..9 added first, size 40 over 0..9 added second, so
30 wins over 3..9): `brm@5` (remove 40 at 5) printed `::;40::012::;30::345::;40::6789`,
`bclr@5` printed `::;40::012::;30::34::;-::5::;40::6789`, `strings::mid(b, 5, 5)` printed
`::;40::56789` and `strings::right(b, 4)` printed `::;40::6789`. The doc's `clear@5` row is right
only because its two spans share a start. Every wrong constructor gives a piece a start the
program never added, so the doc's Option 1 (rank on the start as added, carried by every
constructor) is the one fix for all three; it is what the doc's Fix Design already prescribes
for the window and shift helpers.

## Fix (bs52 agent A)

`AttrSpan` gains a last field `origin` (both field-identical declarations:
`codegen/builtins/astrings/mod.rs` and `codegen/engine/validation/validation.rs`).
`__astrings_encodeAttr` sets it to `start`; the split flanks keep `s.origin`; the window and
remap helpers move it by their shift unclipped (`s.origin - w0`, `n0 + (s.origin - o0)`);
shift, repeat and concat move it by their offset. `__astrings_isWinner` ranks on
`(origin, seq)`. For spans as the program added them origin equals start, so the documented
rule and the reveal case (`mutate-split-rt`) are unchanged. The REM comment lines keep their
line counts, so only the record's one new field line moves the companion's line numbers.

Runtime proof (outside a gate, each fixture built with the fixed `target/release/mfb` and its
program output diffed against its `build.log`): attribute-model-rt, color-payload-rt,
copy-drop-rt, fromstring-print-rt, mutate-split-rt, tier-a-queries-rt, tier-b-replace-rt,
tier-b-transforms-rt, tomarkdown-{empty-font,flags,fontsize}-rt,
func_term_drawText_attr_valid, strings-pad-to-width-rt, strings-repeat-empty-rt: output
identical. attribute-bounds-rt: one line differs (below).

## Goldens expected to move (the coordinator proves and regenerates)

test-fast (`CARGO_TARGET_DIR=/tmp/bs52-a-target bash scripts/test-fast.sh --test
rt_builtin_record_package_home --accept remove-loser-flank-precedence-rt`) is red ONLY on
`build_replay::replay_shard_*` (19 shards), whose failures name exactly the 21 `.ir` goldens
listed here ("differs from its golden") and nothing else; fmt, check, build, skips,
release-mfb and accept are ok.


- `.ir` of every fixture that embeds the `astrings` companion (`git grep -l AttrSpan -- tests`,
  21 files): the `AttrSpan` record gains `origin`, the helper bodies of
  `__astrings_encodeAttr`, `__astrings_splitSpan`, `__astrings_windowSpans`,
  `__astrings_remapSegment`, `__astrings_shiftSpans`, `__astrings_repeat`, `__astrings_concat`
  and `__astrings_isWinner` change, and every companion line after the `AttrSpan` TYPE moves by
  one: tests/rt-behavior/astrings/{attribute-model,color-payload,copy-drop,fromstring-print,
  mutate-split,tier-a-queries,tier-b-replace,tier-b-transforms,tomarkdown-empty-font,
  tomarkdown-flags,tomarkdown-fontsize}-rt, rt-behavior/collections/negative-index-rule-rt,
  rt-behavior/lexical/strings-display-width-rt, rt-behavior/regex/regex-surface-parity-rt,
  rt-behavior/regex/replace-empty-pattern-rt, rt-behavior/strings/strings-empty-needle-rt,
  rt-behavior/strings/strings-pad-to-width-rt, rt-behavior/strings/strings-repeat-empty-rt,
  rt-behavior/term/func_term_drawText_attr_valid, rt-behavior/trap/inline-trap-unproved-builtin-rt,
  rt-error/astrings/attribute-bounds-rt.
- `tests/rt-error/astrings/attribute-bounds-rt/golden/build.log`: `Location:
  builtins/astrings.mfb:187:10` becomes `:188:10` (the same raise, one line lower behind the new
  `origin` field line).
- No native-code golden: no `.ncode*`/`.nir*` golden exists for an astrings-importing fixture,
  and no byte-identity builtin imports astrings (`grep -rl "IMPORT astrings" tests/byte-identity`
  finds nothing).

## Validation Plan

- Regression test(s): the fixture above.
- Runtime proof: `/tmp/bughunt/text/b1646` prints five identical-prefix lines for `rm@*`.
- Doc sync: man `removeAttribute`/`clearAttributes`, spec `15_astrings.md`.
- Landing gate: artifact gate + acceptance harness for `tests/rt-behavior/astrings/**`.

## Open Decisions

- Option 1 (origin-start ranking) vs Option 2 (pure insertion order) — recommend Option 1.

## Summary

Splitting a span gives its right flank a new, later `start`, and `start` is the primary
ranking key, so removing a losing attribute over any sub-range promotes the rest of that
span to winner. Rank on the span's original start (or on insertion order) so a split never
changes what is resolved outside the removed range.
