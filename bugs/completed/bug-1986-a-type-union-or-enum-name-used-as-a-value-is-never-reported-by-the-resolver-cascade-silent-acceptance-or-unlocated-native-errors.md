# bug-1986: a TYPE, UNION or ENUM name used as a value (`LET c = Color`, `takes(Color)`, `MATCH Color`, `IF Color = Color.Red`) is never reported by the resolver — a `LET` gets only the `TYPE_UNKNOWN_VALUE` cascade, a bare `Color` statement builds and runs, and an argument, scrutinee or operand position fails with an unlocated native error

> **Cause (coordinator, phase 40).** A bare TYPE/UNION/ENUM name in value position resolves to an untyped local named after the type (resolver identifier path in `src/resolver/resolution/`), so nothing reports and later passes see `Unknown`. Fix at the resolver identifier path: report once at the identifier that the name is a TYPE/UNION/ENUM, not a value (rule per kind), in all positions. Sibling of 1893 (called form) — share the 'name denotes a type' lookup helper rather than two copies.

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; unlocated internal errors; cascading diagnostics)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/scope/type-name-as-value-invalid

Found by: bug hunt 2026-11-11 (f8)

`mfb spec language types` §4.5 says enum members "are addressed as EnumType.Member … The `.`
token is used for both enum member access and record field access. `EnumType.Member` is
resolved from a type name on the left; `value.field` is resolved from a value expression on the
left." A type name is therefore not a value, yet the resolver accepts a bare TYPE, UNION or
ENUM name anywhere a value is expected and leaves it as an untyped local named after the type.
What the program then gets depends on the position:

1. `LET c = Color` / `LET s = Shape` / `LET t = Circle` / `LET c AS Color = Color` — only the
   cascade `TYPE_UNKNOWN_VALUE` "Initializer for binding `c` does not have a known type" (and
   further `(Unknown)` mismatches downstream, e.g. `q.Red`, `toString(r)`); no diagnostic says
   that `Color` is a type.
2. `Color` alone as an expression statement — **accepted**; the program builds and runs.
3. `takes(Color)` as a call argument — the bare, unlocated line `error: native code local
   'Color' does not resolve while lowering eval call io.print`, exit 1.
4. `MATCH Color` as a scrutinee — `error: native plan has no storage class for type
   'Unknown'`, unlocated.
5. `IF Color = Color.Red THEN` — `error: native code local 'Color' does not resolve while
   lowering if`, unlocated.

bug-1893 covers the same name *called* (`P(1)`); this is the bare, un-called name, which takes
the identifier path rather than the callable path.

**The single correct behavior a fix produces:** every position reports one located error at
the identifier — "`Color` is an ENUM, not a value; write `Color.Member`" (and "`Circle` is a
TYPE, not a value; write `Circle[...]`", "`Shape` is a UNION, not a value") — and nothing
reaches the IR shape pass or native lowering.

References:

- `./mfb spec language types` §4.5 — `EnumType.Member` is "resolved from a type name on the
  left"; a type name is not a value expression.
- `./mfb spec language modules-and-packages` — names resolve by kind; an undeclared identifier
  is `SYMBOL_UNKNOWN_IDENTIFIER`.
- `bugs/bug-1893-calling-a-type-or-enum-name-with-parentheses-has-no-diagnostic.md` — the
  called-name sibling.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; repo HEAD
at the time of writing 57f6705b0e). Shared preamble (`/tmp/bughunt/unions/tv1..tv8`):

```
IMPORT io
TYPE Circle
  r AS Float
END TYPE
UNION Shape
  Circle
END UNION
ENUM Color
  Red, Green
END ENUM
FUNC takes(n AS Integer) AS Integer
  RETURN n
END FUNC
```

| `main` body | Observed | Expected |
| --- | --- | --- |
| `LET c = Color` (tv1; tv2 `Shape`, tv3 `Circle`, tv7 `LET c AS Color = Color` identical) | `./src/main.mfb:15 error[2-203-0043 TYPE_UNKNOWN_VALUE]: value type could not be determined` / `Initializer for binding `c` does not have a known type.` | one located error naming `Color` as an ENUM used as a value |
| `Color` as a statement, then `io::print("x")` (tv6) | builds; prints `x`; exit 0 | located error; exit 1 |
| `io::print(toString(takes(Color)))` (tv4) | `error: native code local 'Color' does not resolve while lowering eval call io.print` (whole output) | located error |
| `MATCH Color` / `CASE Color.Red` / `CASE ELSE` (tv5) | `error: native plan has no storage class for type 'Unknown'` | located error |
| `IF Color = Color.Red THEN` (tv8) | `error: native code local 'Color' does not resolve while lowering if` | located error |

Contrast (same HEAD): `LET q = undefinedName` is `SYMBOL_UNKNOWN_IDENTIFIER` "Identifier
`undefinedName` is not declared in this scope." at line 6 (tv10); `LET x = 1` then a bare `x`
statement builds (tv9) — a bare *value* statement is legal, so case 2 is not a parser matter;
`Color.Red` resolves and `toString(Color.Red)` prints `Red`.

## Root Cause

