# bug-1135: the `ErrInvalidArgument` a colliding `Map` literal raises reports `line 0, char 0`

Last updated: 2026-11-01
Effort: medium (1h–2h)
Severity: LOW
Class: Diagnostics quality (runtime error location)

Status: Fixed
Regression Test: `tests/runtime/rt_entry_error_location.rs:map_literal_collision_reports_the_literal_line` (inline `TRAP`, a caller's `TRAP`, and the uncaught report at a top-level `LET`); `src/ir/tests/variant_corpus/binary_and_package.rs:binary_round_trip_keeps_a_map_literal_location` (the codec)

Found by bs25-agent-c while fixing bug-847 (measured under the debugger).


## Cause (coordinator, bug-staging-30)

- Rule (`mfb spec language error-model`): an error's `ErrorLoc` is the raising site's source line; every raise site carries its location.
- Where: `IrValue::MapLiteral` / `NirValue::MapLiteral` carry no `loc` (only Call/CallResult/RuntimeCall/Binary/Unary and a For header do), so bug-847's run-time collision raise in `lower_checked_map_literal` stamps whatever location was current (0:0 at a top-level LET).
- COORDINATOR DECISION: give the map literal a source location exactly as the raising operators carry theirs (`loc` on `IrValue::MapLiteral` and `NirValue::MapLiteral`, set from the lowering's current location, consumed by `value_loc`). The IR JSON and binary encodings change: follow the `BINARY_REPR_VERSION` rule in `src/ir/binary/mod.rs` (an optional trailer or a new tag only-when-present if that keeps old payloads readable, else a version bump); `.ir` goldens holding a map literal will move (the coordinator proves them). Same treatment for any other raising value the census finds without a loc is OUT of scope (bug-838 is separate).

## Failing Reproduction

```
IMPORT io
FUNC build(k AS String) AS Integer
  LET m = Map OF String TO Integer { k := 1, "a" := 2 }
  RETURN len(m)
END FUNC
FUNC main() AS Integer
  io::print(toString(build("b")))
  io::print(toString(build("a")))
  RETURN 0
END FUNC
```

`mfb build --debug -O0 .`, then under the debugger: `be ErrInvalidArgument`, `run`,
`show error` prints `Location: src/main.mfb:0:0`; the uncaught report also says
`Location: src/main.mfb:0:0`. Expected: line 3 (the literal).

## Root Cause

An error's `ErrorLoc` comes from `CodeBuilder::current_loc`, which `lower_value` takes from the
node being lowered (`value_loc`). Only `Call`/`CallResult`/`RuntimeCall`/`Binary`/`Unary` (and a
`For` header) carry a `NirSourceLoc`; `IrValue::MapLiteral` / `NirValue::MapLiteral` carry none,
and NIR statements carry none either, so a raise inside `lower_checked_map_literal` stamps
whatever location was current — 0:0 at a top-level `LET`. bug-838 (`ErrStackOverflow` at
0:0) is the same class at another raise site.

## Fix

As the coordinator decided: `IrValue::MapLiteral` and `NirValue::MapLiteral` carry a `loc`, as
`Binary`/`Unary`/`Call` do. IR lowering sets it from `context.current_loc` (the statement's
line, column 1 — statements carry no column) at the source literal and at the two synthesized
empty literals (default-argument padding, the union-map conversion's accumulator, which takes
its op's `loc`). `ir → nir` carries it through `lower_loc`. `NirValue::source_loc` /
`source_loc_mut` include it, so leaf inlining (plan-161-C) tags its file and
`collect_source_file_values` sees it; `value_loc` now delegates to `source_loc` (the two
lists were identical), so `lower_value` stamps the literal's location while lowering it,
restoring it after each entry.

Encodings: the IR and NIR JSON do not print a value's `loc` (no `Binary`/`Call` does either),
so the JSON is unchanged. The binary codec writes a located literal under a new append-only
tag 25 (location after the entries) and an unlocated one under tag 16 as before: a payload
written before the field still decodes (location 0:0) and re-encodes byte-identically, so
`BINARY_REPR_VERSION` stays 8. No committed `.mfp`'s package source holds a map literal
(`grep -rlnE "Map OF [A-Za-z ]* \{" tools/*-package-sources repository/tests/fixtures` → none).

After: the doc repro prints `Location: src/main.mfb:3:1`.

## Goldens expected to move (not regenerated)

- `.ir` / `.nir`: none — JSON omits value locations. Measured on
  `tests/rt-behavior/collections/map-literal-runtime-duplicate-key-rt`: `.ir` and `.nir` byte-identical
  pre/post, `.ir` equal to its golden.
- Native code of every fixture holding a map literal: the `ErrorLoc` immediates of the errors
  raised inside the literal's lowering (allocation failure, the bug-847 collision) change from
  `0`/`0` (or the enclosing node's) to the statement's line and `1`. Measured
  (`mfb build --ncode`, macOS aarch64, pre = the bug-1134 compiler, post = this one):
  `tests/byte-identity/collections` (8 changed lines, all `mov_imm x1`/`x2` line/char pairs),
  `general`, `http`, `process` — their `*.ncodesum` (macOS measured; the other four targets a guess, same immediates) — and
  `tests/rt-behavior/collections/func_map_getor_hash_probe/golden/func_map_getor_hash_probe.macos-aarch64.ncode`.
  `tests/byte-identity/strings` (no map literal) is unchanged.

