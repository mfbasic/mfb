# bug-1960: a `RES` binding that shares its name with a sibling-scope `RES` that floats into a collection is not closed at its own scope (or the build fails with "floats to 'x', which has no owned-list")

> **Cause (coordinator, phase 25).** Rule: `mfb spec language bindings-and-scope` (sibling blocks may reuse a name; each block's bindings are its own) with §15.6 (a binding's resource floats to a collection's scope only if THAT binding is put in it): ownership is a property of a declaration, not of a name.
> Place: `src/ir/resource_escape.rs` (`Analyzer.res_names`/`decl_depth`/`decl_order`, `FunctionEscape.owners`, all keyed by name; the routing pass `owners.insert(resource.clone(), ResOwner::Float(..))`), consumed by name at each `RES` bind in lowering/verify/optimizer (`resource_owners` on `ir/types.rs`).
> Fix: decide and look up the owner per declaration (a declaration identity both the analysis and every consumer share), so a sibling `RES f` that is never put in a collection is `Local`. Name-keyed `or_insert` "first declaration wins" lookups go.
> Not this bug: bug-1781 (`ir/verify/ops.rs` decides "declared RES" by name in `current_owners`) is the same class in a different place; it stays in its own row.

Last updated: 2026-11-11
Effort: medium (1h–2h)
Severity: HIGH
Class: Correctness (resource left open past its scope; file-descriptor exhaustion; internal compiler error)

Status: Open
Regression Test: tests/rt-behavior/resources/sibling-res-name-float-rt (IF-scoped and loop-scoped `RES f` closed at their own scope while a later sibling `RES f` floats into a `List OF RES`; collection declared before and after the first `f`)

Found by: bug hunt 2026-11-11 (Y)

The language forbids shadowing but explicitly allows the same local name in two
*sibling* blocks ("Nested blocks clone the local set ... Bindings introduced inside
such a block therefore do not leak out", `mfb spec language bindings-and-scope`).
Resource escape analysis, however, decides ownership per `RES` binding **name**
for the whole function. When one `RES f` floats into an outer `List OF RES`
(rule: ownership floats to the collection's scope, §15.6) every other `RES f` in
the function inherits that decision:

- If the collection is declared **before** the other `f`, that `f` is treated as
  floated: its scope exit emits no close, but it is never pushed onto the
  collection's owned-list either. It stays open until the function returns. A
  loop that opens a file per iteration leaks one descriptor per iteration and dies
  with an I/O error under a normal descriptor limit; a buffered write is not
  flushed at the scope end, so a later read of the file sees nothing.
- If the collection is declared **after** the other `f`, the build fails with an
  internal lowering error that names no source line.

Renaming either binding makes both programs correct, which is what makes the
silent form dangerous: a refactor that reuses a common name (`f`, `t`, `conn`)
changes when files and threads are closed.

**The single correct behavior a fix produces:** each `RES` binding's owner is
decided per binding (per declaration), not per name, so a binding that is never
put in a collection is closed at its own scope exit regardless of what a
same-named sibling does.

References:

- `mfb spec language resource-management` — "Resources are closed automatically by
  lexical drop (§14.7) when their cleanup scope exits"; §15.6 floating to a
  collection's scope.
- `mfb spec language bindings-and-scope` — "Nested blocks clone the local set"; sibling
  blocks may reuse a name.
- `mfb spec language memory-semantics` §14.7 drop order.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

### A: silent — the IF's file is not closed (not flushed) at `END IF`

```
IMPORT io
IMPORT fs
IMPORT collections

FUNC main() AS Nothing
  MUT fl AS List OF RES fs::File = []
  IF TRUE THEN
    RES f AS fs::File = fs::open("/tmp/bughunt/semantics/w.txt", "write")
    fs::setBuffered(f, TRUE)
    fs::writeAll(f, "written-in-if")
  END IF
  io::print("after if: [" & fs::readText("/tmp/bughunt/semantics/w.txt") & "]")
  FOR i = 1 TO 2
    RES f AS fs::File = fs::open("/tmp/bughunt/semantics/f.txt", "read")
    fl = collections::append(fl, f)
  NEXT
  io::print("held " & toString(len(fl)))
END FUNC
```

- Observed: `after if: []` then `held 2` (the file gets its content only when `main` returns).
- Expected: `after if: [written-in-if]`, `held 2`.
- Contrast: renaming the loop's binding to `g` (`RES g ...; append(fl, g)`) prints
  `after if: [written-in-if]` — measured.

### B: descriptor leak per iteration

Same shape with the first block a loop: `FOR k = 1 TO 20000` / `RES f = fs::open("/tmp/.../w.txt", "write")` /
`fs::writeAll(f, "k")` / `NEXT`, followed by the floating loop above. Run with
`ulimit -n 256`:

- Observed: `Error: 7-702-0002 Message: Write or flush operation failed. Location: src/main.mfb:8:25`, exit 255.
- Expected: `held 2`, exit 0 (each iteration's file closed at `NEXT`).
- Contrast: same program with the floating binding renamed `g`: `held 2`, exit 0.

### C: internal compiler error when the collection is declared after

```
IMPORT io
IMPORT fs
IMPORT collections

FUNC main() AS Nothing
  IF TRUE THEN
    RES f AS fs::File = fs::open("/tmp/bughunt/semantics/f.txt", "read")
  END IF
  MUT fl AS List OF RES fs::File = []
  FOR i = 1 TO 2
    RES f AS fs::File = fs::open("/tmp/bughunt/semantics/f.txt", "read")
    fl = collections::append(fl, f)
  NEXT
  io::print("held " & toString(len(fl)))
END FUNC
```

- Observed: `error: resource of type 'fs.File' floats to 'fl', which has no owned-list for it while lowering bind f AS fs.File while lowering if` (no location, exit 1).
- Expected: builds; prints `held 2`.
- Same with threads: `FOR i = 1 TO 2 / RES t = thread::start(work, i) / NEXT` followed by a
  loop that appends a second `RES t` to `List OF RES Thread OF Integer TO Integer` gives
  `... floats to 'ts', which has no owned-list for it while lowering bind t ... while lowering for $for_iter0`.

## Root Cause

`src/ir/resource_escape.rs:FunctionEscape` keeps `owners: HashMap<String, ResOwner>`
"keyed by `RES` binding name", and the `Analyzer` keeps `res_names`, `decl_depth`
and `decl_order` by name too (`analyze_function_with`). The routing pass
(`owners.insert(resource.clone(), ResOwner::Float(collection))`) therefore assigns
the float to every same-named binding. Lowering then consults the owner by name at
each `RES f` bind: the first `f` is marked floated, so its scope cleanup is
suppressed; it is never pushed onto the owned-list, so only the function-exit
backstop (or nothing) closes it (A, B). When the collection's owned-list does not
exist yet at the first `f`, `src/codegen/cleanup/owned/builder_owned_cleanup/owned_list.rs`
(the `chosen` lookup) fails with "floats to '{collection}', which has no owned-list" (C).

## Goal

- A, B and C print the expected output; each sibling `RES` gets its own owner decision.

### Non-goals (must NOT change)

- Floating of a binding that really is put in a collection (the renamed contrast cases).
- No requirement that users choose distinct names; sibling reuse is legal.

## Blast Radius

- `src/ir/resource_escape.rs` owner map — fixed by this bug (consumed by both the type
  checker and IR lowering, "so the type checker and IR lowering compute the same answer").
- `ResOwner::FloatBlocked` decisions are name-keyed too — a sibling may be wrongly
  rejected with the bug-291 order diagnostic (guess; not measured).

## Agent finding, phase 25 (stopped: identity contract not settled)

The Cause note's place and rule are right; the fix was stopped before any code
change because no declaration identity exists that the analysis and *every*
consumer already share, and choosing one changes contracts this doc does not settle:

- The analysis runs on HIR (`resource_escape.rs:analyze_function_with`, called from
  `ir/lower/decls.rs:lower_function`); its result is a name-keyed
  `IrFunction::resource_owners` that is copied verbatim to `NirFunction::resource_owners`
  (`target/shared/nir/lower.rs`) and consumed by name at each `NirOp::Bind` in
  codegen (`bind_op.rs`, `self.resource_owners.get(name)`), by `ir::verify`
  (`verify/mod.rs`, the `Float`/`FloatBlocked` loops), and by eight optimizer rows
  (`dce`, `peel`, `aggcopy`, `placefwd`, `branches`, …, `contains_key(name)`).
- Neither `IrOp::Bind` nor `NirOp::Bind` carries a declaration id (NIR ops carry no
  source location either), so a consumer at a bind can only recover "which
  declaration" from its position (pre-order ordinal of same-named binds) or from a
  new field on `Bind` (111 `IrOp::Bind {` and 186 `NirOp::Bind {` construction sites,
  `grep -rn`).
- The owner table rides the `.mfp` IR section (`ir/binary/mod.rs:encode_function`,
  `mfb spec architecture ir` §15 "a map from `RES` binding name"): a decoded package
  has no HIR to re-run the analysis, so the per-declaration identity must be
  serialized — a package-format change (version bump or an append-only trailer like
  plan-53's) and a spec change to §15 and `mfb spec architecture escape-analysis`
  ("per `RES` binding name").

Owner decision needed: which identity (positional ordinal among same-named binds in
pre-order, verified stable under the optimizer rows; or a declaration id on `Bind`),
and whether the `.mfp` owner table changes format or gains a trailer. With that
ruling the analysis half is mechanical: resolve identifiers through a scope stack in
`Analyzer.walk_statement` so `res_names`/`decl_depth`/`decl_order`/membership are per
declaration, and drop the `or_insert` first-declaration-wins lookups.
