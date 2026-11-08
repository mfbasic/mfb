# bug-1330: a resource bound with `LET` at the top level, or returned through a bare `AS <resource>`, is not refused

Last updated: 2026-11-07
Effort: medium (1h–2h)
Severity: LOW
Class: Missing diagnostic

Status: Open
Regression Test: (proposed) a diagnostics test per program below, expecting `TYPE_RESOURCE_REQUIRES_RES`

Found by bs35-agent-a while fixing bug-1031 (bug-staging-35). bug-1031 is the other direction of the same marker
rule (`RES` on a non-resource); this one is the missing marker on a resource.

`mfb spec language resource-management`: "A resource is bound with the **`RES`** keyword — the ownership axis — and
never with `LET`/`MUT`", and "A function returns a resource with an explicit `AS RES <Type>` return" (a bare
`List OF File` return "is rejected for the missing `RES` marker"). A local `LET f AS fs::File = mk()` is refused with
`TYPE_RESOURCE_REQUIRES_RES`. The same missing marker builds without a diagnostic on a top-level binding and on a
function's return type.


## Cause (coordinator, bug-staging-36)

- Rule: a binding or return whose type is a resource (or resource union) is written `RES`; a bare `AS <resource>` is `TYPE_RESOURCE_REQUIRES_RES` at every position, as a local binding already is (`mfb spec language resource-management`).
- Where: `src/ir/verify/resources/mod.rs` has the shared marker check (`check_res_marker`, from bug-1031) that emits both `TYPE_RESOURCE_REQUIRES_RES` and `TYPE_RES_REQUIRES_RESOURCE`; bug-1031 carried the `RES` marker into the IR (`IrBinding::resource`, `IrFunction::return_resource`) but the top-level binding and return positions only read it for the `RES`-on-data direction.
- Fix: those positions run the same shared check in both directions. Grep every committed fixture, example and builtin `.mfb` for a bare resource return or top-level `LET` first; each one the rule now refuses is a source bug to correct (cite the spec in the commit), never an exemption.

## Failing Reproduction

Measured 2026-11-07 with main's compiler (`/tmp/main-dbg-target/release/mfb`, main at bfa6f8a02, macOS aarch64),
`/tmp/main-dbg-target/release/mfb build .`:

```
IMPORT io
IMPORT fs
LET g AS fs::File = fs::openFile("/tmp/g933/data.txt")
FUNC mk() AS fs::File
  RETURN fs::openFile("/tmp/g933/data.txt")
END FUNC
FUNC main AS Integer
  LET f AS fs::File = mk()
  RETURN 0
END FUNC
```

- Observed: one diagnostic, `./src/main.mfb:8 error[2-203-0082 TYPE_RESOURCE_REQUIRES_RES]` (the local). Lines 3
  and 4 report nothing.
- Expected: `TYPE_RESOURCE_REQUIRES_RES` on lines 3 and 4 as well.

## What is known

- The IR keeps no `RES` marker for a top-level binding or a return: `IrBinding::type_` and `IrFunction::returns`
  are the bare type, so `src/ir/verify` cannot tell `AS RES fs::File` from `AS fs::File` there. bug-1031's fix
  carries the marker into the IR (`IrBinding::resource`, `IrFunction::return_resource`) for the `RES`-on-data half;
  this half needs the same marker read the other way.
- Blast radius not measured: committed fixtures or examples that return a resource through a bare `AS <resource>`
  start failing once this is refused; grep before fixing.
