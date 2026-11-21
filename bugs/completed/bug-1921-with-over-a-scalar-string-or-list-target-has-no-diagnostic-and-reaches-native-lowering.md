# bug-1921: `WITH` over a non-record data value (an `Integer`, a `String`, a `List`) has no diagnostic; in an argument position it reaches native lowering as an unlocated internal error

> **Cause (coordinator, phase 40).** `WITH` target typing in `ir/shape/expressions.rs` / `ir/verify/members.rs` yields `Unknown` for a non-record, non-resource target without a diagnostic, so `TYPE_UNKNOWN_VALUE` is the only report and native lowering later fails unlocated. Fix: report once at the `WITH` naming the target type; also covers bug-1762's resource target if it is the same branch (check; if 1762 is a separate branch leave it).

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostic missing; internal compiler error reaches the user)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/types/with-non-record-target-invalid
Found by: bug hunt 2026-11-11 (V)

`WITH value { field := expr }` is defined only for records ("creates a copy of a record
with the named fields replaced"). When `value` is a known non-record data value, nothing
says so:

- As a builtin argument (`io::print(toString(WITH x { b := 1 }))`) every check passes
  and the build dies in native lowering with
  `error: native code WITH target 'Integer' is not a record while lowering eval call io.print`.
  The message has no file, no line and no rule code. `String` and `List OF Integer`
  targets fail the same way.
- In a binding (`LET r2 = WITH x { b := 1b }`, `LET r AS Integer = WITH x { b := 1 }`)
  the only report is the cascade `TYPE_UNKNOWN_VALUE` "Initializer for binding `r2` does
  not have a known type". Nothing names the `WITH` or its target.

**Correct behavior:** a `WITH` whose target is not a record reports one located error at
the `WITH` (the `TYPE_FIELD_ACCESS_REQUIRES_RECORD` family a `.` read on a primitive
already gets, or a dedicated rule) naming the target type. No `TYPE_UNKNOWN_VALUE` cascade
follows, and no build reaches native lowering.

bug-1762 is the same missing check for a **resource** target (`WITH f { state := … }`,
`WITH h.handle { … }`). This bug is the data-target half: an `Integer`, `String` or
`List` is neither a record nor a resource, so a fix for bug-1762 that only refuses
resources leaves it open. One fix should cover both.

References:

- `mfb spec language types` §4.2: "`WITH value { field := expr, ... }` creates a copy of
  a record with the named fields replaced … Each name must be a field of the record".
- `.ai/codegen-invariants.md` (diagnostics): a user error must not surface as an internal
  lowering error. Also "Left unchecked in a type check means `Unknown`".
- bug-1762 (resource targets), bug-1491 (same "left unchecked" pattern on thread handle
  fields).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Project from `mfb init`, `src/main.mfb`:

```
IMPORT io

FUNC main AS Integer
  LET x = 5
  io::print(toString(WITH x { b := 1 }))
  RETURN 0
END FUNC
```

- Observed (build fails, exit 1, the whole output):
  `error: native code WITH target 'Integer' is not a record while lowering eval call io.print`
- Expected: one located `error[…]` at line 5 saying `WITH` needs a record and `x` is an
  `Integer`.

Same result for the other data targets (each measured):

| Target | Statement | Observed |
| --- | --- | --- |
| `LET s = "abc"` | `io::print(WITH s { length := 1 })` | `error: native code WITH target 'String' is not a record while lowering eval call io.print` |
| `LET l = [1, 2, 3]` | `io::print(toString(len(WITH l { x := 1 })))` | `error: native code WITH target 'List OF Integer' is not a record while lowering eval call io.print` |
| `LET x = 5` | `LET r2 = WITH x { b := 1b }` | only `TYPE_UNKNOWN_VALUE` "Initializer for binding `r2` does not have a known type." |
| `LET x = 5` | `LET r AS Integer = WITH x { b := 1 }` | only `TYPE_UNKNOWN_VALUE` "Initializer for binding `r` does not have a known type." |
| `LET l = [R[…]]` | `LET r2 = WITH l { b := 1b }` | only `TYPE_UNKNOWN_VALUE` |

Contrast cases that already work:

- `WITH p { z := 1 }` on a record without field `z` reports `TYPE_UNKNOWN_FIELD`.
- `WITH e { message := "x" }` on an `Error` reports `TYPE_READ_ONLY_RECORD_UPDATE`.
- When the binding's annotation disagrees with the target's type
  (`LET r AS R = WITH x { b := 1 }`), a `TYPE_BINDING_MISMATCH` appears beside the
  cascade. It names `Integer` versus `R` but still not the `WITH`.

## Root Cause

`src/ir/verify/values.rs:check_value_depth`, `IrValue::WithUpdate` arm. The read-only
checks (`is_opaque_builtin`, `Error`/`ErrorLoc`, `read_only_record_type`) and the per-field
checks run only when `self.record_fields(&base)` answers. A target that is a known data
type but not a record has no field set, so `record_fields` is `None`. The comment says
"Unanswered (an unresolved record) is left alone", and every field loop `continue`s. So
nothing is emitted for a target that is *known* not to be a record. The shape pass
(`src/ir/shape/expressions.rs:walk_expression`, `HirExpression::WithUpdate`) also only
asks `lower::with_update_field_type`, which returns `None` without reporting.

The value is then typed `Unknown`, which the binding checks report as `TYPE_UNKNOWN_VALUE`.
A builtin-argument position does not report it, so the `WithUpdate` reaches
`src/codegen/memory/value/builder_value_semantics/field_access.rs` /
`src/codegen/engine/control/builder_control/field_with.rs` (`"native code WITH target
'{type_}' is not a record"`).

## Goal

- Every `WITH` whose target type is known and is not a record (scalar, `String`,
  `AttributedString`, collection, enum, union, function) reports exactly one located error
  at the `WITH`, naming the target's type.
- No `TYPE_UNKNOWN_VALUE` cascade on the binding it initializes.
- No program reaches native lowering with a non-record `WITH` target.

### Non-goals (must NOT change)

- A target whose type is genuinely unresolved (an earlier error) stays silent, as today.
- Record, generic-record and union-member-record `WITH` keeps working (measured: nested,
  generic `Box OF String`, `MATCH`-extracted union member, map-extracted record, inline
  `TRAP` on a raising field expression all correct).
- `resource.state = WITH resource.state { … }` stays legal.

## Blast Radius

- `src/ir/verify/values.rs:check_value_depth` (`WithUpdate`) is the fix site.
- bug-1762 (resource targets) shares the fix site. Fixing both together avoids two
  near-identical rules.
- `src/ir/verify/members.rs` already has the `.`-read version of this rule
  (`TYPE_FIELD_ACCESS_REQUIRES_RECORD`). Reuse its classification rather than writing a
  second one.

## Resolution

Fixed (bug-staging-59, agent B).

bug-1762's resource target and this bug's data targets are the same branch: the `IrValue::WithUpdate`
arm of `src/ir/verify/values.rs:check_value_depth` (bug-1762 added the resource arm there) plus the
shape typing seam `src/ir/shape/calls.rs:with_update_typed`. The data arm reuses the classifier of
bug-1969, `fieldless_class` (via `fieldless_reason`), so a `WITH` and a `.` read never disagree on
what a record is; it reports `TYPE_FIELD_ACCESS_REQUIRES_RECORD` ("`WITH` requires a record value,
got `Integer`.") once at the `WITH`. `with_update_typed` now treats every KNOWN non-record type as
typed (unresolved stays silent), and `src/ir/verify/env.rs:infer_type_depth` gives a `WITH` over a
fieldless target no value type, so the binding, annotated binding and argument it feeds get no
`TYPE_UNKNOWN_VALUE`, `TYPE_BINDING_MISMATCH` or `(Unknown)` mismatch. bug-1762 itself was already
fixed (completed) and its tests are untouched; bug-2001 is the same defect (status.md: "2001 =
1921") and is closed by this fix.

Existing test expected to change: `ir::shape::tests::with_update_typing::
a_with_on_a_value_that_is_no_nominal_leaves_the_binding_untyped` pins the shape pass's cascade as the
sole report of `LET q = WITH 5 { x := 1 }`; it is the behaviour bug-2001 names as the gap (not edited,
reported).

Regression test: `tests/syntax/types/with-non-record-target-invalid`.
