# bug-1968: `x.state = v` on a non-resource binding (Integer, record, String, List, parameter) has no diagnostic, builds, and the program writes through the value as if it were a resource handle — SIGSEGV at run time

> **Cause (coordinator, phase 26).** Rule: spec §15 and the grammar's `assignStmt`: `x.state = v` replaces a RES binding's STATE payload, and a STATE on a non-resource host is `TYPE_STATE_REQUIRES_RESOURCE`.
> Place: `src/ir/verify/ops.rs`, the `IrOp::StateAssign` arm: it only reports `TYPE_STATE_INVALID` when the target IS a resource without STATE, and checks the value only when a STATE is declared; a target that is not a resource at all passes both branches untouched. (`src/ir/shape/statements.rs` `HirStatement::StateAssign` already checks the target is a local and has the declared types, if a located shape diagnostic is cleaner.)
> Fix: the first question of that arm is "is the target a resource (or resource union)?"; if not, one located `TYPE_STATE_REQUIRES_RESOURCE` (the doc's own proposal; spec §15 names it) and no executable. Valid `RES` assignments and the existing stateless-resource `TYPE_STATE_INVALID` are unchanged.
> Deletes: nothing; the new check replaces the implicit "not a resource, so nothing to say" fall-through.

Last updated: 2026-11-14
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety (invalid program accepted; wild write at run time)

Status: Fixed (bug-staging-45, phase 26)
Regression Test: tests/syntax/resources/state-assign-on-non-resource-invalid (one located `TYPE_STATE_REQUIRES_RESOURCE` per `.state =` line on data, no executable); `ir::verify::tests::declarations_and_resource_states::rejects_state_assign_on_a_data_local`

Found by: bug hunt 2026-11-11 (g4)

The grammar's `assignStmt` admits `ident "." "state" "=" expr`, and the spec says these
"are the only member-target assignments — they replace a RES binding's STATE payload".
`mfb spec language resource-management` §15 ("A `LET` or `MUT` binding never declares a
resource either") makes a `STATE` on a non-resource host `TYPE_STATE_REQUIRES_RESOURCE`.
But when the target of `.state =` is an ordinary value — a `LET n = 4`, a record, a `MUT`
String or List, an `Integer` parameter — no checker rejects it. The build succeeds and the
native code stores the value into "the state slot" of whatever the binding holds. For an
`Integer` the binding's bits are used as a pointer and the program dies with SIGSEGV; for a
heap value (record, String, List) it silently writes into or beside that object (the runs
below exit 0, which means memory is being overwritten without a visible symptom — guess as to
what is overwritten; not measured).

**The single correct behavior a fix produces:** `x.state = v` (and `x.state.f = v`) whose
target is not a resource is a located compile error and no executable is written. Valid
resource state assignments are unchanged.

References:

- `./mfb spec language grammar` — `assignStmt`: "`ident.state` / `ident.state.field` are the only
  member-target assignments — they replace a RES binding's STATE payload (§15)".
- `./mfb spec language resource-management` §15.4–15.5 — `s.state` read/update is defined for a
  resource carrying `STATE T`; "A `LET` or `MUT` binding never declares a resource".

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; same at `-O0`).

```
IMPORT io
FUNC main() AS Nothing
  LET n = 4
  n.state = 7
  io::print(toString(n))
END FUNC
```

- Observed: build exit 0 (no diagnostic); running the executable: `Segmentation fault: 11`
  (exit 139).
- Expected: build fails with a located error on line 4 (the target `n` is an `Integer`, not a
  resource).

Other targets, same HEAD (all build with no diagnostic):

| `.state =` target | run result |
| --- | --- |
| `LET n = 4` then `n.state = R[2]` | SIGSEGV (139) |
| parameter `p AS Integer`, `p.state = 9` | SIGSEGV (139) |
| `LET r = R[1]` (record), `r.state = "anything"` | prints `1`, exit 0 |
| `MUT m = "s"`, `m.state = 1.5` | prints `s`, exit 0 |
| `MUT xs = [1, 2, 3]`, `xs.state = 77` | prints `3`, exit 0 |

Contrast: the field form `r.state.zz = 3` on the record is rejected (`TYPE_UNKNOWN_FIELD`), and
`RES f = fs::open(…)` then `f.state = 5` is rejected (`TYPE_STATE_INVALID: `f` has no STATE to
assign`). Only the whole-state form on a non-resource slips through.

Found by hand-probing the grammar productions the fuzzer under `/tmp/bughunt/gfuzz/` does not
generate; programs `/tmp/bughunt/gfuzz/h/st2.mfb`, `st4.mfb`..`st9.mfb`.

## Root Cause

`src/ir/verify/ops.rs` (the `IrOp::StateAssign` arm of the op checker) only reports when the
target local's type has no STATE **and** `is_resource_or_resource_union(...)` is true, and
otherwise checks the value against a declared `STATE T`. A non-resource local has no state and
is not a resource, so neither branch fires and the op is accepted. The read-side twin in
`src/ir/verify/members.rs` (`member == "state"`) has the same resource-only guard but falls
through to the general field rule, which is why `r.state.zz` and reads of `n.state` are caught.
The lowering then emits the state store against the binding's value as a handle pointer.

## Goal

- Each program above fails to build with one located diagnostic at the `.state =` line.

### Non-goals (must NOT change)

- `s.state = …` / `s.state.f = …` on a `RES` binding with `STATE T`, and the existing
  `TYPE_STATE_INVALID` for a stateless resource.

## Blast Radius

- `src/ir/verify/ops.rs` `IrOp::StateAssign` — fixed by this bug.
- Any shape-level (`src/ir/shape/`) handling of the `.state` assign target should reject the
  same case so the diagnostic is located from the source path (not the bare merged gate).

## Fix

The Cause note held. The `IrOp::StateAssign` arm of `src/ir/verify/ops.rs:check_ops`
now asks first whether the target is a resource: a target whose type
`state_host_is_data` (the same "positively known to be data" test every STATE-host rule
uses) reports one `TYPE_STATE_REQUIRES_RESOURCE` ("`n` holds `Integer`, which is not a
resource; only a `RES` binding has a STATE to assign.") at the statement's line and stops.
A stateless resource keeps `TYPE_STATE_INVALID`; a stateful one is unchanged.

The field form `n.state.pos = 1` reads `n.state` inside its `WITH` update, which the
general field rule reported as `TYPE_FIELD_ACCESS_REQUIRES_RECORD` a second time. The
"inside a state assignment" flag (`checking_state_assign`) now carries the assignment's
target name, and `src/ir/verify/members.rs:check_member_access` leaves a `.state` read of
THAT target to the assign path when it holds data. Any other `.state` read in the value is
still held to the field rule (fixture line 37, `g.state.pos = r.state`, still reports
`TYPE_UNKNOWN_FIELD`). The existing suppression for a stateless resource is unchanged
(it tests "inside a state assignment" as before).

RED: `scripts/test-accept.sh /tmp/bs45a/mfb-base2 … state-assign-on-non-resource-invalid`
mismatches (base: only lines 25 `TYPE_FIELD_ACCESS_REQUIRES_RECORD`, 33 and 37). GREEN
with the fixed compiler. The existing unit test `state_assign_on_data_local_skipped`
asserts only that no `TYPE_STATE_INVALID` is reported there; it still holds unedited.

Goldens expected to move: none. Measured: `-ir` output and diagnostics of the 57 fixtures
under `tests/` and `examples/` whose source holds a `x.state =` / `x.state.f =` statement
are byte-identical between the base and fixed compilers except the new fixture
(`/tmp/bs45a/irdiff.sh`).
