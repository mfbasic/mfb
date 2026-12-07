> **Cause (coordinator, phase 55).** `__datetime_monthFromName` (`datetime/helper_month_from_name.rs`) matches against `strings::lower(value)`, whose scalar count can differ from the value's (`İ` lowercases to two scalars), so later positions shift. Fix: compare scalar by scalar with a per-scalar fold that cannot change the length, or advance by the original value's scalars; all in-range results identical.

# bug-2571: `datetime::parse` with a month-name token reads the value through `strings::lower(value)`, so a scalar whose lowercase form is longer shifts every later position and a valid value is rejected

Last updated: 2026-12-06
Severity: LOW
Class: Correctness (wrong `ErrInvalidFormat` for a valid value)

Status: Fixed (phase 55, bug-staging-74 agent A)
Regression Test: `tests/rt-behavior/datetime/datetime-parse-month-name-fold-rt` (the two lines below, two more with `İİ`/`MAR`, and twelve rows that must not change)

Found by: bug-1782 (bs72-agent-a), differential run of the pre-fix and post-fix compilers over 98 parse/format/parseIso cases.

`__datetime_monthFromName` (`src/codegen/builtins/datetime/helper_month_from_name.rs`) matches a month name against `strings::lower(value)` but returns `start + flen`, a position in the ORIGINAL `value`, and the positions it is handed are original-value scalar indexes. `strings::lower` expands `İ` (U+0130) to two scalars, so after one such scalar the lowered text is one scalar longer than the value and every position read from it is off by one:

```
datetime::parse("2024 İ Mar", "yyyy 'İ' MMM")   ' ErrInvalidFormat (77050003); expected 2024-03-01T00:00:00.000Z
datetime::parse("İ Mar 5", "'İ' MMM d")         ' ErrInvalidFormat (77050003); expected 1970-03-05T00:00:00.000Z
```

Measured on `main` and on the bug-1782 tree (both reject; bug-1782 keeps the behaviour, building the lowered scalar list once instead of once per token). Rule to restore: the month-name match must compare the original scalars at `start` case-insensitively (lower the window under test, not the whole text), so positions stay original-value positions.

## Resolution

RED (reference build of this tree): the four `İ` rows raised `ErrInvalidFormat`; the other twelve rows (every month spelling, a
name that is not a month, `MİR` and `AprİL`) were the rows below.

`__datetime_parseFields` no longer builds the lowered scalar list; it hands `vs` (the value's own scalars) to
`__datetime_monthFromName`, which lowers only the `__datetime_peek` window under test (a month name's width, at most nine
scalars: constant work per token, so bug-1782's linear cost holds). Positions are original-value positions by construction. A window
holding a scalar that lowers to more than one scalar is not a month name, as before. GREEN: the four `İ` rows parse
(`2024-03-01`, `1970-03-05`, `2024-03-07`, `2024-03-09`); the other twelve rows' output is byte-identical to the pre-fix output
(`diff` of the two program runs shows only lines 1-4).

Goldens expected to move (not regenerated): every `.ir` and native dump of a program that uses `datetime::parse`: the `parseFields`
and `monthFromName` bodies change (the `.ast` goldens do not): `tests/byte-identity/datetime` (`.ir` + five `.ncode`) and every
fixture that imports `datetime` and parses with a pattern: the replay shards (`build_replay`) name 37 `.ir` goldens carrying
`datetime_monthFromName` (`grep -l datetime_monthFromName` over the 59 `.ir` files the shards report; the other 25 are the tls helper of
bug-2590, one file carries both), `artifact-gate.sh datetime`: `datetime_codegen_cover_rt.ir` and its five `.ncode`, 6 diffs.
