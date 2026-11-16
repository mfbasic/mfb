# bug-1600: `datetime::parse` `h`/`hh` accepts hour 0 and 13..23 on the 12-hour clock, so `"13 PM"`, `"13 AM"` and `"0 PM"` parse silently to 13:00, 13:00 and 12:00

> **Cause (coordinator, phase 32).** Rule: on the 12-hour clock (`h`/`hh` with AM/PM) the hour is 1..12; anything else is `ErrInvalidFormat` (`77050003`) "datetime: hour out of range" (the doc's Goal).
> Place: `src/codegen/builtins/datetime/helper_parse_fields.rs:__datetime_parseFields` (the `h` arm reads the number into `hour` and sets `is12` with no range check) and `helper_build_from_fields.rs:__datetime_buildFromFields` (folds AM/PM, then `__datetime_checkFields` bounds `0..23`, shared with `parseIso`/constructors and having no 12-hour rule).
> Fix: refuse `hour < 1 OR hour > 12` when `is12` is set, BEFORE the fold, in `__datetime_buildFromFields` (or the `h` arm: one place); `12 AM` -> 0, `12 PM` -> 12, `1..11 PM` -> 13..23, `1..11 AM` unchanged. Do not touch `__datetime_checkFields`.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (malformed text laundered into a valid value, no error)

Status: Fixed (bug-staging-51, agent B)
Regression Test: tests/rt-behavior/datetime/datetime-parse-12-hour-range-rt — `h a` / `hh a` / bare `h` with hour 0, 1, 5, 7, 11, 12, 13, 23, the doc's `q5`, a `q6` contrast (`01:05 PM`), and `H` 0/23; each out-of-range text raises `ErrInvalidFormat`, `12 AM` → 00, `12 PM` → 12
Found by: bug hunt 2026-11-11 (F)

`datetime::parse` documents `h`/`hh` as "hour on a 12-hour clock" (`mfb man datetime
parse`) and `format` as "hour on a 12-hour clock (1-12)" (`mfb man datetime format`). The
parser reads the `h` field as any 1–2 digit number, never bounds it to `1..12`, and the
only bound applied afterwards is the 24-hour one on the *folded* value. So an hour that
cannot occur on a 12-hour clock (`0`, `13`..`23`) is accepted: with `PM` and `hour < 12`
the fold adds 12, otherwise the digits are stored as-is. `"13 AM"` and `"13 PM"` both
become 13:00, `"0 PM"` becomes 12:00, `"23 AM"` becomes 23:00, and bare `"23"` under
pattern `"h"` becomes 23:00 — the text is malformed and the result is silently a plausible
time. This is the same hazard class bug-519 closed for the other fields ("a reader of
untrusted text" must not normalize), reached through the one field bug-519's bound does
not see because it bounds the folded 24-hour value rather than the 12-hour digits.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT datetime

FUNC pp(text AS String, pat AS String) AS String
  LET dt AS datetime::DateTime = datetime::parse(text, pat)
  RETURN "OK " & datetime::toIso(dt)
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC main AS Integer
  io::print("h1: " & pp("13 PM", "h a"))
  io::print("h2: " & pp("13 AM", "h a"))
  io::print("h3: " & pp("0 AM", "h a"))
  io::print("h4: " & pp("0 PM", "h a"))
  io::print("h5: " & pp("12 PM", "h a"))
  io::print("h6: " & pp("12 AM", "h a"))
  io::print("h7: " & pp("23 AM", "h a"))
  io::print("h10: " & pp("23", "h"))
  io::print("q5: " & pp("29/02/2024 13:05 PM", "dd/MM/yyyy hh:mm a"))
  RETURN 0
END FUNC
```

- Observed:
  ```
  h1: OK 1970-01-01T13:00:00.000Z
  h2: OK 1970-01-01T13:00:00.000Z
  h3: OK 1970-01-01T00:00:00.000Z
  h4: OK 1970-01-01T12:00:00.000Z
  h5: OK 1970-01-01T12:00:00.000Z
  h6: OK 1970-01-01T00:00:00.000Z
  h7: OK 1970-01-01T23:00:00.000Z
  h10: OK 1970-01-01T23:00:00.000Z
  q5: OK 2024-02-29T13:05:00.000Z
  ```
- Expected: `h5` and `h6` as observed (12 PM is noon, 12 AM is midnight). Every other
  line is `ERR 77050003 datetime: hour out of range` (`ErrInvalidFormat`, the code
  `mfb man datetime parse` assigns to "An out-of-range component"): `0`, `13`..`23` are
  not hours of a 12-hour clock, whatever the AM/PM marker says. Python's
  `datetime.strptime("13 PM", "%I %p")` and Java's `DateTimeFormatter.ofPattern("h a")`
  both refuse the same texts.

Contrast (works today): `H`/`HH` bounds `0..23` and refuses `"24"`
(`__datetime_checkFields`); `"13 AM"` under `"H a"` is a literal mismatch because `a`
without `h` is not folded. `"2026-13-45 25:70:99"` is refused since bug-519.

## Root Cause

`src/codegen/builtins/datetime/helper_parse_fields.rs:__datetime_parseFields` — the `h`
arm reads `__datetime_readNum(value, vi, 2)` into `hour` and sets `is12 = TRUE`, with no
range check. `src/codegen/builtins/datetime/helper_build_from_fields.rs:__datetime_buildFromFields`
then folds: `IF f.isPM AND hour < 12 THEN hour = hour + 12 ELSEIF f.hadPM AND NOT f.isPM AND hour = 12 THEN hour = 0`,
and calls `__datetime_checkFields` on the folded hour, whose bound is `0..23`. An
unfolded 13..23 (AM, or PM with `hour >= 12`) and an unfolded 0 (AM, or PM with hour 0 →
12 via the `< 12` branch) all pass that bound. `src/codegen/builtins/datetime/helper_check_fields.rs:__datetime_checkFields`
has no 12-hour rule because it is shared with `parseIso` and the constructors, which
never see a 12-hour field.

## Goal

- `__datetime_buildFromFields` (or the `h` arm) refuses `hour < 1 OR hour > 12` when
  `f.is12` is set, with `ErrInvalidFormat` (`77050003`) and the existing
  `"datetime: hour out of range"` message, before the fold.
- `12 AM` → 0, `12 PM` → 12, `1..11 PM` → 13..23, `1..11 AM` unchanged — all as today.
- `mfb man datetime parse` gains the sentence that `h`/`hh` digits must be `1..12`
  (the Hard Completion Gate: the `parse` page and `mfb spec stdlib datetime` §"Decoded
  fields are range-checked" both describe the bound).

### Non-goals (must NOT change)

- `H`/`HH` semantics, the `a` marker rules, `format`'s `h` rendering (`__datetime_hour12`).
- Do not widen `__datetime_checkFields`'s 24-hour bound: `parseIso`, `date`/`time` and the
  arithmetic helpers share it.
- Do not make `h` without `a` an error (the man page says the two "combine"; `h` alone
  is today a 1..12 reading with no fold and should stay so, just bounded).

## Blast Radius

- `helper_parse_fields.rs:__datetime_parseFields` `h` arm — fixed by this bug.
- `helper_build_from_fields.rs:__datetime_buildFromFields` — the fold; fixed by this bug.
- `func_parse_iso.rs:__datetime_parseIso` — unaffected, 24-hour only.
- `helper_format_token.rs:__datetime_formatToken` `h` — unaffected, renders `hour12` of a
  stored 0..23 hour.

## Fix Design

Add the `is12` bound in `__datetime_buildFromFields` before the fold: `IF f.is12 AND (hour < 1 OR hour > 12) THEN FAIL error(77050003, "datetime: hour out of range")`.
One site, next to the fold it protects, and the check reads the raw digits so
`"0 PM"` cannot slip through the `< 12` branch. Rejected: bounding inside the `h` arm of
`parseFields` — equivalent, but the fold and its precondition then live in two files.

## Validation Plan

- Regression test: the proposed rt-behavior fixture above, golden-pinned.
- Runtime proof: the reproduction prints `ERR 77050003` for h1–h4, h7, h10, q5 and `OK`
  for h5, h6.
- Doc sync: `mfb man datetime parse` (`src/codegen/builtins/datetime/func_parse.rs`
  prose) and `src/docs/spec/stdlib/02_datetime.md` §"Decoded fields are range-checked".
- Landing gate: `scripts/test-accept.sh` datetime scope plus `cargo test` for the
  datetime registry unit tests.

## Resolution (bug-staging-51)

- **Measured RED** (worktree compiler before the fix, fixture above): every line `OK`,
  including `13 PM`/`13 AM` → 13:00, `0 PM` → 12:00, `23 AM` → 23:00, `"23"` under `h` →
  23:00 and `q5` → 13:05.
- **Fix (one place):** `helper_build_from_fields.rs:__datetime_buildFromFields` —
  `IF hour < 1 OR hour > 12 THEN FAIL error(77050003, "datetime: hour out of range")` as the
  first statement inside `IF f.is12`, on the raw digits, before the AM/PM fold.
  `__datetime_checkFields` is untouched.
- **GREEN:** `13 PM`, `13 AM`, `0 AM`, `0 PM`, `23 AM`, `hh 00`, `hh 13`, `h 23`, `h 0`, `q5` →
  `ERR 77050003 datetime: hour out of range`; `12 PM` → 12:00, `12 AM` → 00:00, `1 AM` →
  01:00, `1 PM` → 13:00, `11 PM` → 23:00, `07 AM` → 07:00, bare `12` → 12:00, bare `5` → 05:00,
  `q6` → 13:05, `H 23`/`H 0` unchanged.
- **Docs:** `mfb man datetime parse` (the `h`/`hh` token line and the range paragraph) and
  `mfb spec stdlib datetime` §"Decoded fields are range-checked".
- **Goldens expected to move** (all from the helper's three new lines and the +3 renumbering of
  every later line of the injected `builtins/datetime.mfb` source; localized on
  `rt-behavior/general/toInt_enum`: the diff is the new `if`/`fail` and the shifted `line`
  numbers only):
  - `.ir` of the 31 fixtures test-fast's `build_replay` shards report, each of which embeds
    `datetime_buildFromFields` (`grep -l datetime_buildFromFields tests/<fixture>/golden/*.ir`
    holds for all 31): `rt-behavior/arithmetic/carry-chain-levels`; `rt-behavior/datetime/`
    `bug349_instant_duration_named_args`, `bug94_fixedoffset_named_args`,
    `datetime-arith-errors-rt`, `datetime-civil-valid`, `datetime-clock-offset`,
    `datetime-format-valid`, `datetime-instant-valid`, `datetime-invalid`,
    `datetime-iso-nanos-rt`, `datetime-local-offset-with-setenv-churn-rt`,
    `datetime-offset-seconds-rt`, `datetime-parse-range-rt`, `datetime-parse-strict-rt`,
    `datetime-parse-trap-rt`, `datetime-parse-valid`, `datetime-tz-new-york-rt`,
    `datetime-withzone-instant-rt`, `func_datetime_localOffset_valid`; `rt-behavior/general/`
    `stdlib-error-code-contracts-rt`, `toInt_enum`, `toString_enum`;
    `rt-behavior/http/http-tcp-transport-rt`; `rt-behavior/os/os-sleep-main-rt`,
    `os-sleep-worker-rt`; `rt-behavior/tcp/bug185_accept_timeout`, `func_tcp_accept_valid`,
    `func_tcp_stream_valid`, `tcp-bounded-accept-blocking-rt`;
    `rt-behavior/tls/tls-poll-idle-after-handshake-rt`; `syntax/packages/audit-capabilities`.
  - `tests/byte-identity/datetime/datetime_codegen_cover_rt`: `.ir` and the five `.ncode`
    sha256 sums (macos-aarch64, linux-aarch64, linux-x86_64, linux-riscv64, windows-x86_64),
    `scripts/artifact-gate.sh <mfb> datetime`: 6 diffs of 7 goldens.
  - Not measured: native dumps (`.nir`/`.nplan`/`.ncode`/`.mir`) of other fixtures that link
    the helper (guess: any that exist move with it).

## Summary

A one-line bound missing from the 12-hour fold; the risk is only in choosing where it
lives (before the fold, on the raw digits). Nothing about the 24-hour readers changes.
