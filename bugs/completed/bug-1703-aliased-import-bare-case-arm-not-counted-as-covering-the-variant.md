# bug-1703: through `IMPORT pkg AS alias`, a bare payload-less arm `CASE alias::Point` does not count as covering `pkg::Point` — the MATCH is refused with `TYPE_MATCH_NOT_EXHAUSTIVE` while `CASE pkg::Point` (plain import) and `CASE alias::Point(p)` (bound) are accepted

> **Cause (coordinator, phase 34).** Rule: a bare payload-less arm `CASE alias::Point` names the same union member as `CASE pkg::Point` and counts toward exhaustiveness: every name that reaches a coverage comparison is canonical (`canonical_import_name`).
> Place: `src/ir/lower/statement.rs:lower_match_case` (the `Literal` arm keeps the spelling `s.Point` as `IrMatchPattern::Value(IrValue::Local("s.Point"))`) and `src/ir/verify/matching.rs:check_match_exhaustive`/`fold_match_coverage` (collects covered names from `IrValue::Local(name)` and compares with canonical variant names such as `shapes.Point`).
> Fix: canonicalize the alias spelling once, where the pattern is lowered (the same `canonical_import_name` bug-1702 routes calls through), so coverage, the matcher and the runtime compare see one spelling; do not special-case coverage. Doc repro: the MATCH is accepted and runs.
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (valid program rejected; alias and plain import disagree)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/rt-behavior/packages/alias-import-bare-case-arm-rt — a `file:` package exporting `UNION Shape` = `Circle | Rect | Point` with `Point` field-less; the consumer imports it `AS s` and matches a `Point` with `CASE s::Point` beside two bound arms; the program matches each member through both `IMPORT shapes AS s` and `IMPORT shapes` with RETURN-only arms and prints `p p` / `c c` / `r r`

Found by: bug hunt 2026-11-11 (K)

`mfb spec language types` §4.3/§9 let a payload-less union member be matched with a bare
arm (`CASE Point`), and an imported one as `CASE shapes::Point` — which compiles and runs
(verified, app1). Written through an import alias, `CASE s::Point` is parsed and resolved
without error but the exhaustiveness check does not recognise it as the `shapes::Point`
variant, so a MATCH that covers every member is refused:

```
./src/main.mfb:5 error[2-203-0062 TYPE_MATCH_NOT_EXHAUSTIVE]: match cases do not cover every possible value
               MATCH on UNION `shapes::Shape` does not cover shapes::Point; add unguarded CASE arms or CASE ELSE.
```

The bound spelling `CASE s::Point(p)` is accepted and runs correctly, so the alias is
resolved for the `Union` pattern but not for the bare (literal-identifier) pattern.

**The single correct behavior a fix produces:** `CASE alias::Member` is the same arm as
`CASE pkg::Member` — counted as covering the variant and dispatching to it at run time.

References:

- `mfb spec language types` §4.3 — union members; §9 MATCH — bare arm for a field-less member.
- `mfb spec language modules-and-packages` — the alias "binds the package to aliasName in the importing file" (every use of the package name, not only calls).

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).
Package `shapes` exports `TYPE Circle (radius AS Float)`, `TYPE Rect (w, h)`, `TYPE Point`
(no fields) and `UNION Shape = Circle | Rect | Point`; added with `mfb pkg add file:///…`.

```
IMPORT io
IMPORT shapes AS s
FUNC main() AS Integer
  LET x AS s::Shape = s::Point[]
  MATCH x
    CASE s::Circle(c) : io::print("c")
    CASE s::Rect(r) : io::print("r")
    CASE s::Point : io::print("p")
  END MATCH
  RETURN 0
END FUNC
```

- Observed: `./src/main.mfb:5 error[2-203-0062 TYPE_MATCH_NOT_EXHAUSTIVE] … MATCH on UNION `shapes::Shape` does not cover shapes::Point; add unguarded CASE arms or CASE ELSE.` exit 1.
- Expected: builds; prints `p`.

Contrast cases, all measured:

- Same program with `IMPORT shapes` and `shapes::` everywhere (bare `CASE shapes::Point`): builds, prints `p`.
- Same alias program with `CASE s::Point(p) : io::print("p-bound")`: builds, prints `p-bound`.
- Same alias program with `CASE ELSE` instead of the bare arm: builds (the alias program then segfaults in `s::greet("a")` — that is bug-1702, independent).

## Root Cause

