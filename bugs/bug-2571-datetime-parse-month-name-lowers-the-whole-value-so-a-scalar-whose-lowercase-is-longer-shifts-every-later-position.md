> **Cause (coordinator, phase 55).** `__datetime_monthFromName` (`datetime/helper_month_from_name.rs`) matches against `strings::lower(value)`, whose scalar count can differ from the value's (`İ` lowercases to two scalars), so later positions shift. Fix: compare scalar by scalar with a per-scalar fold that cannot change the length, or advance by the original value's scalars; all in-range results identical.

# bug-2571: `datetime::parse` with a month-name token reads the value through `strings::lower(value)`, so a scalar whose lowercase form is longer shifts every later position and a valid value is rejected

Last updated: 2026-12-06
Severity: LOW
Class: Correctness (wrong `ErrInvalidFormat` for a valid value)

Status: Open
Regression Test: (proposed) a `tests/rt-behavior/datetime` fixture with the two lines below

Found by: bug-1782 (bs72-agent-a), differential run of the pre-fix and post-fix compilers over 98 parse/format/parseIso cases.

`__datetime_monthFromName` (`src/codegen/builtins/datetime/helper_month_from_name.rs`) matches a month name against `strings::lower(value)` but returns `start + flen`, a position in the ORIGINAL `value`, and the positions it is handed are original-value scalar indexes. `strings::lower` expands `İ` (U+0130) to two scalars, so after one such scalar the lowered text is one scalar longer than the value and every position read from it is off by one:

```
datetime::parse("2024 İ Mar", "yyyy 'İ' MMM")   ' ErrInvalidFormat (77050003); expected 2024-03-01T00:00:00.000Z
datetime::parse("İ Mar 5", "'İ' MMM d")         ' ErrInvalidFormat (77050003); expected 1970-03-05T00:00:00.000Z
```

Measured on `main` and on the bug-1782 tree (both reject; bug-1782 keeps the behaviour, building the lowered scalar list once instead of once per token). Rule to restore: the month-name match must compare the original scalars at `start` case-insensitively (lower the window under test, not the whole text), so positions stay original-value positions.
