> **Cause (coordinator, phase 52).** `datetime/func_add_days.rs` and `func_add_months.rs` take a fixed-offset fast path that builds the result from civil fields alone, so the documented `ErrOverflow` for a second count outside the `Integer` range is skipped and surfaces later. Fix: the checked second-count arithmetic `civil` would do, once, in both fast paths; in-range results byte-identical. Same arithmetic family as bug-1602: land them with one overflow-free form.

# bug-1601: `datetime::addDays`/`addMonths` on a UTC or fixed-offset value return a `DateTime` whose second count is outside the `Integer` range instead of raising `ErrOverflow` as documented; the overflow surfaces later from `resolve`

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (man/spec drift: the documented error is deferred to a later, unrelated call)

Status: Fixed (bug-staging-71, fix agent B). ONE shared fix with bug-1601/bug-1602 (the same checked second-count arithmetic): `__datetime_mulAdd(whole, unit, part)` = `whole*unit + part` for `0 <= part < unit` with no intermediate beyond the result (a negative `whole` steps one unit toward zero first), and `__datetime_epochSeconds(days, secOfDay, offset)` folds the offset into the day with floorDiv/floorMod then calls `mulAdd` (new helpers `helper_mul_add.rs`, `helper_epoch_seconds.rs`). `resolve`, `civil`, `civilKeepOffset`, `toMillis`, `toNanos` and the `addDays`/`addMonths` fixed-offset shortcuts all use them; in-range results are the same values. 1601's part: the fixed-offset shortcuts of `addDays` (`func_add_days.rs`) and `addMonths` (`func_add_months.rs`) compute `epochSeconds(newDays, secOfDay, offset)` and discard it, so the documented `ErrOverflow` is raised by the call itself. Verified with the reproduction (no `returned` line; `ERR 77050010` in `utc()` and `fixedOffset(3600)`); the `local()` path already raised. Existing goldens expected to move: the native code dumps (`.ncode`/`.nir`/`.mir`...) of every fixture that links `datetime::resolve`/`civil`/`addDays`/`addMonths`/`toMillis`/`toNanos` (the helper bodies changed); rt-behavior stdout goldens do not move (but see the measured list below). Measured with `scripts/test-fast.sh --artifact datetime --accept 'datetime*'` and the `build_replay` shards: 34 fixtures' `.ir` goldens move (the datetime package's injected IR is part of every `.ir` of a program that links it, and its function bodies and line numbers changed; the full list is in the coordinator report), plus `byte-identity/datetime/datetime_codegen_cover_rt` (`.ir` and the five `.ncode`). ONE behavioural golden moves: `rt-behavior/datetime/datetime-arith-errors-rt/golden/build.log` `startOfDayOverflow=TRUE` -> `FALSE`: its input `far()` (`toUtc(instant(Integer max))`, 292277026596-12-04) makes `startOfDay` build `civil(292277026596-12-04, 00:00:00, utc())`, which is exactly bug-1602 (A1) and now (correctly) succeeds with epoch 9223372036854720000. The existing test pinned the spurious overflow; it was NOT edited (agent rules). A still-truly-overflowing input is `toUtc(instant(Integer min))` (day start -9223372036854806400 is below min; measured `ERR 77050010` on the fixed compiler, probe in the report). Proposed one-line correction for the coordinator: use that input in `startOfDayOverflow` (`withZoneOverflow` stays TRUE).
Regression Test: tests/rt-behavior/datetime/datetime-add-days-months-overflow-rt (every shift that leaves the second range raises from `addDays`/`addMonths` in `utc()` and `fixedOffset`; in-range shifts unchanged)
Found by: bug hunt 2026-11-11 (F)

`mfb man datetime addDays` says "A days count that moves the date or its second count past
the Integer range raises ErrOverflow" and `addMonths` says the same for a months count.
Measured, both return normally for a UTC or fixed-offset `DateTime` whenever the *day
number* still fits an `Integer`, even though the civil date they return has no epoch
second count: `addDays(2024-01-01T12:00Z, 106751991167300)` returns
`292277026650-12-05T12:00:00.000Z` and `addMonths(2024-01-31T12:00+01:00, -9223372036854775807)`
returns `-768614336404562627-06-30T12:00:00.000+01:00`. The documented `ErrOverflow` is
raised only when the caller later resolves the value (`resolve`, `withZone`, `toUtc` via
`resolve`, `between` of two resolved instants...). For a `local()` zone the same calls raise
`ErrOverflow` as documented, so the three zone kinds disagree.

A `DateTime` that `resolve` cannot resolve is a value the package otherwise never
produces: `civil` refuses it (`civil(date(292277026597,1,1), ...)` raises `ErrOverflow`),
and `mfb spec stdlib datetime` §"Validation" says an out-of-range `Date`/`Time` "is
therefore not constructible from outside the package".

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT datetime

FUNC ad(n AS Integer) AS String
  LET dt AS datetime::DateTime = datetime::civil(datetime::date(2024, 1, 1), datetime::time(12, 0, 0, 0), datetime::utc())
  LET moved AS datetime::DateTime = datetime::addDays(dt, n)
  io::print("  addDays returned " & datetime::toIso(moved))
  RETURN "OK resolve=" & toString(datetime::resolve(moved).seconds)
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC am(n AS Integer) AS String
  LET dt AS datetime::DateTime = datetime::civil(datetime::date(2024, 1, 31), datetime::time(12, 0, 0, 0), datetime::fixedOffset(3600))
  LET moved AS datetime::DateTime = datetime::addMonths(dt, n)
  io::print("  addMonths returned " & datetime::toIso(moved))
  RETURN "OK resolve=" & toString(datetime::resolve(moved).seconds)
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC main AS Integer
  io::print("ad1: " & ad(106751991167300))
  io::print("am1: " & am(-9223372036854775807))
  io::print("am2: " & am(3600000000000))
  RETURN 0
END FUNC
```

- Observed:
  ```
    addDays returned 292277026650-12-05T12:00:00.000Z
  ad1: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
    addMonths returned -768614336404562627-06-30T12:00:00.000+01:00
  am1: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
    addMonths returned 300000002024-01-31T12:00:00.000+01:00
  am2: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  ```
  The `ERR` line comes from `resolve`; `addDays`/`addMonths` printed a value first.
- Expected: no "returned" line; `addDays`/`addMonths` raise `ErrOverflow` (`77050010`)
  themselves, as the two man pages state and as the same calls do in `datetime::local()`.

Contrast (works today): `addDays(dt, 9223372036854775807)` raises `ErrOverflow` from the
checked `daysFromCivil + days` add; `addMonths(dt, 9223372036854775807)` raises from the
checked `year * 12 + ... + months`; the `local()` zone raises for `ad1`/`am1` because
`__datetime_civilKeepOffset` computes `localSeconds` with the checked `* 86400`.

## Root Cause

`src/codegen/builtins/datetime/func_add_days.rs:__datetime_addDays` and
`src/codegen/builtins/datetime/func_add_months.rs:__datetime_addMonths` — the plan-64 A3
"fixed-offset fast path" (`IF dt.zone.kind <> 2 THEN RETURN DateTime[Date[...], dt.time, dt.zone, dt.offset]`)
builds the result from the civil fields alone. Its comment argues `__datetime_civil`
"would round-trip back to the same fields", which holds only while the second count fits;
the path never performs the multiply that would overflow, so the documented
`ErrOverflow` is skipped. The `kind = 2` path goes through
`src/codegen/builtins/datetime/helper_civil_keep_offset.rs:__datetime_civilKeepOffset`,
whose `__datetime_daysFromCivil(...) * 86400` is checked arithmetic and raises.

## Goal

- `addDays`/`addMonths` raise `ErrOverflow` for any shift whose result second count does
  not fit an `Integer`, in every zone kind; otherwise their results are byte-identical to
  today's.

### Non-goals (must NOT change)

- The fast path's purpose (no `Instant`/`Date`/`Time` transients for fixed zones) — keep
  it; add only the range check.
- `civilKeepOffset`'s DST rule for `local()` (bug-520 S6).
- Do not re-baseline `tests/rt-behavior/datetime/*` goldens: no in-range result changes.

## Blast Radius

- `func_add_days.rs:__datetime_addDays` fast path — fixed by this bug.
- `func_add_months.rs:__datetime_addMonths` fast path — fixed by this bug.
- `func_start_of_day.rs:__datetime_startOfDay` — goes through `civil`, which computes the
  second count; unaffected.
- `helper_civil_keep_offset.rs` — already checked; unaffected.

## Fix Design

In both fast paths compute `__datetime_daysFromCivil(y, m, d) * 86400 + t.hour * 3600 + t.minute * 60 + t.second - dt.offset`
into a local (checked arithmetic raises `ErrOverflow` exactly where `civil` would) and
discard it; one multiply-add per call, no allocation, so the fast path stays allocation
free. Rejected: routing fixed zones back through `__datetime_civil` — undoes plan-64 A3
for every in-range call to save a check on an out-of-range one. Note the same shape as
bug-1602 sub-issue (B): the `days * 86400` intermediate can itself overflow for a result
inside the range by less than a day; whichever lands second should use the overflow-free
form.

## Validation Plan

- Regression test: the proposed fixture above.
- Runtime proof: the reproduction prints `ERR 77050010` with no "returned" line, in
  `utc()`, `fixedOffset(3600)` and (under `TZ=America/New_York`) `local()`.
- Doc sync: none expected — the fix makes the pages true; `mfb spec stdlib datetime`
  §"Calendar arithmetic stays DST-aware" may note the fast path checks the range.
- Landing gate: `scripts/test-accept.sh` datetime scope.

## Summary

A documented error is skipped by an optimisation that assumed the value it skips
computing always exists. Risk is nil for in-range values; the only change is that an
unresolvable `DateTime` can no longer be produced.
