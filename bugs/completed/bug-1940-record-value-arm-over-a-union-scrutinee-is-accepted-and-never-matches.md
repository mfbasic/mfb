# bug-1940: a record-value arm over a UNION scrutinee (`CASE Sq[1.0]`, `CASE lit`) is accepted by the checker, does not count toward exhaustiveness, and never matches at run time

> **Cause (coordinator, phase 34; ONE fix with bug-1983).** Rule: a value arm `CASE <value>` matches when `scrutinee = value`, so it needs the scrutinee type to be comparable (`=` itself checks `is_comparable_seen`); over a UNION the matching forms are the member binding `CASE Sq(q)` (+ guard), so a value pattern there is `TYPE_MATCH_PATTERN_MISMATCH` with a message saying what to write.
> Place: `src/ir/verify/matching.rs:check_match_patterns`: it classifies a union-variant arm only for a bare `IrValue::Local` spelled as a declared type name; a constructor or a member-typed local falls to the literal path, `expression_compatible` accepts it (`compatible(Shape, Sq)` is the assignability rule), and nothing asks whether the scrutinee is comparable.
> Fix: in that one function, the literal path first asks the scrutinee's comparability (`operands.rs:is_comparable_seen`) and, for a union scrutinee, refuses every value arm form (positional/by-field constructor, any element of a one-of list, a local of member type) with the located mismatch and the doc's message; commit per bug (1940 = union scrutinee, 1983 = collection/record scrutinee, both through the same check).
> Deletes: nothing.

Last updated: 2026-11-11
Effort: small (<1h)
Severity: MED
Class: Correctness (invalid program accepted; silent wrong result)

Status: Fixed (bug-staging-53, agent B)
Regression Test: tests/syntax/match/union-scrutinee-record-value-arm-invalid — the three arm shapes below plus the template `CASE Some[1]`, golden showing one `TYPE_MATCH_PATTERN_MISMATCH` per arm (lines 32, 34, 36, 45); unit tests `ir::verify::tests::match_value_arms::*` (src/ir/verify/tests/match_value_arms.rs)

Found by: bug hunt 2026-11-11 (X)

Over a scrutinee of a UNION type, a `CASE` whose pattern is a *value* of one of the
union's member record types — a constructor `CASE Sq[1.0]`, a by-field constructor
`CASE Sq[s := 1.0]`, a one-of list of them, or a local binding of member type `CASE lit` —
passes `ir::verify` with no diagnostic. The spec allows exactly one non-ELSE arm shape over
a union (`CASE MemberType(binding)`) and says a union is not comparable, so there is no `=`
for such an arm to mean. The compiler already knows the arm is not a union-member arm: it
does not count toward exhaustiveness (`TYPE_MATCH_NOT_EXHAUSTIVE` still names the member).
Yet it lowers, and at run time the arm compares the union block pointer against the
pattern's freshly built block pointer, so it **never matches**, and control silently falls
to the next arm or `CASE ELSE`.

**The single correct behavior a fix produces:** every such arm is refused at compile time
with `TYPE_MATCH_PATTERN_MISMATCH` (a union `CASE` must name a member and bind a local),
reported at the arm's line, exactly as `CASE "x"` over the same scrutinee already is.

References:

- `./mfb spec language pattern-matching` §9: "If the scrutinee type is a union type, each
  non-`ELSE` union case must bind one local: `CASE MemberType(binding)`." and "A literal or
  record arm matches exactly when the scrutinee `=` the pattern".
- `./mfb spec language types` §4.11: "unions ... are not comparable", so the `=` the record-arm
  rule relies on does not exist for a union scrutinee.
- `./mfb man types comparisons`: "Unions are neither [comparable nor orderable]: compare a union
  by `MATCH`ing on the member first."

## Failing Reproduction

