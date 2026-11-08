# bug-1351: a top-level `AS Map OF K TO V` with an incomparable key reports `TYPE_REQUIRES_COMPARABLE` twice

Last updated: 2026-11-08
Effort: small (<1h)
Severity: LOW
Class: Other (duplicated diagnostic)

Status: Fixed (bs37-agent-b)
Regression Test: `tests/syntax/collections/bug1351-top-level-declared-key-comparable-once-invalid` (its `build.log`
carries `TYPE_REQUIRES_COMPARABLE` once on each of lines 13, 16, 17, 18, 21, 22, 23)

Found by bs36-agent-a while fixing bug-1002 (bug-staging-36). bug-832 gave the comparability half of a declared
Set/Map type to the collection literal that initializes it, and the local binding stopped repeating it
(`src/ir/verify/ops.rs`, the Bind arm's `check_map_key_ownership`). The top-level binding never got that split:
`src/ir/verify/mod.rs` runs the full `check_map_key_comparable` on the declared type and the `MapLiteral` arm runs it
again on the initializer.

## Failing Reproduction

Measured 2026-11-07 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main c0ef47f596), `build -q .`:

```
IMPORT io
TYPE Box
  xs AS List OF Integer
END TYPE
LET top AS Map OF Box TO Integer = Map OF Box TO Integer {}
FUNC main AS Integer
  LET loc AS Map OF Box TO Integer = Map OF Box TO Integer {}
  io::print("x")
  RETURN 0
END FUNC
```

- Observed: line 5 (top level) `TYPE_REQUIRES_COMPARABLE` twice; line 7 (local) once.
- Expected: once on each line.

## What is known

One judge per rule (the coordinator's bug-1002 ruling): the fix decides which check owns the comparability of a
top-level declared type and makes the other not ask it; it does not filter rendered diagnostics. The ownership half
is already single since bug-1002 (`mark_declared_literal`).

## Cause (coordinator, bug-staging-37)

Rule: one judge per rule (bug-1002): a declared Set/Map type's key comparability is judged by the collection
literal that initializes it (bug-832), and the binding then checks only ownership. The local Bind arm
(`src/ir/verify/ops.rs`) does this; the top-level binding (`src/ir/verify/mod.rs`) still runs the full
`check_map_key_comparable` on the declared type. The fix: top-level and local bindings check a declared type
through the same function (the local one), so the split cannot exist on one path only; delete the top-level
copy. A top-level binding whose initializer is not a literal must still get the comparability error once (the
local path's rule for that case applies unchanged).

## Fix (bs37-agent-b, bug-staging-37)

`TypeEnv::check_declared_binding_type` (`src/ir/verify/values.rs`) is the one check of an `AS T` binding's declared
type: a set/map literal of exactly `T` leaves the comparability half to the literal (bug-832) and the declaration
judges ownership (`check_map_key_ownership`); any other initializer, or none, gets the whole
`check_map_key_comparable`; then the collection `RES` axis and the thread sendability of the type and its `STATE`.
The local Bind arm (`src/ir/verify/ops.rs`) and the top-level binding loop (`src/ir/verify/mod.rs`) both call it.
Deleted: the local arm's inline split and the top-level copy of the four checks.

Measured (`target/release/mfb build -ast -ir` on the new fixture): before, lines 16 (top-level `Map` literal) and 17
(top-level `Set` literal) each reported twice (9 errors); after, every line once (7 errors), and line 18 (a
top-level `AS Map OF Box TO Integer = makeMap()`) still once.

Expected golden moves: none. Of the 16 `build.log` goldens under `tests/` carrying `TYPE_REQUIRES_COMPARABLE`, none
has the same `file:line` twice (`grep -oE "[^ ]+\.mfb:[0-9]+ error\[[^]]*TYPE_REQUIRES_COMPARABLE" | sort | uniq -d`
over each).
