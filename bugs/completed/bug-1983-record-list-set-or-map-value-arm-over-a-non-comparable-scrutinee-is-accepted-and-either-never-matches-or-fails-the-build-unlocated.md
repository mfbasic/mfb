# bug-1983: a value arm over a non-comparable scrutinee is accepted — a `List`/`Set`/`Map` literal arm never matches (`CASE [1]` over `[1]` takes `CASE ELSE`), and a record arm whose record holds a union or collection field fails the build with an unlocated internal error

> **Cause (coordinator, phase 34; ONE fix with bug-1940).** See bug-1940: the literal path of `check_match_patterns` applies `is_comparable_seen` to the scrutinee type (the premise of `scrutinee = pattern`), which refuses a List/Set/Map literal arm and a record arm whose record holds a union or collection, as a located error instead of the silent never-match / unlocated lowering failure (`lower_match_compare` has no `MatchKey` for a collection pattern and falls back to pointer identity). Commit separately (the second commit adds these cases and tests).
> Place/Fix/Deletes: as bug-1940.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; silent wrong result; unlocated internal error)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/syntax/match/value-arm-requires-comparable-invalid (one program, one MATCH per shape: List literal arm, Set literal arm, Map literal arm, record arm with a union field, record arm with a List field; golden: one located `TYPE_REQUIRES_COMPARABLE` per arm, lines 29/34/39/44/49); unit tests `ir::verify::tests::match_value_arms::rejects_list_value_arm_over_list_scrutinee`, `rejects_record_value_arm_over_record_with_union_field`

Found by: bug hunt 2026-11-11 (f8)

`mfb spec language pattern-matching` §9 says "a literal or record arm matches exactly when the
scrutinee `=` the pattern", and §4.11 says `List`, `Set`, `Map` and unions are not comparable
and a record is comparable only when every field is. `=` enforces this
(`TYPE_REQUIRES_COMPARABLE`, measured below), but the equivalent MATCH arm is not checked:

1. A `List`, `Set` or `Map` literal arm over a collection scrutinee compiles, and at run time
   never matches — `MATCH l` with `l = [1]` and `CASE [1]` prints the `CASE ELSE` body, as do
   `CASE []` over an empty list and `CASE Set OF Integer { 1 }` over that set. The program is
   invalid by §4.11 and silently wrong.
2. A record arm (`CASE Holder["a", Circle[1.0]]`) over a record whose field is a union or a
   `List` passes the verifier and the build then fails with the bare, unlocated line
   `error: native comparable comparison does not support type 'Shape' while lowering match`
   (or `'List OF Integer'`).

bug-1940 covers the sibling shape — a value arm over a *union* scrutinee — and traces it to the
same missing comparability check in the verifier's literal path; its Goal and regression test
are scoped to a union scrutinee, so the collection and record-with-non-comparable-field
scrutinees here are not covered by it. One fix site, two bugs' worth of fixtures.

**The single correct behavior a fix produces:** a value arm whose scrutinee type is not
comparable is `TYPE_REQUIRES_COMPARABLE` at the arm (message: "MATCH value arm requires a
comparable scrutinee, got List OF Integer; use CASE ELSE / a guard"), for collections and for
records with a non-comparable field alike; nothing reaches native lowering.

References:

- `./mfb spec language pattern-matching` §9 — a literal or record arm matches when the
  scrutinee `=` the pattern.
- `./mfb spec language types` §4.11 — comparable types; `List`, `Set`, `Map`, unions are not;
  a record is comparable only when all fields are.
- `bugs/bug-1940-record-value-arm-over-a-union-scrutinee-is-accepted-and-never-matches.md` —
  the union-scrutinee sibling; same verifier path.

## Failing Reproduction

mfb at HEAD f9945411b3 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64; repo HEAD
at the time of writing 57f6705b0e).

Program 1 (`/tmp/bughunt/unions/lst1/src/main.mfb`):

```
IMPORT io
FUNC main() AS Nothing
  LET l AS List OF Integer = [1]
  MATCH l
    CASE [1] : io::print("one")
    CASE ELSE : io::print("else")
  END MATCH
  LET e AS List OF Integer = []
  MATCH e
    CASE [] : io::print("empty")
    CASE ELSE : io::print("else2")
  END MATCH
  LET s AS Set OF Integer = Set OF Integer { 1 }
  MATCH s
    CASE Set OF Integer { 1 } : io::print("set")
    CASE ELSE : io::print("else3")
  END MATCH
END FUNC
```

