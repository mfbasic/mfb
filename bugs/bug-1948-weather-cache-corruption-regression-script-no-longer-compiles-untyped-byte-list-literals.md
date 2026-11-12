# bug-1948: `examples/weather/tests/cache_corruption_test.sh` (the bug-711 regression test) no longer compiles — its driver writes `List OF Byte` literals without the `b` suffix

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Test rot (a committed regression test is red at HEAD, so the bug it guards is unguarded)

Status: Open
Regression Test: the script itself — `sh examples/weather/tests/cache_corruption_test.sh <mfb>` must exit 0; add it to the full-tier script list (`scripts/README.md`) or to `tests/examples_*` so it cannot rot unnoticed again

Found by: bug hunt 2026-11-11 (d8)

`examples/weather/tests/cache_corruption_test.sh` is the committed regression test for
bug-711 ("wind trusts an undecodable cached GRIB"; three sub-cases: corrupt, valid,
zero-length). It assembles a headless driver project from `fetch.mfb`/`grib.mfb` plus a
heredoc `main.mfb`, builds it and runs it. At HEAD the driver fails to compile:

```
.../src/main.mfb:49 error[2-203-0051 TYPE_LIST_ELEMENT_MISMATCH]: list element type does not match the expected element type
               List element has type Integer, expected Byte. A Byte literal carries the `b` suffix: write `0b`.
```

The heredoc has `MUT corruptBytes AS List OF Byte = [71, 82, 73, 66]` (script line 114) and
`LET zeroBytes AS List OF Byte = [71, 82, 73, 66, 0, 0, 0, 2, ...]` (line 134). Since
`42d8767918 2026-11-08 bug-978 + bug-839: a Byte literal is written 3b; no untyped literal
becomes a Byte` an untyped integer literal is no longer coerced to `Byte`, so the compiler
is right and the test is stale. The script was last touched 2026-10-24 (`8263802717`),
before that language change, and no gate runs it (`grep -rn cache_corruption_test scripts/
tests/ .ai/` finds nothing), which is why the rot went unnoticed. The script prints its
own compile error and exits 1, so anyone running the documented bug-711 check today sees
a red that is not bug-711 regressing.

**Correct behavior:** the script's driver compiles under the current language (`[71b,
82b, 73b, 66b]`, `[71b, 82b, 73b, 66b, 0b, 0b, 0b, 2b, 0b, ...]`), the three sub-cases
run, and the script exits 0 — and it is wired into a gate so the next language change
that breaks it is seen.

References:

- `./mfb spec language lexical` / `./mfb man` on Byte literals (bug-978/bug-839): "a Byte
  literal is written 3b; no untyped literal becomes a Byte" — the compiler's diagnostic is
  the intended contract; the script is what is wrong.
- bugs/completed/bug-711-wind-trusts-an-undecodable-cached-grib.md — the test this script
  is the regression guard for.
- examples/weather/tests/cache_corruption_test.sh header comment (what the three
  sub-cases prove).

## Failing Reproduction

mfb at HEAD 57f6705b0e (`/tmp/bughunt-target/release/mfb`), macOS aarch64, on a copy of
the example (`rsync -a --exclude build examples/weather/ /tmp/bughunt/examples/src_copy/weather/`):

```
cd /tmp/bughunt/examples/src_copy/weather
sh tests/cache_corruption_test.sh /tmp/bughunt-target/release/mfb; echo rc=$?
```

- Observed (tail):
  ```
    47 |   LET zeroCycle AS Cycle = Cycle[day := "19990101", hour := "12", caption := "bug711-zero-length", seconds := 43200]
    48 |   LET zeroPath AS String = cachePath(zeroCycle, 0)
    49 |   LET zeroBytes AS List OF Byte = [71, 82, 73, 66, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
       | ^
  /var/folders/.../T/tmp.QkIlL8K3pC/src/main.mfb:49 error[2-203-0051 TYPE_LIST_ELEMENT_MISMATCH]: list element type does not match the expected element type
                 List element has type Integer, expected Byte. A Byte literal carries the `b` suffix: write `0b`.
  rc=1
  ```
  (driver line 49 is script line 134, `zeroBytes`; the `corruptBytes` literal at script
  line 114 has the same shape and will fail the same way once line 134 is fixed.)
- Expected: the script's own success output (`PASS` per sub-case, or its silent exit 0)
  and `rc=0`.

Contrast: `packages/libsnd/src/lib.mfb:778` and siblings were updated to the `b` form
(`[0b, 0b, 100b, 0b, 200b, 0b]`) and compile; the example tree's other `.mfb` sources
contain no untyped Byte list literal (`grep -rn 'List OF Byte' examples/*/src/*.mfb | grep
'\[[0-9]'` is empty) — only this shell heredoc was missed because it is not a `.mfb` file.

## Root Cause

The bug-978/bug-839 change (`42d8767918`) swept `.mfb` sources and fixtures but not the
MFBASIC program embedded in a shell heredoc in
`examples/weather/tests/cache_corruption_test.sh` (lines 114 and 134). No gate runs the
script.

## Goal

- The script exits 0 at HEAD and is run by a gate.

### Non-goals (must NOT change)

- The compiler's Byte-literal rule and its diagnostic.
- The three sub-cases' assertions (do not weaken the zero-length check).

## Blast Radius

- `examples/weather/tests/cache_corruption_test.sh` lines 114, 134 — fixed by this bug.
- Other MFBASIC-in-heredoc test scripts: `grep -rln 'List OF Byte' --include=*.sh .`
  during the fix; none other found in examples/ by this hunt.

## Fix Design

Add the `b` suffix to the two literals; add the script to the full-tier list (or a
`tests/examples_weather_cache.rs` wrapper gated on `cc`/network-free) so it is executed.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Run the script at HEAD; record the red above.

Acceptance: red for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Fix the two literals; wire the script into a gate and `scripts/README.md` if it
      gains a wrapper.

Acceptance: script exits 0; the three PASS lines print.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Landing tier.

Acceptance: green.
Commit: —

## Validation Plan

- Regression test(s): the script, now gated.
- Runtime proof: `sh examples/weather/tests/cache_corruption_test.sh <mfb>` exits 0.
- Doc sync: none expected.
- Landing gate: the gate the script is added to.
- Full tier: scheduled background run.

## Summary

Pure test rot from a language change; the fix is two literals plus a gate so the bug-711
guard is actually a guard.