A bare arm is not a `MatchPattern::Union`: `src/ast/stmt.rs:parse_match_pattern` builds
`Union` only when `(binding)` follows, otherwise it falls through to `parse_expression`,
so `CASE s::Point` is `HirMatchPattern::Literal(Identifier("s.Point"))`. Lowering keeps that
spelling (`src/ir/lower/statement.rs:lower_match_case`, the `Literal` arm →
`IrMatchPattern::Value(IrValue::Local("s.Point"))` after `lower_expression_with_expected`),
and `src/ir/verify/matching.rs:check_match_exhaustive` collects covered names from
`IrValue::Local(name)` (`fold_match_coverage`) and compares them to the union's variant
names, which are canonical (`shapes.Point`). The plain spelling matches textually; the alias
spelling never passes through `canonical_import_name`, so it is counted as covering
nothing. Hypothesis to confirm: whether the identifier lowering canonicalizes `s.Point` when
it resolves to a *type* rather than a global (it does for globals — `s::Big` reads correctly).

## Goal

- The bare arm's identifier is canonicalized (alias → package) before coverage and dispatch, or the parser/resolver promotes a bare type-naming arm to `Union { binding: None }`.

### Non-goals (must NOT change)

- Bound arms, plain-import bare arms, enum-member arms (`CASE s::Color.Red` already works).

## Blast Radius

- `src/ir/verify/matching.rs:fold_match_coverage` — fixed by this bug.
- `src/ir/lower/statement.rs:lower_match_case` dispatch on `IrValue::Local("s.Point")` — same spelling flows to codegen; verify run-time dispatch too once the check passes (the fix must canonicalize in lowering, not only in verify).
- bug-1568 (INCLUDES of an imported union) — related area, different cause.

## Fix Design

Canonicalize the bare arm's identifier in `lower_match_case` (the `Literal(Identifier)` case)
through `canonical_import_name`, so verify and codegen see `shapes.Point`. Rejected:
special-casing the alias in verify alone — dispatch would still key on the alias spelling.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add the rt-behavior fixture above; fails at HEAD with `TYPE_MATCH_NOT_EXHAUSTIVE`.

Commit: —

### Phase 2 — the fix

- [x] Canonicalize the bare-arm identifier in lowering.

Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `scripts/test-accept.sh`; `scripts/artifact-gate.sh <mfb> all`.

Commit: —

## Validation Plan

- Regression test: the fixture.
- Runtime proof: the program prints `p`.
- Doc sync: none expected.

## Open Decisions

- None.

## Summary

Alias canonicalization is applied to calls, globals and bound patterns but skipped for the bare-arm identifier; a one-site fix in lowering.

## Outcome

- RED at the branch base (`target/release/mfb build -q <copy of the fixture>`): the alias
  function reported `TYPE_MATCH_NOT_EXHAUSTIVE … does not cover shapes::Point` and, because its
  arms all `RETURN`, also `TYPE_FUNC_MISSING_RETURN` (the verifier's flow check reads the same IR
  coverage); the plain-import twin built and ran.
- Fix (`src/ir/lower/statement.rs:lower_match_case`): every pattern value (a `Literal` arm and
  each `OneOf` element) that lowers to an `IrValue::Local` naming no bound local takes
  `canonical_import_name` once, there — the spelling the `Union` arm's type already has. The
  verifier's coverage, the pattern check and native dispatch all read that one spelling; verify
  is unchanged. Enum-member arms through the alias (`CASE s::Color.Red`, one-of lists of them)
  were already canonical (`memberAccess` target `shapes.Color`) and still print `green red any`
  (probe in /tmp).
- GREEN: the fixture builds and prints `p p` / `c c` / `r r`
  (`bash scripts/test-accept.sh target/release/mfb <tmp> alias-import-bare-case-arm-rt` → 1
  test(s) ran, passed).
- Hypothesis in Root Cause, measured: the identifier lowering canonicalizes only names it resolves
  (a function, a global); a type-naming bare arm falls to the final `IrValue::Local(value)`
  fallback with the written spelling.
- Existing goldens expected to move: none. Of the 28 fixtures whose source has `IMPORT … AS`
  (`grep -rlE 'IMPORT [a-z0-9_]+ AS ' --include='*.mfb' tests examples`), no `.ir` golden has a
  value/one-of pattern whose `local` name is dotted, so no existing pattern changes spelling; no
  builtin `.mfb` source imports with an alias.
- Related, not fixed here: bug-1842 (the builtin-package twin, a resolver error before lowering).
