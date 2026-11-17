# bug-1513: a `CASE` value that reads a record field (`CASE r.x`, `CASE 1, mkBox(5).v`) is lowered as an enum-member pattern and fails the build unlocated ("native code enum member 'r.x' does not resolve while lowering match")

> **Cause (coordinator, phase 38).** `builder_value_semantics/mod.rs:match_member_key` classifies a CASE pattern by NIR shape alone: every `MemberAccess` becomes an enum-member key, even when its target is a record value (`r.x`, `mkBox(5).v`). Fix: decide whether the target names an enum TYPE (resolver/type model) or a value, and treat the latter as an ordinary value pattern. STOP if the spec says CASE values must be literals.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Open
Regression Test: (proposed) tests/rt-behavior/control-flow/case-value-member-read-rt (`CASE r.x`, `CASE 1, r.x`, `CASE 1, mkBox(5).v` over an Integer scrutinee; golden: the `IF n = r.x` twin)

Found by: bug hunt 2026-11-11 (a5)

The checker accepts a computed `CASE` value, and a local works (`LET y = r.x` /
`CASE y` matches). But a value whose outermost node is a member read is taken by native
lowering to be an enum member `Type.Member`, so `CASE r.x` over an `Integer` scrutinee stops
the build with `error: native code enum member 'r.x' does not resolve while lowering match`,
and a member read off a call (`CASE 1, mkBox(5).v`) with `error: native code enum match
pattern must name enum type while lowering match` — no file, no line.

**The single correct behavior a fix produces:** a member-access `CASE` value is an enum
member pattern only when its target names an enum type (`Color.Red`); otherwise it is a value
compared with `=`, so the programs below print what `IF n = r.x` prints (`field`).

References:

- `mfb spec language pattern-matching`: "Enum matches use qualified enum member patterns such
  as Color.Red. An enum case parses as a member-access literal"; "A literal or record arm
  matches exactly when the scrutinee = the pattern."
- Computed values are accepted by the checker today (bug-1507 Open Decisions); if the
  decision is to reject them, this must become a located diagnostic instead.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64),
`/tmp/bughunt/walkers/c/e1`:

```
IMPORT io
TYPE R
  x AS Integer
END TYPE
FUNC main() AS Nothing
  LET r = R[3]
  LET n = 3
  MATCH n
    CASE r.x : io::print("field")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed (exit 1): `error: native code enum member 'r.x' does not resolve while lowering match`
- Expected: builds; prints `field`.

`CASE 1, r.x` (`/tmp/bughunt/walkers/c/e2`) — same error.
`CASE -100, mkBox(5).v` with `FUNC mkBox OF T(x AS T) AS Box OF T` (`/tmp/bughunt/walkers/m/oneof_gentype`) —
`error: native code enum match pattern must name enum type while lowering match`.

Contrast (`/tmp/bughunt/walkers/c/e3`, builds and prints `field` / `local`):
`IF n = r.x THEN io::print("field")`, and `LET y = r.x` / `CASE y : io::print("local")`.
`CASE 0 + mkBox(5).v` (`/tmp/bughunt/walkers/m/literal_gentype`) builds and compares by value
(prints `else` for `n = 3`, correct).

## Root Cause

`src/codegen/memory/value/builder_value_semantics/mod.rs:CodeBuilder::match_member_key`, used
by both MATCH lowerings (the compare chain `lower_match_compare` and
`engine/control/builder_control/match_table.rs`), classifies a pattern by its NIR shape
alone: every `NirValue::MemberAccess` is an enum member — `Err("enum match pattern must name
enum type")` unless the target is a `Local`, and then a lookup of
`(declared(target_name), member)` in `type_model.enum_members`, which fails for a local
record `r`. It never asks whether the target is an enum *type name* or a value. The checker
and IR treat the same node as an ordinary value (the IR verifier passes it).

The `NirValue::Local(variant)` arm has the mirror-image shape: a local whose name equals a
union variant's type name would be read as that variant's tag (not reproduced).

## Goal

- The three programs build at `-O0..-O3` and compare by value.

### Non-goals (must NOT change)

- `CASE Color.Red` and bare/qualified union-member arms keep their ordinal/tag lowering.

## Blast Radius

- `match_member_key` — fixed by this bug (both call sites inherit the fix).

## Fix Design

Return `Some(Enum)` only when the `MemberAccess` target is a `Local` that is not a bound local
and names an enum type in `type_model` (or, better, when the scrutinee's type is that enum);
otherwise return `None` so the value path compares it.

## Summary

A classification fix in one function.
