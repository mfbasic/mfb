> **Cause (coordinator, phase 52).** `datetime/helper_resolve_local.rs` probes `+-86400` for every zone kind and `func_resolve.rs`/`toMillis` form `days*86400` before adding the time of day, so intermediates leave the `Integer` range though the result fits. Fix: skip the probe unless the zone is local, and order the checked sums so no intermediate exceeds the result (`inZone`'s floorDiv/floorMod split is the model); in-range results byte-identical.

# bug-1602: `datetime::civil`, `resolve` and `toMillis` raise `ErrOverflow` for values whose result fits an `Integer`, because an intermediate (`±86400` probe, `days * 86400`, `seconds * 1000`) leaves the range first

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (spurious `ErrOverflow` for a representable result; the inverse operation succeeds)

Status: Fixed (bug-staging-71, fix agent B). ONE shared fix with bug-1601/bug-1602 (the same checked second-count arithmetic): `__datetime_mulAdd(whole, unit, part)` = `whole*unit + part` for `0 <= part < unit` with no intermediate beyond the result (a negative `whole` steps one unit toward zero first), and `__datetime_epochSeconds(days, secOfDay, offset)` folds the offset into the day with floorDiv/floorMod then calls `mulAdd` (new helpers `helper_mul_add.rs`, `helper_epoch_seconds.rs`). `resolve`, `civil`, `civilKeepOffset`, `toMillis`, `toNanos` and the `addDays`/`addMonths` fixed-offset shortcuts all use them; in-range results are the same values. 1602's part: (A) `civil` skips the `resolveLocal` +-86400 probe unless the zone is a host zone (kind 2); (B) `resolve` forms its sum through `epochSeconds`; (C) `toMillis`/`toNanos` through `mulAdd` (the `toNanos` edge named in the Blast Radius is fixed too). `civilKeepOffset` uses `epochSeconds` for its `localSeconds - offset` (the latent same-shape sum). `formatDuration` left as the doc says. Verified with the reproduction: A1-A3, B1-B4, C1-C2 all `OK`, round-tripping. Existing goldens expected to move: as for bug-1601 (native code dumps and `.ir` only). Measured with `scripts/test-fast.sh --artifact datetime --accept 'datetime*'` and the `build_replay` shards: 34 fixtures' `.ir` goldens move (the datetime package's injected IR is part of every `.ir` of a program that links it, and its function bodies and line numbers changed; the full list is in the coordinator report), plus `byte-identity/datetime/datetime_codegen_cover_rt` (`.ir` and the five `.ncode`). ONE behavioural golden moves: `rt-behavior/datetime/datetime-arith-errors-rt/golden/build.log` `startOfDayOverflow=TRUE` -> `FALSE`: its input `far()` (`toUtc(instant(Integer max))`, 292277026596-12-04) makes `startOfDay` build `civil(292277026596-12-04, 00:00:00, utc())`, which is exactly bug-1602 (A1) and now (correctly) succeeds with epoch 9223372036854720000. The existing test pinned the spurious overflow; it was NOT edited (agent rules). A still-truly-overflowing input is `toUtc(instant(Integer min))` (day start -9223372036854806400 is below min; measured `ERR 77050010` on the fixed compiler, probe in the report). Proposed one-line correction for the coordinator: use that input in `startOfDayOverflow` (`withZoneOverflow` stays TRUE).
Regression Test: tests/rt-behavior/datetime/datetime-integer-edge-rt (civil/resolve/toUtc/toMillis/fromMillis/toNanos at the Integer edges: every in-range result succeeds and round-trips; the first value past the edge still raises)
Found by: bug hunt 2026-11-11 (F)

Three members fail within one day (or one second) of the `Integer` edges on inputs the
man pages promise succeed, each because of an intermediate, not the result:

- (A) `civil(date, time, utc())` raises `ErrOverflow` for the whole last and first civil
  day of the `Instant` range, while `toUtc(instant(s))` produces exactly those `DateTime`
  values and `resolve` maps them back. `mfb man datetime civil`: "A date so far from the
  epoch that its second count does not fit an Integer raises ErrOverflow" — these second
  counts fit.
- (B) `resolve(toUtc(instant(s)))` raises `ErrOverflow` for `s` in
  `[Integer min, Integer min + 30592)` — the first partial civil day — although the
  result is `s` itself. `mfb man datetime resolve`: "ErrOverflow is raised if converting
  the date and time to seconds, or subtracting the stored offset, leaves the Integer
  range" — the conversion's *value* does not leave it.
- (C) `toMillis(fromMillis(Integer min))` raises `ErrOverflow` although the result is
  `Integer min`. `mfb man datetime toMillis` promises `ErrOverflow` only for "a value
  outside the Integer range".

All three are at ±292 billion years, so the practical impact is nil; they are filed
because the package's own inverse pairs disagree (`toUtc` ↔ `civil`/`resolve`,
`fromMillis` ↔ `toMillis`) and because bug-1601's fix will add a `days * 86400` of the
same shape and should not inherit (B).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64):

