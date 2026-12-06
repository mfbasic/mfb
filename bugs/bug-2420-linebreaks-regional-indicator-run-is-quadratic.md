> **Cause (coordinator, phase 52).** `__strings_lbAt` (`strings/func_line_breaks.rs`) decides LB30a by counting RIs back from `k - 1` for every position. Fix: carry the RI-run parity through the verdict loop in `__strings_lineBreaks` and pass it to `__strings_lbAt`; every verdict unchanged (LineBreakTest conformance).

# bug-2420: `strings::lineBreaks` is quadratic in a run of regional indicators — LB30a walks the whole run back from every position

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Correctness (performance cliff)

Status: Open
Regression Test: tests/runtime/rt_strings_line_breaks_scaling.rs (a second case with a long run of regional indicators; proposed)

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

## Fix Design

Carry the parity of the current RI run through the verdict loop in `__strings_lineBreaks`
(the run length of RI units ending at `k - 1`, reset when a unit is not RI) instead of
recomputing it per position; `__strings_lbAt` would take it as an argument.
