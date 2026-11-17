# bug-1513: a `CASE` value that reads a record field (`CASE r.x`, `CASE 1, mkBox(5).v`) is lowered as an enum-member pattern and fails the build unlocated ("native code enum member 'r.x' does not resolve while lowering match")

> **Cause (coordinator, phase 38).** `builder_value_semantics/mod.rs:match_member_key` classifies a CASE pattern by NIR shape alone: every `MemberAccess` becomes an enum-member key, even when its target is a record value (`r.x`, `mkBox(5).v`). Fix: decide whether the target names an enum TYPE (resolver/type model) or a value, and treat the latter as an ordinary value pattern. STOP if the spec says CASE values must be literals.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; unlocated internal error)

Status: Fixed
Regression Test: `tests/rt-behavior/control-flow/case-value-member-read-rt` (`CASE r.x`, `CASE 1, r.x`, `CASE -100, mkBox(3).v` over an Integer scrutinee, plus a `Color.Red`/`Color.Green` enum match as the control; golden: what the `IF n = r.x` twin prints) and `src/codegen/builtins/tests/match_case_value_member.rs` (the same program builds on every `CodeTarget`)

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

## Fix (bs57)

STOP check first: `mfb spec language pattern-matching` does not require `CASE` values to be literals or constants. It says "A literal or record arm matches exactly when the scrutinee = the pattern", names a local value arm (`CASE lit`) and record-constructor arms (`CASE Sq[1.0]`), and its enum bullet says "the qualifier alone classifies the arm". So the doc's fix stands.

`match_member_key` now returns an enum key only when a `MemberAccess` target is a `Local` naming an enum TYPE (`is_enum_type`, the existing "scan `enum_members` for the type" predicate); any other member access (a record local, a call result) returns `None` and takes the ordinary value path. A real enum type whose member is missing still reports `enum member '...' does not resolve`. Both lowerings (`lower_match_compare`, `match_table.rs`) inherit it. The mirror `NirValue::Local(variant)` arm is untouched (the doc: not reproduced).

Measured: `-ncode` of the 25 `tests/rt-behavior` + `tests/byte-identity` fixtures that mention `ENUM` hash identically under the fixed compiler and `/tmp/main-dbg-target/release/mfb`, except the new fixture (main cannot build it). Spec: `language pattern-matching`. Existing goldens expected to move: none.

Existing test touched, with the four AGENTS.md answers. `src/codegen/builtins/tests/builder_refusals.rs:an_enum_pattern_must_name_an_enum_member` failed in the landing tier: its first half hand-builds `NirValue::MemberAccess { target: Const 1, member: "Red" }` and asserted the message `must name enum type`. (1) Written in 03b7b29fe4 (`git log -S"must name enum type" -- src`), a coverage commit pinning the builder's invariant refusals, with no bug behind it. (2) It protects that the builder refuses (does not panic on) a member read off a non-type and an unresolved member of an enum type. (3) Nothing else asserts the message (`grep -rn "must name enum type" src tests`: only that test and a comment in the new test). (4) This bug's own doc names that message as the wrong failure for a legitimate value arm (`CASE 1, mkBox(5).v`: "enum match pattern must name enum type"), and settles that only a qualifier naming an enum type is an enum arm; a member read off a constant is now a value read and is still refused, by field access (`field access target 'Integer' is not a record or variant`). Only that one assertion line changed; the second half (an unresolved member of the real enum `Color` still says `enum member 'Color.Purple' does not resolve`) passes unmodified. The `no_type_strings` guard (`declared_sites / codegen` budget 37) caught a second `ParameterType::declared(` in the first version of the fix; the fix reuses the one already there.