```
IMPORT io
IMPORT datetime

FUNC mk(y AS Integer, m AS Integer, d AS Integer, h AS Integer, mi AS Integer, s AS Integer) AS String
  LET dt AS datetime::DateTime = datetime::civil(datetime::date(y, m, d), datetime::time(h, mi, s, 0), datetime::utc())
  RETURN "OK " & datetime::toIso(dt) & " epoch=" & toString(datetime::resolve(dt).seconds)
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC fromEpoch(s AS Integer) AS String
  LET dt AS datetime::DateTime = datetime::toUtc(datetime::instant(s))
  RETURN "OK " & datetime::toIso(dt) & " back=" & toString(datetime::resolve(dt).seconds)
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC tm(ms AS Integer) AS String
  RETURN "OK " & toString(datetime::toMillis(datetime::fromMillis(ms)))
  TRAP(err)
    RETURN "ERR " & toString(err.code) & " " & err.message
  END TRAP
END FUNC

FUNC main AS Integer
  io::print("A1: " & mk(292277026596, 12, 4, 0, 0, 0))
  io::print("A2: " & mk(292277026596, 12, 3, 0, 0, 0))
  io::print("A3: " & mk(-292277022657, 1, 27, 8, 29, 52))
  io::print("B1: " & fromEpoch(9223372036854775807))
  io::print("B2: " & fromEpoch(-9223372036854775808))
  io::print("B3: " & fromEpoch(-9223372036854775807))
  io::print("B4: " & fromEpoch(-9223372036854700000))
  io::print("C1: " & tm(9223372036854775807))
  io::print("C2: " & tm(-9223372036854775808))
  RETURN 0
END FUNC
```

- Observed:
  ```
  A1: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  A2: OK 292277026596-12-03T00:00:00.000Z epoch=9223372036854633600
  A3: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  B1: OK 292277026596-12-04T15:30:07.000Z back=9223372036854775807
  B2: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  B3: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  B4: OK -292277022657-01-28T05:33:20.000Z back=-9223372036854700000
  C1: OK 9223372036854775807
  C2: ERR 77050010 Arithmetic overflow or numeric conversion outside the destination range.
  ```
- Expected: `A1: OK 292277026596-12-04T00:00:00.000Z epoch=9223372036854720000`
  (B1 shows `toUtc` already builds that civil day); `A3: OK -292277022657-01-27T08:29:52.000Z epoch=-9223372036854775808`;
  `B2`/`B3`: `OK -292277022657-01-27T08:29:52.000Z back=-9223372036854775808` and `...:53 back=-9223372036854775807`
  (`toUtc` itself succeeds for both; only the `resolve` inside `fromEpoch` fails, verified
  by removing the `back=` term); `C2: OK -9223372036854775808`.

## Root Cause

- (A) `src/codegen/builtins/datetime/func_civil.rs:__datetime_civil` always calls
  `src/codegen/builtins/datetime/helper_resolve_local.rs:__datetime_resolveLocal`, which
  probes `Instant[localSeconds - 86400, 0]` and `Instant[localSeconds + 86400, 0]` before
  looking at the zone. For `Utc`/`FixedOffset` the probe is pointless (`offsetAt` returns
  the stored offset for both) but its checked `± 86400` overflows on the last/first day.
