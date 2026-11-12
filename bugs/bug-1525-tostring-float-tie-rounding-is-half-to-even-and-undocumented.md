# bug-1525: `toString(Float)` rounds an exact tie half-to-even (`toString(0.125, 2)` is `0.12`, `toString(2.5, 0)` is `2`) while Fixed and Money ties go half away from zero, and no page says which rule Float follows

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Other (spec/man drift — contract gap)

Status: Open
Regression Test: (proposed) tests/rt-behavior/conversions/tostring-float-ties-rt — `toString(0.125, 2)`, `toString(0.375, 2)`, `toString(2.5, 0)`, `toString(3.5, 0)`, `toString(-2.5, 0)`, `toString(1e15 + 0.3, 1)` (exact binary `.25`), constant and run-time, beside the Fixed/Money twins
Found by: bug hunt 2026-11-11 (B)

`toString` on a `Float` whose value is an exact binary tie at the requested precision rounds
half-to-even: `toString(0.125, 2)` is `0.12`, `toString(0.375, 2)` is `0.38`, `toString(2.5, 0)`
is `2`, `toString(3.5, 0)` is `4`, `toString(-2.5, 0)` is `-2`, and `toString(1e15 + 0.3, 1)`
(exact value `1000000000000000.25`) is `1000000000000000.2`. The same ties in `Fixed` and
`Money` round half away from zero — `toString(0.125F, 2)` is `0.13`, `toString(2.5F, 0)` is `3`,
`toString(1.125m, 2)` is `1.13` — and both of those pages say so. The `toString` man page and
`mfb spec language builtin-functions` state the Fixed rule and the Money rule, but say nothing
about the Float rule, leaving a reader who knows the Fixed sentence to infer the wrong
answer for Float. The constant fold and the run-time formatter agree with each other (both
half-to-even), so this is a documentation contract gap, not a fold mismatch.

**The single correct behavior a fix produces:** the `toString` man page and the spec state
the Float tie rule explicitly (half-to-even on the exact binary value, as measured), and say
in one place that it differs from Fixed/Money; or, if the owner decides Float should match,
the formatter changes and this doc becomes the behavioral bug.

References:

- `mfb man general toString` — "A Fixed renders the value it really holds, rounded half away
  from zero"; nothing for Float beyond "two decimal places by default".
- `mfb spec language builtin-functions` — the `toString` Fixed paragraph; no Float paragraph.
- `mfb man money` — "`toString` presentation rounding is a fixed half-away-from-zero rule".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
FUNC fl(x AS Float) AS Float
  RETURN x
END FUNC
FUNC main() AS Nothing
  io::print(toString(fl(0.125), 2) & " " & toString(fl(0.375), 2) & " " & toString(fl(2.5), 0) & " " & toString(fl(3.5), 0) & " " & toString(fl(-2.5), 0))
  io::print(toString(0.125, 2) & " " & toString(2.5, 0) & " " & toString(fl(1e15) + fl(0.3), 1))
  io::print(toString(0.125F, 2) & " " & toString(2.5F, 0) & " " & toString(1.125m, 2))
END FUNC
```

- Observed:
  ```
  0.12 0.38 2 4 -2
  0.12 2 1000000000000000.2
  0.13 3 1.13
  ```
- Expected: the same output, **with** a sentence in `mfb man general toString` and the spec
  that predicts line 1 and 2 (half-to-even for Float) next to the sentence that predicts
  line 3. Today the only documented rule predicts `0.13 0.38 3 4 -3`.

## Root Cause

The Float formatter (`src/codegen/string/repr/builder_strings/numeric_text.rs:emit_float_to_string_value`
at run time, `src/numeric.rs:default_to_string_text` for the constant fold) rounds the exact
binary value with ties to even (measured; the tie handling inside those two functions was
not read line by line) — the conventional IEEE `printf`-style behavior — and the man/spec prose for
`toString` documented only the Fixed and Money rules when they were added (bug-358, plan-28-B).

## Goal

- One sentence in the man page and one in the spec stating the Float tie rule, with
  `0.125`/`0.125F` as the contrasting example.

### Non-goals (must NOT change)

- The formatter, unless the owner chooses the alternative resolution.
- Fixed and Money rendering.

## Blast Radius

- `src/codegen/builtins/general/func_to_string.rs` DESC — man text, fixed by this bug.
- `src/docs/spec/language/18_builtin-functions.md` `toString` paragraph — fixed by this bug.
- `json::stringify` documents half-to-even already (`mfb spec stdlib json`) — unaffected,
  and a useful cross-reference.

## Fix Design

Documentation-only: add the Float sentence to both surfaces, keep the Fixed sentence, and
cite the measured examples. If the owner instead wants Float to match Fixed/Money, that is a
formatter change with golden fallout across every Float-printing fixture — record that
decision here before touching code.

## Phases

### Phase 1 — failing test

- [ ] rt-behavior fixture pinning the measured Float tie outputs (so a later formatter change
      is a deliberate golden move).

Commit: —

### Phase 2 — the doc fix

- [ ] Man DESC + spec paragraph; render `mfb man general toString` to verify.

Commit: —

### Phase 3 — validation

- [ ] `cargo test --test man_content` (or the project's man/spec gates); artifact gate for
      `tests/rt-behavior/conversions`.

Commit: —

## Validation Plan

- Regression test(s): the fixture.
- Doc sync: this bug *is* the doc sync.
- Landing gate: man/spec gates.

## Open Decisions

- Document half-to-even (recommended; matches `json::stringify` and IEEE practice) vs. change
  Float to half-away (large golden fallout).

## Summary

Zero code risk under the recommended resolution; the value is that the three numeric types'
presentation rules are stated side by side.