`src/resolver/resolution/body.rs:resolve_identifier` reports `SYMBOL_UNKNOWN_IDENTIFIER` only
when the name is not a local, not `top_level_visible_in_file`, not a visible function and not
a general builtin. `src/resolver/mod.rs:top_level_visible_in_file` consults `self.top_levels`,
which holds every top-level symbol including TYPE, UNION and ENUM declarations (it is the same
table that yields `SYMBOL_DUPLICATE_TOP_LEVEL` "Top-level symbol `Dup` was already declared"
for a TYPE/UNION name clash), so a type name passes the check and is left as
`HirExpression::Identifier("Color")`. No later pass owns the mistake: the IR shape pass types
the identifier as `Unknown` (the `TYPE_UNKNOWN_VALUE` cascade of case 1,
`src/ir/shape/...` "Initializer for binding … does not have a known type"), an expression
statement of an `Unknown` local is dropped (case 2), and native lowering fails looking up the
nonexistent local (`src/codegen/engine/value/builder_values/lower_inner.rs` "native code local
'{name}' does not resolve", cases 3 and 5) or planning a storage class for `Unknown`
(`src/target/shared/plan/lower.rs`, case 4).

## Goal

- Each of tv1–tv8 reports exactly one located error at the identifier that names the
  declaration kind and the value form to write.

### Non-goals (must NOT change)

- `Color.Red`, `Circle[...]`, `shapes::Color.Red`, a type name in `AS` position, a type name
  as a template argument, `SIZEOF Name`, and `TYPE_CONSTRUCTOR_REQUIRES_RECORD` for
  `Shape[1.0]` are unchanged.
- bug-1893's called form keeps its own fix; both may share the new rule.

## Blast Radius

- `src/resolver/resolution/body.rs:resolve_identifier` — fixed by this bug (a name found in
  `top_levels` whose symbol kind is a type/union/enum is the new error, before the "visible"
  short-circuit).
- `src/resolver/resolution/body.rs:resolve_callable` — same table, same gap, bug-1893's site;
  share the message.
- `src/resolver/resolution/body.rs` the `HirExpression::MemberAccess`/enum-member path that
  needs `Color` as the left operand — unaffected: it resolves the qualified spelling as one
  name and never calls `resolve_identifier` on the bare left side (verified by `Color.Red`
  continuing to work).

## Fix Design

Add `SYMBOL_TYPE_NAME_AS_VALUE` (registry row; message "`{name}` is a {TYPE|UNION|ENUM}, not a
value; write `{hint}`") and report it in `resolve_identifier` when `self.top_levels[name]`
is a type-kind symbol. Rejected: catching it in the shape pass — by then the position-specific
cascades have already fired and the bare-statement case has been dropped.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the fixtures (tv1–tv8); confirm the observed matrix.

Acceptance: fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Registry rule, resolver check, spec sentence in `modules-and-packages` (name kinds).

Acceptance: tv1–tv8 each report the one located error; tv9/tv10 unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Syntax tier, registry sweep.

Acceptance: green; no golden delta outside the new fixtures and registry.
Commit: —

## Validation Plan

- Regression test(s): the fixtures above.
- Runtime proof: `mfb build -q /tmp/bughunt/unions/tv6` exits 1.
- Doc sync: registry row and one spec sentence.
- Landing gate: `scripts/test-accept.sh` syntax tier plus the registry citation sweep.
- Full tier: the scheduled background run.

## Open Decisions

- Reuse `SYMBOL_UNKNOWN_IDENTIFIER` with a kind-aware message vs. a new rule — recommended:
  new rule, so the hint (`Color.Member` / `Circle[...]`) is a stable, testable contract.

## Summary

One missing kind check in the resolver's identifier path; the risk is only in not disturbing
the qualified `Type.Member` resolution that legitimately sees the type name on the left.

## Resolution

Fixed (bug-staging-59, agent B), one fix shared with bug-1893.

`src/resolver/mod.rs:visible_type_kind` is the one lookup "this name denotes a type": a
visible top-level `TYPE`/`UNION`/`ENUM`/`RESOURCE` declaration (kind recorded in the new
`type_kinds` table beside `top_levels`), or a package-qualified type of an imported package
under any import binding (`s::Color` under `IMPORT shapes AS s`; the kind comes from the package
type table, `src/resolver/packages.rs:install_package_type_names`). The identifier path,
`src/resolver/resolution/body.rs:resolve_identifier` -> `report_type_name_as_value`, reports
`SYMBOL_TYPE_NAME_AS_VALUE` (new rule `2-201-0025`, the open decision's recommendation) once at the
identifier, in every position, because the resolver is the first place that sees the name; a local
of that spelling shadows it. Nothing reaches shape or lowering, so the position-specific cascades
(`TYPE_UNKNOWN_VALUE`, `(Unknown)` mismatch, the three unlocated native errors) never form.

One position takes a type name and is exempt: a `CASE` pattern naming a payload-less union variant
(`CASE Quit`, `CASE json::JsonNull`; `examples/water`, `examples/dungeon`, `examples/weather` use it,
and `resolve_case_pattern` keeps it a pattern). The first version of the fix rejected it; the
`-ast -ir` build of those three examples caught it.

Regression test: `tests/syntax/scope/type-name-as-value-invalid` (LET with and without annotation,
each kind, bare statement, call argument, MATCH scrutinee, IF operand; the valid contrasts include
a bare variant `CASE`). Spec: `mfb spec language types` §4.5, `mfb spec diagnostics rule-codes`.
Existing goldens expected to move: none (checked: every golden carrying a type-related
diagnostic was re-run with `scripts/test-accept.sh`, see the final report).