mfb at HEAD 41f8ed5e24 (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io

TYPE Sq
  s AS Float
END TYPE
TYPE Ci
  r AS Float
END TYPE
UNION Shape
  Sq
  Ci
END UNION

FUNC main() AS Nothing
  LET a AS Shape = Sq[1.0]
  LET lit AS Sq = Sq[1.0]
  MATCH a
    CASE Sq[s := 1.0], Ci[2.0]
      io::print("oneof record arms hit")
    CASE lit
      io::print("local Sq arm hit")
    CASE Sq[1.0]
      io::print("positional record arm hit")
    CASE Sq(q)
      io::print("sq bind")
    CASE Ci(c)
      io::print("ci bind")
  END MATCH
END FUNC
```

- Observed: builds with no diagnostic; prints `sq bind`. Three arms whose pattern value is
  `Sq[1.0]` — the very value `a` holds — were skipped.
- Expected: three `TYPE_MATCH_PATTERN_MISMATCH` diagnostics (lines 18, 20, 22), no
  executable.

Exhaustiveness shows the checker already classifies the arm as not-a-union-arm (same
declarations):

```
  MATCH a
    CASE Sq[1.0]
      io::print("lit1")
    CASE Ci(c)
      io::print("ci bind")
  END MATCH
```

- Observed: `error[2-203-0062 TYPE_MATCH_NOT_EXHAUSTIVE]: MATCH on UNION `Shape` does not
  cover Sq; add unguarded CASE arms or CASE ELSE.` — the `Sq[1.0]` arm is invisible to
  coverage, yet is not itself refused.

Contrast cases that behave correctly today:

- `CASE "x"` over the same `Shape` scrutinee: `TYPE_MATCH_PATTERN_MISMATCH: CASE pattern has
  type String, expected Shape.` (the literal path rejects an incompatible pattern type).
- `MATCH d` with `LET d AS Sq = Sq[1.0]` and `CASE Sq[1.0]`: matches (`direct lit1`) — a
  record arm over a *record* scrutinee is the supported shape.
- `IF a = b THEN` on two `Shape` values: `TYPE_REQUIRES_COMPARABLE` — the operator path
  already refuses the comparison the arm silently performs.

IR for the accepted arm (`mfb build --ir`): `"pattern": { "kind": "value", "value":
{ "kind": "constructor", "type": "Sq", ... } }` under a `match` whose `value` is the
`Shape`-typed `$match0`.

## Root Cause

`src/ir/verify/matching.rs:check_match_patterns` classifies a pattern as a union-variant arm
only when it is a bare `IrValue::Local` spelled as a declared type name. A constructor
(`IrValue::Constructor`) or a local of member type falls through to the literal path, which
asks `self.expression_compatible(&scrutinee, &pattern_type, v)`
(`src/ir/verify/compat.rs:expression_compatible`). `compatible(Shape, Sq)` is true — a member
value is assignable to its union, as in `LET s AS Shape = Sq[2.0]` — so the arm is accepted.
Nothing then asks whether the scrutinee type is comparable, which is the premise of the
"matches when scrutinee `=` pattern" rule.

`src/ir/verify/matching.rs:check_match_exhaustive` counts only union arms (bare `Local` type
names), so the same arm contributes nothing to coverage — the two checks disagree about
what the arm is.

At lowering, `src/codegen/memory/value/builder_value_semantics/mod.rs:lower_match_compare`
finds no `MatchKey` for a constructor pattern and takes the `None` branch; the scrutinee type
(`Shape`) is not `String`, not `Float` and not in `record_fields`, so it emits
`compare_registers` on the two block pointers — pointer identity between the union's block
and a pattern block built for the arm — which is never equal (the bug-140 hazard the comment
there describes for `String`, reached through a union instead).

## Goal

- A value pattern over a union-typed scrutinee is `TYPE_MATCH_PATTERN_MISMATCH`, for a
  positional constructor, a by-field constructor, any element of a one-of list, and a local
  binding whose type is a member record (or any non-union-arm value).
- The message says what to write: the union-member binding form (`CASE Sq(q)`) and, if the
  payload must be compared, a guard (`CASE Sq(q) WHEN q = lit`).

### Non-goals (must NOT change)

- Record-value arms over a *record* scrutinee (`CASE Sq[1.0]` with `LET d AS Sq`) keep
  matching by `=`, including IEEE Float equality (bug-845).
- `CASE Error(e)` / `CASE Member(x)` union arms and their exhaustiveness accounting.
- Do not make the arm *match* instead: a union is not comparable (§4.11) and making it
  comparable only inside MATCH would be a new, undocumented equality.

## Blast Radius

- `src/ir/verify/matching.rs:check_match_patterns` literal path — fixed by this bug
  (refuse when the scrutinee is a union).
- Template union scrutinee (`UNION Opt OF T` over `Some OF T`/`None`, `LET o AS Opt OF
  Integer = Some[1]`, `CASE Some[1]` before `CASE Some(s)`) — measured: builds, prints
  `some bind 1`; same accept path, same fix site in the IR verifier after monomorphization.
- `src/codegen/memory/value/builder_value_semantics/mod.rs:lower_match_compare` — unaffected
  once the verifier refuses; optionally return an internal error instead of
  `compare_registers` for a union-typed `matched` so a future verifier gap is loud rather
  than silent.

## Fix Design

In `check_match_patterns`, before the literal-compatibility test, refuse a value pattern when
`union_variants.is_some()` (the scrutinee is a union): emit `TYPE_MATCH_PATTERN_MISMATCH`
with "CASE over UNION `Shape` must name a member and bind a local (`CASE Sq(q)`); a value
pattern of type Sq cannot be compared with a union." Keep the existing bare-`Local` member
classification first so union arms are untouched. Rejected alternative: lowering the arm as
"tag equals member AND payload `=` pattern" — this invents union equality the spec denies.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [x] Add `tests/syntax/matching/union-scrutinee-record-value-arm-invalid` with the three arm
      shapes; confirm it builds today (the wrong behavior) and record the golden expected
      diagnostics.
- [x] Audit the template-union shape (`Opt OF T` + `CASE Some[1]`) and record the verdict.

Acceptance: fixture fails for the documented reason.
Commit: —

### Phase 2 — the fix

- [x] Add the union-scrutinee refusal in `check_match_patterns`.
- [x] Update `./mfb spec language pattern-matching` to state the refusal and its rule id.

Acceptance: Phase 1 fixture passes; `tests/syntax/matching/*` and `tests/rt-behavior/*match*`
unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] Run the syntax and rt-behavior golden gates; no other golden shifts.

Acceptance: gates green.
Commit: —

## Validation Plan

- Regression test(s): the new syntax fixture.
- Runtime proof: the repro above no longer builds.
- Doc sync: spec §9 (pattern-matching) gains the sentence; `mfb man` MATCH topic if it lists
  pattern kinds.
- Landing gate: `scripts/test-accept.sh` syntax + rt-behavior tiers.
- Full tier: the scheduled background run.

## Open Decisions

- Message wording — recommend naming the binding form and the guard idiom, since "compare the
  payload" is the thing the user was trying to do.

## Summary

The risk is only in the verifier's classification order; lowering needs no change once the arm
is refused. Record arms over record scrutinees and all union-binding arms stay as they are.

## Outcome

- RED at the branch base: the fixture built and printed `sq bind` / `some bind` (`target/release/mfb
  build -q tests/syntax/match/union-scrutinee-record-value-arm-invalid` + run); the unit tests
  `rejects_record_value_arm_over_union_scrutinee`, `rejects_member_typed_local_arm_over_union_scrutinee`
  and `rejects_one_of_value_arm_over_union_scrutinee_once` FAILED with the fix reverted
  (`cargo test --release --bin mfb -- ir::verify::tests::match_value_arms`: 1 passed, 3 failed).
- Template audit (Phase 1): `UNION Opt OF T` + `CASE Some[1]` took the same accept path; it is now
  the same located refusal (fixture line 45).
- Fix (`src/ir/verify/matching.rs:check_match_patterns`, literal path): after the existing
  compatibility test (an incompatible pattern keeps its existing, more specific
  `CASE pattern has type X, expected Y` report, so `CASE "x"` over a union and bug-764's
  enum-arm-over-union goldens keep their text), a value arm over a union scrutinee is
  `TYPE_MATCH_PATTERN_MISMATCH`: "CASE over UNION `Shape` must name a member and bind a local
  (`CASE Sq(x)`, with a guard `CASE Sq(x) WHEN …` to compare the payload); a value pattern of
  type Sq cannot be compared with a union." Reported once per arm (a one-of list of member
  values is one report). bug-1983 adds the non-union half of the same comparability premise
  in the same place.
- Known wording limit: for a template member the hint spells the instance (`CASE Some OF
  Integer(x)`), because the verifier sees the monomorphized nominal (`Some$Integer`) and has no
  template-head table.
- GREEN: the four unit tests pass (same command: 4 passed); the fixture reports 4 errors and
  passes `bash scripts/test-accept.sh target/release/mfb <tmp> union-scrutinee-record-value-arm-invalid`.
- Spec §9 gains the sentence; `mfb man types comparisons` names the guard idiom and the error.
- Existing goldens expected to move: none. The only `.ir` golden with a constructor value arm
  (`grep -rlE '"pattern": \{ "kind": "(value|oneOf)", "values?": \[?\{ "kind": "constructor"' tests
  --include='*.ir'`) is `rt-behavior/control-flow/match-float-signed-zero`, whose scrutinee is the
  comparable record `P` (unaffected). A program whose arm was a member-typed local over a union
  would now fail; none was found, but that shape is not greppable, so the full tier is the proof.
