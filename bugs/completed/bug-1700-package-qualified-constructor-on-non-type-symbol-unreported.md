# bug-1700: `pkg::Name[...]` where `Name` is an exported binding/function, or a type the package does not export, is not reported as such — a `LET` sees only `TYPE_UNKNOWN_VALUE`, and a direct use (`io::print(pkg::Names[1])`) reaches native lowering as an unlocated internal error

> **Cause (coordinator, phase 40).** `pkg::Name[...]` resolves because the package exports `Name` (as a binding/function) and the type checker leaves the constructor `Unknown` without a report; non-exported types are accepted by the resolver the same way. Fix at the package-qualified constructor resolution: require an exported record type, reporting `SYMBOL_UNKNOWN_TYPE` / `TYPE_CONSTRUCTOR_REQUIRES_RECORD` / the 'does not export' wording as in the bug. Same family as 1986/1893.

Last updated: 2026-11-21
Effort: small (<1h)
Severity: MED
Class: Correctness (diagnostic missing; internal error reaches the user; in-project twin is located)

Status: Fixed (bug-staging-59, agent B)
Regression Test: tests/syntax/packages/qualified-constructor-non-type-invalid

Found by: bug hunt 2026-11-11 (K)

In-project, writing a non-type name in record-constructor position is a located
`SYMBOL_UNKNOWN_TYPE` ("Type `answer` is not a built-in or top-level project type."). The
same mistake against an imported package — `shapes::Names[1]`, `shapes::answer[]`,
`shapes::counter[x := 1]`, `shapes::Pi[]` — resolves (the resolver only asks "does the package
export `Names`?", and it does, as a binding), the type checker leaves the constructor
`Unknown`, and:

- bound with `LET`, the only report is `TYPE_UNKNOWN_VALUE: Initializer for binding `a` does
  not have a known type.` — nothing says the name is not a type;
- used directly as an argument, nothing is reported at all and native lowering fails with
  an unlocated internal error:
  `error: native code constructor type 'shapes.Names' is not a record; a union variant is either a record (constructed above) or a resource (which has no constructor) while lowering eval call io.print`.

The same hole covers a package type that exists but is not exported: `uni::Hidden[w := 1]`
(where `Hidden` is a non-exported variant record of the exported `UNION Either`) is also
only `TYPE_UNKNOWN_VALUE`, where the resolver's own wording for the unknown-name case
(`Package `uni` does not export `Hidden``) or a visibility error is the located root cause.

**The single correct behavior a fix produces:** a located diagnostic at the constructor for
every package-qualified name that is not an exported record type — `SYMBOL_UNKNOWN_TYPE`
(or `TYPE_CONSTRUCTOR_REQUIRES_RECORD`, which the enum case `shapes::Color[]` already
gets) for an exported binding/function, `SYMBOL_UNKNOWN_IDENTIFIER`'s "does not export"
for a non-exported type — so the `Unknown` it leaves is an `Unknown` from a reported error
(bug-937) and native lowering never sees it.

References:

- `mfb spec language types` §4.2 — record constructor syntax `TypeName[field := …]`; the
  constructor target is a record TYPE.
- `mfb spec language modules-and-packages` — "Imported package constructors are addressed
  as package::identifier when constructing values".
- `.ai/codegen-invariants.md` — "Left unchecked in a type check means `Unknown`".
- bug-1491 (same class: an unchecked `Unknown` reaches native lowering as an internal error).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb`, macOS aarch64). Package `shapes`
(`mfb init-pkg shapes`, `mfb build -q .` → `shapes.mfp`), consumer created with `mfb init`
and `mfb pkg add file:///…/shapes.mfp`.

Package source (excerpt):

```
EXPORT ENUM Color
  Red, Green, Blue
END ENUM
EXPORT LET Pi AS Float = 3.141592653589793
EXPORT LET Names AS List OF String = ["a", "b", "c"]
EXPORT MUT counter AS Integer = 0
EXPORT FUNC answer() AS Integer
  RETURN 42
END FUNC
```

Consumer, one statement at a time inside `FUNC main() AS Integer` after `IMPORT io` /
`IMPORT shapes`:

| statement | observed (`mfb build -q .`) |
| --- | --- |
| `LET a = shapes::Names[]` | `./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE] … Initializer for binding `a` does not have a known type.` (only) |
| `LET b = shapes::answer[]` | same, `TYPE_UNKNOWN_VALUE` only |
| `LET d = shapes::counter[x := 1]` | same |
| `LET e = shapes::Pi[]` | same |
| `io::print(shapes::Names[1])` | **no located diagnostic**; `error: native code constructor type 'shapes.Names' is not a record; a union variant is either a record (constructed above) or a resource (which has no constructor) while lowering eval call io.print`, exit 1 |
| `LET f AS shapes::Color = shapes::Color[]` | `TYPE_UNKNOWN_VALUE` **and** `TYPE_CONSTRUCTOR_REQUIRES_RECORD: `shapes.Color` is a ENUM, not a record TYPE.` (the enum case is checked; also note "a ENUM") |
| `LET c = shapes::Nope[]` | `SYMBOL_UNKNOWN_IDENTIFIER: Package `shapes` does not export `Nope`.` (correct — the name does not exist) |

Non-exported type (package `uni`: `TYPE Hidden` with field `w`, `EXPORT UNION Either` = `Pub |
Hidden`):

```
LET z = uni::Hidden[w := 1]
```

- Observed: `./src/main.mfb:4 error[2-203-0043 TYPE_UNKNOWN_VALUE] … Initializer for binding `z` does not have a known type.` only.
- Expected: a located error saying `Hidden` is not exported / not constructible from here.

Contrast (in-project twin, `mfb init idx`):

```
FUNC answer() AS Integer
  RETURN 1
END FUNC
FUNC main() AS Integer
  LET b = answer[]
```

- Observed: `./src/main.mfb:6 error[2-201-0015 SYMBOL_UNKNOWN_TYPE]: … Type `answer` is not a built-in or top-level project type.` — located, names the cause.

## Root Cause

Hypotheses, by likelihood:

1. The resolver's package-qualified identifier check (`src/resolver/resolution/body.rs`,
   the arm that reports `Package `{pkg}` does not export `{name}``) looks the name up in the
   package's whole export table — functions, bindings and types alike — and accepts it
   for any expression kind, including `HirExpression::Constructor`. The in-project path
   goes through `resolve_type`, which reports `SYMBOL_UNKNOWN_TYPE` for a non-type name;
   the qualified constructor path never asks "is it a *type*". Confirm by grepping where
   `HirExpression::Constructor` is resolved for a dotted type name.