- (B) `src/codegen/builtins/datetime/func_resolve.rs:__datetime_resolve` computes
  `__datetime_daysFromCivil(...) * 86400 + hour * 3600 + ...`. For the first civil day the
  day start (`-9223372036854806400`) is below `Integer` min even though the day's instants
  from 08:29:52 on are in range, so the product overflows before the time-of-day is added.
  `inZone`, the inverse, splits with `floorDiv`/`floorMod` and never forms that product,
  which is why `toUtc` succeeds. The last day is immune because its day start is in range.
- (C) `src/codegen/builtins/datetime/func_to_millis.rs:__datetime_toMillis` computes
  `seconds * 1000 + nanos / 1000000`; for `fromMillis(min)` = `[-9223372036854776, 192000000]`
  the product is `min - 192`, out of range, although the sum is `min`.
  `__datetime_fromMillis` only divides and is immune (man: "It only divides, so it never
  raises").

## Goal

- `civil(d, t, z)` for a non-`Local` zone never raises `ErrOverflow` when the result's
  second count fits: skip the probe when `z.kind <> 2` (`localSeconds - z.offsetSeconds`
  is the whole answer).
- `resolve` and `toMillis` compute their checked sums in an overflow-free order, e.g.
  `(days * 86400 + secOfDay)` as `((days + 1) * 86400) - (86400 - secOfDay)` when `days < 0`,
  or split the multiply so the partial day is added before the last full-day/second
  multiply — any form whose intermediates are bounded by the result.

### Non-goals (must NOT change)

- The DST policy of `resolveLocal` for `Local` zones (bug-520); only the non-`Local`
  bypass is added.
- Any in-range result of `civil`/`resolve`/`toMillis` — they are pinned by
  `tests/rt-behavior/datetime/*` and must not move.
- The nanos handling of `toMillis` ("rounds toward earlier time").

## Blast Radius

- `func_civil.rs:__datetime_civil` → `helper_resolve_local.rs` — (A), fixed.
- `func_resolve.rs:__datetime_resolve` — (B), fixed.
- `helper_civil_keep_offset.rs:__datetime_civilKeepOffset` — same `days * 86400` form,
  latent, reachable only through `local()` at the edge; fix alongside (B).
- `func_to_millis.rs:__datetime_toMillis` — (C), fixed.
- `func_to_nanos.rs:__datetime_toNanos` — same shape (`seconds * 1e9 + nanos`); measured
  `toNanos(instant(-9223372037, 145224192))` (= `Integer` min) raises `ErrOverflow`
  today for the same reason; fix alongside (C). (`a9` in the hunt probe.)
- `func_format_duration.rs` — `seconds * 1000` form; its man page documents the raise
  explicitly ("a span whose second count is large enough that multiplying by 1000 ...
  leaves the signed Integer range raises ErrOverflow"), so it is out of scope unless the
  page is changed too.

## Fix Design

(A) a two-line bypass in `__datetime_civil` or at the top of `__datetime_resolveLocal`.
(B)/(C) rearrange the arithmetic so no intermediate exceeds the final value in magnitude;
`inZone`'s `floorDiv`/`floorMod` split is the model. Rejected: widening to `Float` — loses
the exactness the checked `Integer` path guarantees.

## Validation Plan

- Regression test: the proposed fixture, golden-pinned.
- Runtime proof: the reproduction prints `OK` on every line and every `back=`/`epoch=`
  equals its input.
- Doc sync: none expected; the man pages already describe the intended behaviour.
- Landing gate: `scripts/test-accept.sh` datetime scope; `tests/rt-behavior/datetime/datetime-arith-errors-rt`
  must stay green (it pins the true overflows).

## Summary

Three edge-of-range intermediates. Risk concentrates in keeping the rearranged sums
exactly equal to the old ones for every in-range value; the goldens cover that.