- Observed: builds; prints `else` / `else2` / `else3`, exit 0.
- Expected: three located `TYPE_REQUIRES_COMPARABLE` errors (lines 5, 10, 15); exit 1.
  (`io::print(toString(l = [1]))` on the same list is refused today with
  `TYPE_REQUIRES_COMPARABLE` "Operator `=` requires compatible comparable operands, got List
  OF Integer and List OF Integer" — the arm must agree with the operator it is defined by.)

Program 2 (`/tmp/bughunt/unions/cmp2/src/main.mfb`):

```
IMPORT io
TYPE Circle
  r AS Float
END TYPE
TYPE Square
  s AS Float
END TYPE
UNION Shape
  Circle
  Square
END UNION
TYPE Holder
  name AS String
  s AS Shape
END TYPE
FUNC main() AS Nothing
  LET h1 = Holder["a", Circle[1.0]]
  MATCH h1
    CASE Holder["a", Circle[1.0]] : io::print("lit")
    CASE ELSE : io::print("else")
  END MATCH
END FUNC
```

- Observed (verbatim, the whole output): `error: native comparable comparison does not
  support type 'Shape' while lowering match`, exit 1. No file, line or rule id.
- Expected: `./src/main.mfb:18 error[... TYPE_REQUIRES_COMPARABLE]` at the arm; `h1 = h1`
  on the same type is already refused there ("got Holder and Holder",
  `/tmp/bughunt/unions/cmp1`).

Program 3 (`/tmp/bughunt/unions/cmp3`): `TYPE Bag` / `name AS String` / `items AS List OF
Integer`, `MATCH b` / `CASE Bag["a", [1, 2]]` — Observed: `error: native comparable
comparison does not support type 'List OF Integer' while lowering match`. Same expectation.
A `Map` literal arm over a `Map OF String TO Integer` scrutinee in the same file is also
accepted by the verifier (the build stops at the first lowering error, so its runtime
behavior was not separately observed; program 1's Set arm shows the never-matches outcome).

Contrast (same HEAD): a record arm over a fully comparable record (`CASE Pt[1, 2]` over a
`Pt` of two Integers) builds and matches by `=`; a `String`/`Integer` literal arm matches;
`collections::contains`, `distinct`, a `Set OF Shape` and a `Map OF Holder TO …` are all
refused with `TYPE_REQUIRES_COMPARABLE` (`cmp1`).

## Root Cause

`src/ir/verify/matching.rs:check_match_patterns` — the literal path for a non-union, non-enum
scrutinee only asks `self.expression_compatible(&scrutinee, &pattern_type, v)`
(`src/ir/verify/compat.rs:expression_compatible`); `[1]` is compatible with `List OF Integer`
and `Holder[...]` with `Holder`, so the arm is accepted. Nothing applies
`src/ir/verify/operands.rs:is_comparable_seen` to the scrutinee type, which is the premise of
the "matches when scrutinee `=` pattern" rule and is what `=` itself checks.

At lowering, `src/codegen/memory/value/builder_value_semantics/mod.rs:lower_match_compare`
has no `MatchKey` for a collection pattern and falls to the pointer-identity compare
(`compare_registers` on two block pointers — the bug-140 hazard described there), which is
never equal, so program 1 always takes `CASE ELSE`. For a record scrutinee it recurses field
by field through `src/codegen/collection/compare/builder_collection_compare/mod.rs` (the
`match field_type` dispatch whose final arm is `Err("native comparable comparison does not
support type '{other}'")`), and a union or `List` field hits that arm — program 2/3's bare
error. Program 1 does not reach it because the scrutinee itself is a collection, not a record
holding one.

## Goal

- Programs 1–3 each report `TYPE_REQUIRES_COMPARABLE` at every offending arm and exit 1.
- No value arm over a non-comparable scrutinee reaches native lowering.

### Non-goals (must NOT change)

- Record arms over comparable records keep matching by `=` with IEEE Float field equality
  (bug-845).
- Union-member arms (`CASE Circle(c)`) and enum arms are untouched.
- Do not make collections comparable inside MATCH only (an undocumented second equality).
- bug-1940's union-scrutinee case is fixed by that bug; this one must not regress it.

## Blast Radius

- `src/ir/verify/matching.rs:check_match_patterns` literal path — fixed by this bug (refuse
  when the scrutinee type is not comparable; shares the fix site with bug-1940).
- `src/codegen/memory/value/builder_value_semantics/mod.rs:lower_match_compare` — unaffected
  once the verifier refuses; optionally return a located internal error for an unmatched
  collection pattern so a future gap is loud instead of a silent `CASE ELSE`.
- `src/codegen/collection/compare/builder_collection_compare/mod.rs` final `Err` arm —
  unaffected (correct to refuse; it just must never be the first report).

## Fix Design

In `check_match_patterns`, before `expression_compatible`, require `is_comparable_seen` of the
scrutinee type for any arm that is not a union-member or enum arm; report
`TYPE_REQUIRES_COMPARABLE` at the arm with the scrutinee type and a hint (`CASE ELSE` or a
guard). Land together with bug-1940 if that fix is pending, since both add the same check.
Rejected: special-casing collection literals in the parser — the record-with-union-field case
is not a literal shape, it is a type property.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add the five fixtures under `tests/syntax/match/value-arm-requires-comparable-invalid`;
      confirm programs 1 builds-and-prints-else and 2/3 fail unlocated today.

Acceptance: fixtures fail for the documented reason.
Commit: —

### Phase 2 — the fix

- [x] Add the comparability check in `check_match_patterns`.
- [x] Spec §9: one sentence that a value arm over a non-comparable scrutinee is
      `TYPE_REQUIRES_COMPARABLE`.

Acceptance: programs 1–3 report located errors; the comparable-record contrast still runs.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax-fixture tier and the registry citation sweep.

Acceptance: green; no golden delta outside the new fixtures.
Commit: —

## Validation Plan

- Regression test(s): the fixtures above.
- Runtime proof: `mfb build -q /tmp/bughunt/unions/lst1` exits 1 with three located errors.
- Doc sync: spec §9 sentence.
- Landing gate: `scripts/test-accept.sh` syntax tier.
- Full tier: the scheduled background run.

## Open Decisions

- Rule id: reuse `TYPE_REQUIRES_COMPARABLE` (recommended — it is the operator's rule) vs. a
  new `TYPE_MATCH_VALUE_ARM_REQUIRES_COMPARABLE`.

## Summary

One missing predicate in the verifier's literal path; the engineering risk is only in
keeping bug-1940's union case and the comparable-record contrast both green.

## Outcome

- Open Decision settled by the doc's recommendation: the rule is the operator's own
  `TYPE_REQUIRES_COMPARABLE` (no new code); detail "MATCH value arm requires a comparable
  scrutinee, got List OF Integer; use CASE ELSE or bind the value and test it in a guard."
- RED at the bug-1940 commit: the fixture failed the build with the bare unlocated
  `error: native comparable comparison does not support type 'Shape' while lowering match`
  (`target/release/mfb build -q tests/syntax/match/value-arm-requires-comparable-invalid`); the
  two unit tests FAILED with the change reverted (`cargo test --release --bin mfb --
  ir::verify::tests::match_value_arms`: 4 passed, 2 failed).
- Fix (`src/ir/verify/matching.rs:check_match_patterns`, the same literal path as bug-1940):
  after the compatibility test and the union refusal, a value arm over a scrutinee that
  `is_comparable` (→ `operands.rs:is_comparable_seen`) rejects is `TYPE_REQUIRES_COMPARABLE`,
  once per arm (shared with bug-1940's once-per-arm flag).
- GREEN: 6 unit tests pass (same command); the fixture reports five located errors and passes
  `bash scripts/test-accept.sh target/release/mfb <tmp> value-arm-requires-comparable-invalid`.
- Spec §9 sentence added; `mfb man types comparisons` names the rule.
- Existing goldens expected to move: none. No `.mfb` under tests/examples/packages/src has a
  collection literal arm (`grep -rlE '^\s*CASE +(\[|Set OF|Map OF|List OF)' --include='*.mfb'`
  finds only the new fixture); the astrings/regex fixtures and `tests/acceptance` that MATCH beside
  non-comparable types build with no new diagnostic (`mfb build -q <dir> | grep -c
  'TYPE_REQUIRES_COMPARABLE|TYPE_MATCH_PATTERN_MISMATCH'` → 0 each). A value arm over a resource
  or `AttributedString` scrutinee would now also be refused; none was found, so the full tier is
  the proof.
