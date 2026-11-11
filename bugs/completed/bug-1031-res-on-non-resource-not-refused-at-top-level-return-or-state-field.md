# bug-1031: `RES` on a non-resource type is not refused at the top level, on a return type, or on a record field that also carries `STATE`

Last updated: 2026-10-10
Effort: small (<1h)
Severity: LOW
Class: Missing diagnostic

Status: Fixed (bs35-agent-a)
Regression Test: `tests/syntax/resources/bug1031_res_requires_resource_positions_invalid` (acceptance) and `ir::verify::tests::res_marker_positions` (4 unit tests)

A local binding `RES h AS Integer = 1` is refused with `TYPE_RES_REQUIRES_RESOURCE`. The same `RES` on a non-resource
type builds without a diagnostic at the top level, on a function return (`FUNC mk() AS RES Integer`), and on a record
field that also carries `STATE`.

**Correct behavior:** each of these gets `TYPE_RES_REQUIRES_RESOURCE`, as a local binding already does.


## Cause (coordinator, bug-staging-35)

- Rule: `RES` on a provably non-resource type is `TYPE_RES_REQUIRES_RESOURCE` at every position `RES` can be written (local, top-level binding, parameter, return type, record field with or without `STATE`, collection element).
- Where: the general check already exists in `src/ir/verify/resources/mod.rs` (the `{subject} is marked RES but ...` emitter beside `TYPE_RESOURCE_REQUIRES_RES`); the local-binding path in `src/ir/verify/ops.rs` has its own copy, and the top-level, return-type and STATE-field positions never reach either.
- Fix: route every position through the one shared check; delete the duplicate in `ops.rs` if the shared one covers it. No position list decides which rule applies.

## Failing Reproduction

Measured on 2026-10-10 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at 3fa35d543, macOS aarch64),
`cd <dir> && /tmp/main-dbg-target/release/mfb build -ast -ir`. Both build and write the `.ast` and `.ir` files with no
diagnostic.

Top level and return (`/tmp/bs19-found/a3`):

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE

RES h AS Integer = 1
FUNC mk() AS RES Integer
  RETURN 1
END FUNC
FUNC main AS Integer
  io::print(toString(h + mk()))
  RETURN 0
END FUNC
```

Record field with `STATE` (`/tmp/bs19-found/a4`):

```
IMPORT io
IMPORT fs
TYPE Cur
  n AS Integer
END TYPE

TYPE Box
  field AS RES Integer STATE Cur
END TYPE
FUNC main AS Integer
  RETURN 0
END FUNC
```

## What is known

Not traced. After bug-998 lands, the `a4` line gets `TYPE_STATE_REQUIRES_RESOURCE` (reported by the bug-998 agent, not
verified here), which would mask the missing `TYPE_RES_REQUIRES_RESOURCE` on it; the field still needs the `RES`
check on its own.

Found by the bug-998 and bug-1013 agents while fixing those bugs (batch 19).

## Resolution (bs35-agent-a, 2026-11-07)

- One check, `src/ir/verify/resources/mod.rs:check_res_marker(marked, type_, subject, remedy)`: refuses `RES` when
  the marked type, with any `STATE` clause set aside, is provably data. Every position calls it: the local binding
  (`ops.rs`; its own copy of the decision is deleted, message unchanged), the record field and collection element
  (`res_axis_slot`, which also stopped testing the `STATE`-carrying type, so `RES Integer STATE Cur` is judged as
  `Integer`), the top-level binding and the FUNC return (`verify/mod.rs`), and the native `LINK` return
  (`verify/link.rs`, which already carried `return_resource`).
- The IR had no record of the marker on a top-level binding or a return (`IrBinding::type_`/`IrFunction::returns`
  are bare), so lowering now carries it: `IrBinding::resource` and `IrFunction::return_resource` (from the HIR's
  `resource`/`return_resource`). Checker input only: not written to the IR JSON or the `.mfp`, so no `.ir` golden
  and no package byte moves; a decoded package reads `false`.
- A FUNC parameter cannot carry `RES` (`MFB_PARSE_PARAMETER_RES`), so it has no position to check.
- The other direction (a resource bound with `LET` at the top level, or returned through a bare `AS <resource>`) is
  not refused either; filed as bug-1330, not fixed here.
- Spec `language resource-management` (the `RES` marker paragraph) and `mfb man variable` updated.

Expected golden moves (both only gain `TYPE_RES_REQUIRES_RESOURCE` lines, each on a line the fixture marks BAD;
`build_replay::replay_shard_16`/`_17` fail on exactly these until they are regenerated):

- `tests/syntax/resources/bug998_state_requires_resource_invalid/golden/build.log`: lines 30 (field), 31 (element
  in a field), 34 (top-level), 56 (parameter's element), 60 (return), 71 (local's element), each `RES` on
  `Integer`/`String` with a `STATE` clause.
- `tests/syntax/native/bug998_native_state_requires_resource_invalid/golden/build.log`: line 24, the `LINK`
  `FUNC count() AS RES Integer STATE Info`.
