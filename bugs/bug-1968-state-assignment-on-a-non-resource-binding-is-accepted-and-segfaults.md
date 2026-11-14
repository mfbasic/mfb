# bug-1968: `x.state = v` on a non-resource binding (Integer, record, String, List, parameter) has no diagnostic, builds, and the program writes through the value as if it were a resource handle — SIGSEGV at run time

> **Cause (coordinator, phase 26).** Rule: spec §15 and the grammar's `assignStmt`: `x.state = v` replaces a RES binding's STATE payload, and a STATE on a non-resource host is `TYPE_STATE_REQUIRES_RESOURCE`.
> Place: `src/ir/verify/ops.rs`, the `IrOp::StateAssign` arm: it only reports `TYPE_STATE_INVALID` when the target IS a resource without STATE, and checks the value only when a STATE is declared; a target that is not a resource at all passes both branches untouched. (`src/ir/shape/statements.rs` `HirStatement::StateAssign` already checks the target is a local and has the declared types, if a located shape diagnostic is cleaner.)
> Fix: the first question of that arm is "is the target a resource (or resource union)?"; if not, one located `TYPE_STATE_REQUIRES_RESOURCE` (the doc's own proposal; spec §15 names it) and no executable. Valid `RES` assignments and the existing stateless-resource `TYPE_STATE_INVALID` are unchanged.
> Deletes: nothing; the new check replaces the implicit "not a resource, so nothing to say" fall-through.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: HIGH
Class: Memory-safety (invalid program accepted; wild write at run time)

Status: Open
Regression Test: (proposed) tests/syntax/resources/state-assign-on-non-resource-invalid — the programs below, golden: one located `TYPE_STATE_REQUIRES_RESOURCE` (or the rule the owner picks) per `.state =` line, no executable written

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
