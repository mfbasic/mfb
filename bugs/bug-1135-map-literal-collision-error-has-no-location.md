# bug-1135: the `ErrInvalidArgument` a colliding `Map` literal raises reports `line 0, char 0`

Last updated: 2026-10-31
Effort: medium (1h–2h)
Severity: LOW
Class: Diagnostics quality (runtime error location)

Status: Open
Regression Test: none yet (proposed: extend `tests/rt-behavior/collections/map-literal-runtime-duplicate-key-rt` to print `e.source.line`)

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

## Fix Design (to decide)

Give the map literal a source location (an `loc` on `IrValue::MapLiteral` and
`NirValue::MapLiteral`, set from the lowering's `current_loc`), which changes the IR's JSON and
binary encodings (`.ir` goldens, the `.mfp` package format) — an owner/coordinator decision, which
is why bug-847 did not make it.
