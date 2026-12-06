> **Cause (coordinator, phase 52).** `__strings_lbAt` (`strings/func_line_breaks.rs`) decides LB30a by counting RIs back from `k - 1` for every position. Fix: carry the RI-run parity through the verdict loop in `__strings_lineBreaks` and pass it to `__strings_lbAt`; every verdict unchanged (LineBreakTest conformance).

# bug-2420: `strings::lineBreaks` is quadratic in a run of regional indicators — LB30a walks the whole run back from every position

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Correctness (performance cliff)

Status: Fixed (bug-staging-71)
Regression Test: `tests/runtime/rt_strings_line_breaks_scaling.rs::line_breaks_is_linear_in_a_regional_indicator_run` (10,000 vs 40,000 indicators; with the main compiler 158 ms vs 2.51 s, x15.9 for x4 the input; fixed: passes the x8 bound); verdicts pinned by `tests/runtime/rt_strings_line_breaks.rs` (all 16,672 LineBreakTest cases)

Found by: bug-1502 follow-up (measured after its fix)

`__strings_lbAt` (`src/codegen/builtins/strings/func_line_breaks.rs`) decides LB30a ("break
between two RIs only after an even number of them") by counting the regional-indicator
units back from `k - 1` to the start of the run, once per position `k`:

```
IF a = __STRINGS_LB_RI AND b = __STRINGS_LB_RI THEN
  MUT run AS Integer = 0
  MUT j AS Integer = k - 1
  WHILE j >= 0 AND __strings_lbClass(units, j) = __STRINGS_LB_RI
```

A run of `r` consecutive RI scalars therefore costs O(r²) for the verdicts inside it. bug-1502
fixed the table build (the list-parameter copy); every other shape measured at 20,000 / 40,000 /
80,000 scalars stays under 0.02 s (`a`+ideograph, spaces, marks, `SY` run, digits and commas,
`ZW SP*`), but:

| input | scalars | time |
| --- | --- | --- |
| `strings::repeat("\u{1F1E6}", n)` | 20,000 | 0.83 s |
| | 40,000 | 2.93 s |
| | 80,000 | 10.72 s |

(`/tmp/bs65a/lb`, `K=<n> W=ri ./build/lb.out`, macOS aarch64, loaded host; compare ratios.)
The output is correct (10,000 / 20,000 / 40,000 breaks); only the time is wrong.

## Goal

`lineBreaks` is linear in the scalar count for a run of regional indicators too, with every
verdict unchanged (the `LineBreakTest-16.0.0` conformance run and
`tests/rt-behavior/strings/line-breaks-edges-rt` stay identical).

## Fix (as landed)

`__strings_lineBreaks` carries `riRun`, the count of regional-indicator units ending at unit
`k - 1` (1 when unit 0 is one; after each verdict, +1 when unit `k` is a regional indicator,
else 0), and passes it to `__strings_lbAt(units, k, riRun)`, whose LB30a arm tests
`riRun MOD 2 = 1` instead of walking back. No verdict changes. The spec's line-break section
states the carried count.

Goldens expected to move (not regenerated here): the `.ir` golden of every fixture whose
program reaches `strings::lineBreaks`, because the injected `__strings_lineBreaks` /
`__strings_lbAt` bodies are part of the IR. Measured (`scripts/test-fast.sh`, step `tests`,
`build_replay` shards, on top of the seven bug-1501 moves): `rt-behavior/strings/
line-breaks-valid`, `rt-behavior/strings/line-breaks-edges-rt`,
`rt-behavior/control-flow/gated-builtin-in-every-position-rt`. `--artifact strings` reads 0
diffs.

## Fix Design

Carry the parity of the current RI run through the verdict loop in `__strings_lineBreaks`
(the run length of RI units ending at `k - 1`, reset when a unit is not RI) instead of
recomputing it per position; `__strings_lbAt` would take it as an argument.
