# bug-1781: a `RES f` anywhere in a function makes every other binding named `f` in that function — in a sibling `IF` block, before or after — fail with `TYPE_RES_REQUIRES_RESOURCE`

> **Cause (coordinator, phase 29).** Rule: whether a binding is declared `RES` is that binding's own marker, not a property of its NAME in the function.
> Place: `src/ir/verify/ops.rs`, the `IrOp::Bind` arm: `is_res_declared = self.current_owners.borrow().contains(name)` where `current_owners` is `function.resource_owners.keys()` seeded in `ir/verify/mod.rs:collect_diagnostics_with`; so any `RES f` in the function makes every `LET f` look marked. The lowered binding already carries its marker (`IrBinding::resource`, `ir/types.rs`; the local `Bind` path just does not consult it).
> Fix: `check_res_marker` receives the Bind's OWN marker. Do NOT attempt declaration identity for `resource_owners` itself (bug-1960 is the stopped, package-format-level version of that); only the marker check changes here. If the Bind op carries no marker, add it where the Bind is lowered, not a name lookup.
> Deletes: the name-keyed `is_res_declared` lookup for locals.

Last updated: 2026-11-15
Effort: small (<1h)
Severity: MED
Class: Correctness (a valid program is rejected; false diagnostic)

Status: Fixed (bug-staging-48, agent B)
Regression Test: tests/syntax/resources/res-and-let-same-name-sibling-blocks-valid and tests/syntax/resources/res-and-let-same-name-sibling-blocks-reversed-valid (both orders build); tests/rt-behavior/resources/res-and-let-same-name-sibling-blocks-rt (both orders run, the `RES` closes per iteration); unit tests `a_let_beside_a_same_named_res_in_a_sibling_block_is_a_let`, `the_binds_own_marker_still_carries_both_res_rules` (ir/verify/tests/res_marker_positions.rs), `decoded_binds_get_their_res_marker_from_the_owner_table` (ir/tests/binary_repr_tests.rs)

Found by: bug hunt 2026-11-11 (O)

The `RES`-marker check for a local binding decides "was this binding declared `RES`?" by
looking the binding's **name** up in a per-function set, not by looking at the binding
itself. So once one block of a function declares `RES f = fs::open(...)`, a `LET f = 42` in
a *different*, non-overlapping block of the same function is reported as
`binding `f` is declared `RES` but `Integer` is not a resource type; use `LET`/`MUT`.` —
although it was written with `LET`, and although the spec says nested blocks clone the local
set so the two `f`s never meet. The order does not matter (the `LET` first, the `RES` later,
is rejected too). Renaming one of them is the only workaround, and the message tells the user
to do something they already did.

**The single correct behavior a fix produces:** the marker check reads the marker of the
binding being checked; same-named bindings in disjoint scopes are independent, exactly as two
`LET f`s in sibling blocks already are.

References:

- `mfb spec language bindings-and-scope` "Nested blocks clone the local set": "Bindings
  introduced inside such a block therefore do **not** leak out to following sibling
  statements."
- `mfb spec language resource-management` (the `RES` marker rule): "`RES` on a type that is
  provably not a resource is `TYPE_RES_REQUIRES_RESOURCE`" — the rule is about the marker
  written on *that* binding.

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64), project
from `mfb init`:

```
IMPORT io
IMPORT fs

FUNC main(args AS List OF String) AS Nothing
  IF len(args) > 5 THEN
    RES f = fs::open("/tmp/nonexistent_mfb_probe.txt", "r")
    io::print(fs::readAll(f))
  ELSE
    LET f = 42
    io::print(toString(f))
  END IF
END FUNC
```

- Observed:
  ```
  ./src/main.mfb:9 error[2-203-0083 TYPE_RES_REQUIRES_RESOURCE]: RES binds only resource types
                 binding `f` is declared `RES` but `Integer` is not a resource type; use `LET`/`MUT`.
  ```
- Expected: builds; prints `42`.

Reversed order, sequential sibling `IF` blocks (`LET f = 42` in the first `IF`, `RES f =
fs::open(...)` in a later `IF`): the same error is reported at the `LET` (line 6). Found while
writing a leak-sweep probe whose branches reused `b`/`f` as scratch names: ten unrelated
`LET b` / `LET f` bindings (a `datetime::DateTime`, a `net::Url`, a `Float`, a `List OF
Byte`, …) were all rejected because one branch had `RES bh = fs::open(...)`.

Contrast cases that work: two `LET f` in sibling blocks (builds); `RES f` and `LET g` (builds);
`RES f` in `main` and `LET f` in another function (builds — the set is per function).

## Root Cause

