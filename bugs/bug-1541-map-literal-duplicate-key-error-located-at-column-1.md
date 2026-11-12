# bug-1541: a `Map` literal's run-time duplicate-key `ErrInvalidArgument` records column 1, not the literal

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Correctness (wrong error location)

Status: Open
Regression Test: (proposed) tests/rt-behavior/collections/map-literal-collision-loc-rt — print `e.source.line:e.source.char` for a colliding literal as a binding value and nested inside an argument

Found by: bug hunt 2026-11-11 (C)

A `Map OF K TO V { … }` literal whose non-constant keys turn out equal raises
`ErrInvalidArgument` (bug-847, `mfb spec language collections`). The raise is
correct, but its `Error.source.char` is always `1` (the error's line is right), wherever
the literal sits in the statement. Every other raise site in the same statement shape
— a call, `/`, `+` — records its own column. An uncaught failure prints
`Location: src/main.mfb:<line>:1`.

**The single correct behavior a fix produces:** the error's `ErrorLoc` names the map
literal's own position (the column of `Map`), as every other raising expression's does.

References:

- `mfb spec memory fallible-call-abi` (`src/docs/spec/memory/02_fallible-call-abi.md`) —
  "`ErrorLoc` built from the originating expression's `(file, line, char)`".
- `mfb spec language collections` — the colliding literal "is a raise site", like a raising
  operator.
- `mfb man errors` — "e.source.filename, e.source.line and e.source.char name it."
- bugs/completed/bug-1135-map-literal-collision-error-has-no-location.md — fixed the `0:0`
  location by giving `MapLiteral` a `loc` "set from the lowering's current location"; that
  is the statement's location, so the line became right and the column stayed `1`. This bug
  is the column half that fix left (not a regression of it).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab, macOS aarch64:

```
IMPORT io
IMPORT collections
FUNC k(i AS Integer) AS Integer
  RETURN i
END FUNC
FUNC main() AS Nothing
  LET n = 1 + len(Map OF Integer TO Integer { k(1) := 1, k(1) := 2 }) TRAP(e)
    io::print("map " & toString(e.source.line) & ":" & toString(e.source.char))
    RECOVER 0
  END TRAP
  LET big = 9223372036854775807
  LET o = 1 + (big + k(1)) TRAP(e)
    io::print("add " & toString(e.source.line) & ":" & toString(e.source.char))
    RECOVER 0
  END TRAP
  io::print(toString(n + o))
END FUNC
```

- Observed:
  ```
  map 7:1
  add 12:20
  0
  ```
- Expected: `map 7:19` (the `Map` of the literal), `add 12:20`, `0`.

Also measured: `LET m = Map OF Integer TO Integer { k(1) := 1, k(1) := 2 }` untrapped
prints `Location: src/main.mfb:17:1`; trapped, `e.source.char` is `1` too. Contrast:
`LET q = 5 / z` (z = 0) records `8:13`, `collections::get(xs, -1)` records the call's column.

## Root Cause

`src/ir/lower/expression.rs:lower_expression_with_expected` builds
`IrValue::MapLiteral { …, loc: context.current_loc }` — the enclosing statement's location —
because `HirExpression::MapLiteral { key_type, value_type, entries }` carries no
`line`/`column`, unlike `HirExpression::Unary`/`Binary`/calls, which build their
`IrSourceLoc` from their own span. Codegen then stamps `current_loc` from
`NirValue::source_loc()` (`src/target/shared/nir/mod.rs`), which for `MapLiteral` is that
statement-level loc, so `lower_checked_map_literal`'s
`raise_error_bare("ErrInvalidArgument")` reports column 1. (The empty-map default argument
at the same file's `ParameterType::MapOf` arm also uses `context.current_loc`; it cannot
raise.)

## Goal

- Both reproduction lines print the literal's own column; the untrapped run prints
  `Location: src/main.mfb:<line>:<col of Map>`.

### Non-goals (must NOT change)

- Which literals can raise, and the error code/message (bug-847 ruling).

## Blast Radius

- `HirExpression::MapLiteral` → `IrValue::MapLiteral` loc — fixed by this bug.
- `SetLiteral`/`ListLiteral` — carry no loc and cannot raise; unaffected.
- `ir/json.rs`, `ir/binary/value_codec.rs` serialize `MapLiteral.loc`; goldens that print a
  map literal's loc (`.ir` artifacts) will change column for literals not at column 1 —
  expected delta.

## Fix Design

Give `HirExpression::MapLiteral` the parser span (line/column of `Map`) and build the IR loc
from it, as `Unary` does.

## Validation Plan

- Regression test: the proposed fixture, golden `.run`.
- Landing gate: artifact gate over the collections fixtures (`.ai/testing-gates.md`); the
  only `.ir` delta should be `MapLiteral` loc columns.
