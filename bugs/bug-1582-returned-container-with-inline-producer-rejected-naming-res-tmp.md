# bug-1582: a returned record/list binding whose initializer opens a resource inline is rejected with `TYPE_RESOURCE_RETURN_ORDER` naming the internal `$res_tmp0`

> **Cause (coordinator, phase 29).** Rule: spec §15.6/§15 and bug-291's order check: `TYPE_RESOURCE_RETURN_ORDER` means "the collection has no runtime owned-list at the point the resource is produced"; a compiler temporary produced by the container's OWN initializer statement is not such a case, and no diagnostic may name a `$` temporary.
> Place: `src/ir/resource_escape.rs` (routing: it sees the hoisted `$res_tmpN` declared before the container binding and resolves `ResOwner::FloatBlocked(container)` for a returned container) and `src/ir/verify/mod.rs:collect_diagnostics_with` (reports it).
> Fix: a hoisted temporary (bug-695's `$res_tmpN`, made by `resource_hoist.rs`) is declared BY its consumer statement, so for the order check it counts as declared at that statement's position, not before it: float it into the container (`ResOwner::Float`), as the unhoisted element would. One change at the point the hoisted temporary's declaration order is recorded, no `$`-name test in the verifier. Both doc repros compile and run with one close by the caller.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; compiler-internal name and an impossible remedy in the diagnostic)

Status: Open
Regression Test: (proposed) tests/rt-behavior/resources/returned-container-inline-producer-rt (record and list forms; caller writes through the handle; one close)
Found by: bug hunt 2026-11-11 (E)

A function that binds a record or list whose initializer *produces* a resource
in an element position, then `RETURN`s that binding, fails to build:

`resource `$res_tmp0` is returned inside `hd`, but `hd` is declared after it, so it
cannot take ownership; declare `hd` before `$res_tmp0``

There is no `$res_tmp0` in the source; it is the temporary bug-695's hoist
(`src/ir/resource_hoist.rs`) introduces, declared immediately *before* the
statement that uses it, so the bug-291 declaration-order check sees the container
declared after "its" resource. The remedy cannot be followed: the user cannot
name the temporary, and a record with a `RES` field cannot be declared earlier
because it is not defaultable (bug-1307). `RETURN Holder["x", fs::open(...)]`
with no intermediate binding compiles.

**Correct behavior:** both forms compile; the resource floats into the container
and is handed to the caller exactly as the direct `RETURN` form does, closed once by
the caller's scope.

References:

- `mfb spec language resource-management` §15 "The owner of a resource" rules 2–3 (a resource floats into the container; `RETURN` hands it to the caller) and §15.6.
- bugs/completed/bug-695-a-resource-placed-into-a-container-unbound-is-never-closed.md (the hoist), bugs/completed/bug-291-returned-collection-decl-order-no-float.md (the order check).

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build`, macOS aarch64):

```
IMPORT io
IMPORT fs
TYPE Holder
  name AS String
  h AS RES fs::File
END TYPE
FUNC mkHolder() AS Holder
  LET hd = Holder["x", fs::open("/tmp/bughunt/errors/t9.txt", "write")]
  RETURN hd
END FUNC
FUNC main() AS Nothing
  LET hd = mkHolder()
  fs::writeAll(hd.h, "ok")
  io::print("done")
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:9 error[2-203-0131 TYPE_RESOURCE_RETURN_ORDER]: a container that carries a returned resource must be declared before that resource
                 resource `$res_tmp0` is returned inside `hd`, but `hd` is declared after it, so it cannot take ownership; declare `hd` before `$res_tmp0`
  ```
- Expected: builds; prints `done`; `t9.txt` contains `ok`.

The list form fails the same way (`resource `$res_tmp1` is returned inside `xs``):

```
FUNC mkList() AS List OF RES fs::File
  LET xs AS List OF RES fs::File = [fs::open("/tmp/bughunt/errors/t10b.txt", "write")]
  RETURN xs
END FUNC
```

Contrast (compiles): `RETURN Holder["x", fs::open(...)]` directly.

## Root Cause

`src/ir/resource_hoist.rs` rewrites the element to `RES $res_tmpN AS T = <call>`
before the statement. `src/ir/resource_escape.rs` then sees `$res_tmpN` declared
at an earlier position than the container binding and, since the container is
returned, resolves `ResOwner::FloatBlocked(container)`, which
`src/ir/verify/mod.rs:collect_diagnostics_with` reports as
`TYPE_RESOURCE_RETURN_ORDER`. The order check's premise ("the collection has no
runtime owned-list at the point the resource is produced") does not hold for a
temporary produced *by the container's own initializer statement*.

## Goal

- Both repro forms compile and run with one close of the file, by the caller.
- No diagnostic ever names a `$`-prefixed compiler temporary.

### Non-goals (must NOT change)

- A user-written `RES a = ...` declared before the container and later stored in a returned container keeps bug-291's diagnostic.

## Validation Plan

- Regression test: both forms, plus a LINK resource whose close prints, asserting a single close after the caller's use.
- Doc sync: none expected.