`src/ir/verify/mod.rs` (the per-function setup around `env.current_owners.replace(
function.resource_owners.keys().cloned().collect())`) seeds `current_owners` with the **names**
of every `RES` owner the function has anywhere (`IrFunction::resource_owners`, built by
`src/ir/lower/decls.rs` via `resource_escape::analyze_function_with`). Then
`src/ir/verify/ops.rs` (the `IrOp::Bind` arm) computes
`let is_res_declared = self.current_owners.borrow().contains(name.as_str());` and hands it to
`check_res_marker` as `marked`. A `LET f` therefore reads as `marked` whenever any `RES f`
exists in the function. The binding's own marker is already available on the lowered binding
(`IrBinding::resource`, `src/ir/types.rs`, "the only record of the marker `ir::verify` holds");
the local-bind path just does not consult it.

## Goal

- The repro and its reversed-order variant build; a genuine `RES n AS Integer = 1` still
  reports `TYPE_RES_REQUIRES_RESOURCE`.

### Non-goals (must NOT change)

- `TYPE_RESOURCE_REQUIRES_RES` (the other half), the `STATE`-clause rules, the resource-escape
  analysis that `resource_owners` feeds.

## Blast Radius

- `src/ir/verify/ops.rs` `IrOp::Bind` — fixed by this bug.
- Other readers of `current_owners` (`src/ir/verify/resources/*`, cleanup/return-order checks)
  — audit for the same name-keyed assumption; a `LET f` after a `RES f` in a sibling block may
  also be treated as an owner for cleanup-ordering diagnostics. Not observed (the build stops at
  the false error first).

## Fix Design

Derive `marked` for a local bind from the bind's own marker (thread `IrBinding::resource` or an
equivalent flag through the `IrOp::Bind` lowering) instead of `current_owners.contains(name)`.
Rejected: keying `current_owners` by name plus block depth — fragile, and the per-binding flag
already exists.

## Phases

### Phase 1 — failing test

- [x] Add the syntax fixture (valid) above and its reversed-order sibling (and an rt-behavior one).

Commit: —

### Phase 2 — the fix

- [x] Use the bind's own marker in `src/ir/verify/ops.rs`; audit the other `current_owners`
      readers (there were none: the `Bind` arm was its only reader, so the field is deleted).

Commit: —

### Phase 3 — validation

- [x] `ir::` / `binary_repr` unit tests; the new fixtures under test-accept.

Commit: —

## Validation Plan

- Regression test: the two fixtures.
- Runtime proof: the repro prints `42`.
- Doc sync: none expected (the spec already states the correct rule).

## Summary

A one-line predicate reads a per-function name set where a per-binding flag was meant; the risk
is only in whether other verifier checks share the same name-keyed shortcut.

## Resolution

- `IrOp::Bind` gained `resource: bool`, the binding's own `RES` marker. Lowering sets it
  from `HirStatement::Let::resource` (`ir/lower/statement.rs`, including the inline-`TRAP`
  bind target `InlineTrapTarget::Bind`); every synthesized bind is `false`. Like
  `IrBinding::resource`, it is not in the IR JSON or the `.mfp`.
- `ir/verify/ops.rs` (`IrOp::Bind` arm) hands `check_res_marker` the bind's own marker. The
  name-keyed `current_owners` set (its only reader) is deleted.
- Measured during the fix: the merged-project verifier (`verify_semantics`, source
  functions and decoded package functions together, `source_path` false) also runs this
  check, so a path switch could not work. A decoded bind gets its marker back in
  `ir/binary/mod.rs:restore_bind_markers`, from the one record the format has: the
  function's owner table. The table is keyed by name, so a PACKAGE holding the repro still
  fails in its consumers: filed as bug-2110 (package-format decision, bug-1960 class).
- The verifier's hand-built unit fixtures spell `RES` as the format does (owner-table
  membership); `ir/verify/tests/mod.rs` now reads them through `restore_bind_markers`
  (`as_decoded`) at every entry point. No test assertion changed. Without it six tests
  failed (`rejects_res_on_enum`, `rejects_res_on_record`, `rejects_res_on_data_union`,
  `rejects_res_on_non_resource`, `res_on_a_non_resource_is_still_the_res_rule`,
  `accepts_res_bind_of_a_collection_element`): their bindings read as unmarked.
- Spec: `language bindings-and-scope` (the rule judges the keyword on that binding),
  `architecture ir` §15 (the per-bind marker), `package ir-section` (decoder restoration).

### Goldens expected to move

None (prediction, not measured: no gate was run). The new field is not serialized to the `.ir` JSON or the `.mfp`, and every program
that built before builds the same IR: a source `Bind` is marked exactly when its name was
in the owner table, except for a same-named binding in a sibling block, which did not
build before.