2. `ir::verify`'s constructor rule (`src/ir/verify/compat.rs`, the `Constructor `{type_name}`
   …` emitters) only runs when the type is in `record_decls`/`enums`/`unions`; an imported
   non-type name is in none of them, so the constructor is "left unchecked" and typed
   `Unknown` (the enum case is caught because imported enums ARE seeded —
   `src/ir/verify/mod.rs`, the `ImportedTypeKind::Enum` arm).
3. For the non-exported `uni::Hidden`, the `.mfp` type table carries only exported types
   (`mfb spec language modules-and-packages`, EXPORT_NAMES_NON_EXPORTED_TYPE rationale), so
   the resolver's export check should already fail it — yet it does not, which suggests the
   union's variant list (which does name `Hidden`, since bare `CASE uni::Hidden` arms work)
   is consulted as an export set.

## Goal

- Every `pkg::Name[...]` whose `Name` is not an exported record TYPE of `pkg` is a located
  diagnostic at the constructor, for every position (LET initializer, argument, return,
  comparison), and native lowering never receives it.

### Non-goals (must NOT change)

- `pkg::Record[...]`, `pkg::Variant[...]` for exported records keep working.
- Bare `CASE uni::Hidden` arms over a non-exported variant of an exported union keep
  compiling (`mfb spec language modules-and-packages`: "A union's variant record itself
  need not be exported").

## Blast Radius

- `src/resolver/resolution/body.rs` — qualified-name resolution for constructors (fixed by this bug).
- `src/ir/verify/compat.rs` constructor rule — unaffected if the resolver reports first.
- bug-1492 (imported overload no-match → only `TYPE_UNKNOWN_VALUE`) — sibling symptom, different rule.

## Fix Design

Make the qualified constructor path resolve the name as a *type*: if the package exports no
type of that name, report `SYMBOL_UNKNOWN_TYPE` (or reuse the "does not export" wording
with "type") at the constructor line; keep `TYPE_CONSTRUCTOR_REQUIRES_RECORD` for an
exported enum/union. Fix the "a ENUM" article while there.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add `tests/syntax/packages/qualified-constructor-non-type-invalid` with the five
      statements above and golden diagnostics.

Acceptance: the fixture fails at HEAD for the documented reason.
Commit: —

### Phase 2 — the fix

- [ ] Resolve package-qualified constructor targets as types; emit the located rule.

Acceptance: the fixture passes; `tests/rt-behavior/packages/*` unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh` for the syntax tier; no golden outside the new fixture changes.

Commit: —

## Validation Plan

- Regression test: the fixture above.
- Runtime proof: the `io::print(shapes::Names[1])` program no longer reaches lowering.
- Doc sync: none expected.

## Open Decisions

- Rule for the non-exported-type case: `SYMBOL_UNKNOWN_IDENTIFIER` ("does not export") vs
  `TYPE_MEMBER_NOT_VISIBLE` — recommended: "does not export", matching the unknown-name case.

## Summary

Risk is in the resolver (choosing the right export-table partition); nothing in codegen changes.

## Resolution

Fixed (bug-staging-59, agent B).

Hypothesis 1 was right. The resolver's export gate (`resolve_package_qualified_name`) asks only
whether the package exports the NAME, which a binding, function, constant or enum member satisfies, so
such a name used in a type position resolved and typed `Unknown`. Two checks at the type/constructor
leaf, both in the resolver (the first place that sees the name):

- `src/resolver/resolution/types.rs:report_package_member_not_a_type`: a package-qualified name in a
  type position (annotation, constructor, pattern) must name an exported TYPE; an exported
  binding/function/constant is `SYMBOL_UNKNOWN_TYPE`, the rule the in-project twin gets. The set of
  type names comes from the package type table plus the resource table
  (`PackageTypeNames`, `packages.rs:install_package_type_names`). A built-in package's functions and
  constants (`strings::find[...]`, `math::pi[]`) are the same rule through `qualified_builtin_type`.
- `check_package_constructor_exported`: a constructor over a variant record of an exported union that
  the package does not export (`uni::Hidden[w := 1]`) is `SYMBOL_UNKNOWN_IDENTIFIER` "Package `uni`
  does not export `Hidden`." (the open decision's recommendation). Bare `CASE uni::Hidden` arms are
  unchanged (the check is for constructors only).

The "a ENUM" article is fixed where the bug asked: `TYPE_CONSTRUCTOR_REQUIRES_RECORD` now reads "an
ENUM" through the shared `rules::declaration_kind_article`. Existing golden expected to move:
`tests/syntax/types/types-constructor-invalid/golden/build.log`, one line ("`Color` is a ENUM" ->
"`Color` is an ENUM", main.mfb:16).

The exported-enum constructor `shapes::Color[]` is unchanged: `TYPE_CONSTRUCTOR_REQUIRES_RECORD` from
`ir::verify`, still followed by the `TYPE_UNKNOWN_VALUE` cascade (the in-project union/enum golden
`types-constructor-invalid` pins both; bug-937 family).

Regression test: `tests/syntax/packages/qualified-constructor-non-type-invalid` (package built from the
doc's source, `packages/shapes.mfp`). Spec: `mfb spec language modules-and-packages`.
