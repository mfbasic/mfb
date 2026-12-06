> **Cause (coordinator, phase 52).** The emitted NFC canonical-ordering stage is an adjacent-swap sort with index decrement, so a run of alternating-class marks costs 1+2+..+n. Fix: a sort that is O(n log n) per run of non-starters (stable, keyed on the class), spec step 3 updated; composition, blocking (bug-795) and the ASCII fast path unchanged.

# bug-1648: `strings::normalizeNfc` canonical ordering is a bubble sort — quadratic in the length of one combining-mark run (32k marks: 0.43 s, 4× per doubling)

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (performance cliff; hang on adversarial input)
Found by: bug hunt 2026-11-11 (h5)

Status: Fixed (bug-staging-71)
Regression Test: `tests/runtime/rt_strings_nfc_long_mark_run.rs` (normalizes `"a"` + N alternating U+0315/U+0300 at N = 16k and 64k, asserts the 4x input step costs at most 8x; with the main compiler: n=16000 518 ms, n=64000 7.16 s, x13.8); `tests/runtime/rt_strings_nfc_conformance.rs` (every case of the vendored NormalizationTest-16.0.0, 19,965, through the runtime path)

The runtime NFC routine reorders combining marks with the bubble sort
`mfb spec unicode tables-and-algorithms` §"Runtime algorithm: NFD and NFC normalization"
step 3 describes ("swaps adjacent scalars when the later one has a non-zero
combining_class strictly lower than the earlier one ... decrementing the index after a
swap"). On a run of marks whose classes alternate high/low the sort performs Θ(n²) swaps,
so a String that is one long combining sequence — Zalgo-style text, a fuzzed input, a
pasted file of marks — takes time quadratic in its length: 32k scalars already cost 0.43 s
and 1M scalars would run for minutes. Every other `strings::` member measured on long
input is linear (bug-1505 lists them).

The single correct behavior: `normalizeNfc` runs in time linear in the input length (times
a small factor for the per-run sort — canonical ordering of a run of length k needs
O(k log k), or O(k) with a counting pass over the 256 classes), so no input can hang it.

References:

- `mfb spec unicode tables-and-algorithms` §"Runtime algorithm: NFD and NFC normalization",
  step 3 "Canonical ordering" (the bubble sort is specified there; the spec must change
  with the fix).
- UAX #15 §3.11 Canonical Ordering Algorithm (a stable sort by ccc within each run).
- bug-1505 (the other `strings::`/`astrings::` quadratic members).

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb`), macOS aarch64. Project
`/tmp/bughunt/text/nb` (`n.txt` holds N; `mfb build -q . && ./build/nb.out`):

```
IMPORT io
IMPORT fs
IMPORT strings
IMPORT encoding
IMPORT collections

FUNC main() AS Integer
  LET n AS Integer = toInteger(strings::trim(fs::readText("n.txt")))
  MUT cps AS List OF Integer = [97]
  MUT i AS Integer = 0
  WHILE i < n
    cps = collections::append(cps, 789)   ' U+0315 COMBINING COMMA ABOVE RIGHT, ccc 232
    cps = collections::append(cps, 768)   ' U+0300 COMBINING GRAVE ACCENT, ccc 230
    i = i + 1
  END WHILE
  LET s AS String = encoding::utf32Decode(cps)
  LET r AS String = strings::normalizeNfc(s)
  io::print("in=" & toString(len(s)) & " out=" & toString(len(r)))
  RETURN 0
END FUNC
```

- Observed (`/usr/bin/time -p`, `user` seconds; host shared with other agents):

  | N (pairs) | scalars | user s |
  | --- | --- | --- |
  | 2000 | 4001 | 0.00 |
  | 4000 | 8001 | 0.02 |
  | 8000 | 16001 | 0.10 |
  | 16000 | 32001 | 0.43 |

  Each doubling costs ~4×: quadratic. The result is right (`out = in − 1`, the `a` + U+0300
  pair composes to `à`).
- Expected: ~2× per doubling.

Contrast: the same string run through the NormalizationTest conformance harness
(`/tmp/bughunt/text/nfc`, 19,965 cases) is correct in every case, so this is time only.

## Root Cause

The emitted canonical-ordering stage (the `emit_*` NFC lowering in
`src/codegen/string/unicode/` — grep "canonical ordering" / the stage-3 bubble sort the spec
names) is an adjacent-swap sort with index decrement. With classes alternating 232/230 the
first low mark walks back past every high mark before it, so swaps are 1 + 2 + … + n.
The compile-time fold (`unicode-normalization`) sorts each run with a stable sort and is
not affected, but the fold only applies to literal arguments.

## Goal

- `normalizeNfc` of a 1M-scalar alternating-mark run finishes in well under a second; the
  conformance harness still passes every case.

### Non-goals (must NOT change)

- Composition and blocking semantics (bug-795), the all-ASCII fast path, the
  self-assignment scratch path, the table layouts.

## Blast Radius

- NFC canonical ordering stage — fixed by this bug.
- `strings::caseFold`/`upper`/`lower` — no reordering; unaffected.

## Fix Design

Within one run of non-starters (bounded by starters, found in the same pass), replace the
bubble sort with an insertion sort keyed on ccc **only when the run is short** (≤ 8, the
realistic case) and a counting/stable sort over the 256 class values for longer runs; or
simply a stable merge sort over the run. Update the spec's step 3 to describe the chosen
algorithm.

## Fix (as landed)

`src/codegen/builtins/strings/gen_nfc_order.rs:emit_canonical_ordering` replaces the
adjacent-swap loop in `lower_out`. One pass rewrites each non-starter as the sort key
`(class << 56) | (index << 21) | scalar` and, when a starter or the end of the buffer closes a
run of two or more marks, heap-sorts the run in place by unsigned key (the index makes every key
distinct, so the sort is stable by class) and masks the run back to its scalars. A run of one
mark, and every starter, are not sorted. Composition, blocking (bug-795), the ASCII fast path
and the self-assignment scratch path are untouched; the stage's inputs and outputs are the same
temp buffer of scalars. `tests/runtime/rt_strings_nfc_conformance.rs` is new: the repository had
no NormalizationTest harness (the one the bug cites lived in a scratch directory), so the file
is vendored under `third_party/unicode/` and every case runs through the runtime algorithm
(0 failures before and after).

No existing golden moves: `scripts/test-fast.sh --artifact strings` reads 0 diffs over the 7
goldens of `byte-identity/strings` (its `normalizeNfc` argument folds at compile time), and the
`build_replay` shards of the same run fail only the seven `.ir` goldens bug-1501 moves. A native
golden of a program that reaches a RUN-TIME `strings::normalizeNfc` would move; none is in the
tree (`grep -rl normalizeNfc tests` lists only fixtures with `.ast`/`.ir`/`.run` goldens and the
acceptance app).

## Phases

### Phase 1 — failing test

- [ ] Add the timing test above (16k vs 64k, assert ≤ ~5× growth); confirm it fails.

Commit: —

### Phase 2 — the fix

- [ ] Replace the sort in the emitted stage; update `mfb spec unicode tables-and-algorithms`.

Commit: —

## Validation Plan

- Regression test: the timing test; `tests/rt-behavior/strings/nfc-blocked-composition-rt`
  and the NormalizationTest harness (`/tmp/bughunt/text/nfc`) unchanged.
- Doc sync: the spec step-3 text.

## Summary

Canonical ordering is a bubble sort, so a long run of alternating-class marks makes
`normalizeNfc` quadratic. Sort each run with a stable O(k log k) or counting sort.
