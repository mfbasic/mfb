# bug-1571: unreachable `MATCH` arms are accepted silently — a `CASE ELSE` before other arms, a repeated literal arm, and a repeated unguarded union-member arm all compile and the later arm never runs

Last updated: 2026-11-11
Effort: small (<1h)
Severity: LOW
Class: Footgun (dead code accepted without a diagnostic; the later arm's body is silently never executed)

Status: Open
Regression Test: tests/syntax/match/unreachable-arm-invalid (one fixture per shape: `CASE ELSE` not last, duplicate literal, duplicate unguarded member arm; each expects one located warning/error at the dead arm)

Found by: bug hunt 2026-11-11 (D)

`MATCH` arms are tested in source order and `CASE ELSE` "is the catch-all fallback"
(`mfb spec language pattern-matching` §9); the grammar places `"ELSE"` in any `caseClause`
(`mfb spec language grammar`, `caseClause = "CASE" ( "ELSE" | patternList ) [ "WHEN" expr ]
block`). Nothing checks that an arm can be reached. Three shapes compile clean today and the
later arm is dead:

1. `CASE ELSE : RETURN "else"` followed by `CASE "a" : RETURN "a"` over a `String` —
   `order("a")` returns `"else"`.
2. `CASE 1 : RETURN "one"` then `CASE 1 : RETURN "uno"` — `dupLit(1)` returns `"one"`.
3. `CASE A(a) : RETURN "A1"` … `CASE A(z) : RETURN "A2"` over a union — `dupArm(A[1])`
   returns `"A1"`; the second arm (and its body) is never run, and because the union's
   coverage counts member *names*, exhaustiveness is satisfied by the first.

The compiler already refuses the analogous dead code elsewhere (`UNREACHABLE_AFTER_EXIT`
"statement is unreachable after EXIT or CONTINUE"; `TYPE_INLINE_TRAP_DEAD_HANDLER`), and a
duplicate constant **map key** is `TYPE_DUPLICATE_MAP_KEY`, so a silent dead `MATCH` arm is
the odd one out.

**The single correct behavior a fix produces:** a located diagnostic at the unreachable arm —
recommended `TYPE_MATCH_ARM_UNREACHABLE` (error, as `UNREACHABLE_AFTER_EXIT` is) — for (a) any
arm after an unguarded `CASE ELSE`, (b) an unguarded arm whose literal set is wholly covered
by earlier unguarded literal arms (constant equality under the scrutinee's type, as
`TYPE_DUPLICATE_MAP_KEY` judges keys), and (c) an unguarded union-member or enum-member arm
whose member an earlier unguarded arm already names. Guarded arms are never "earlier
coverage" and are never reported.

References:

- `mfb spec language pattern-matching` §9 — arm semantics, `CASE ELSE`, coverage from
  unguarded arms only.
- `mfb spec language grammar` — `caseClause`.
- `src/rules/table/*.rs:UNREACHABLE_AFTER_EXIT`, `TYPE_DUPLICATE_MAP_KEY` — the sibling rules.

## Failing Reproduction

mfb at HEAD 1c9ad0cfab (`/tmp/bughunt-target/release/mfb build -q .`, macOS aarch64).

```
IMPORT io
TYPE A
  v AS Integer
END TYPE
TYPE B
  v AS Integer
END TYPE
UNION U
  A
  B
END UNION
FUNC dupLit(n AS Integer) AS String
  MATCH n
    CASE 1 : RETURN "one"
    CASE 1 : RETURN "uno"
    CASE ELSE : RETURN "x"
  END MATCH
END FUNC
FUNC elseFirst(u AS U) AS String
  MATCH u
    CASE ELSE : RETURN "else"
    CASE A(a) : RETURN "A"
    CASE B(b) : RETURN "B"
  END MATCH
END FUNC
FUNC dupArm(u AS U) AS String
  MATCH u
    CASE A(a) : RETURN "A1"
    CASE B(b) : RETURN "B"
    CASE A(z) : RETURN "A2"
  END MATCH
END FUNC
FUNC main AS Integer
  io::print(dupLit(1) & elseFirst(A[1]) & dupArm(A[1]))
  RETURN 0
END FUNC
```

- Observed: builds with no diagnostic; prints `oneelseA1`.
- Expected: three located diagnostics (line 15 `CASE 1`, line 21 `CASE A(a)` — the first arm
  after the `CASE ELSE` — and line 29 `CASE A(z)`); no executable.

Contrast: a guarded duplicate (`CASE A(a) WHEN a.v > 5` then `CASE A(a)`) is the documented
idiom and must stay silent (verified: `bigA`, `A`, `B` in the guard probe).

## Root Cause

`src/ir/verify/matching.rs:check_match_patterns` / `check_match_exhaustive` compute coverage
(member names, enum members, `CASE ELSE`) to decide whether the match is exhaustive, but never
ask whether an arm adds anything to the coverage accumulated before it. `lower_match_case`
(`src/ir/lower/statement.rs`) lowers arms as an ordered chain, so the first match wins and
later duplicates are simply never reached.

## Goal

- The three shapes are reported at the dead arm; guarded arms and distinct literals are not.

### Non-goals (must NOT change)

- Runtime arm order semantics (first match wins).
- Exhaustiveness rules; the `TYPE_MATCH_NOT_EXHAUSTIVE` wording.

## Blast Radius

- `check_match_patterns` — fixed by this bug (track per-arm "already covered" and report).
- Fixtures under `tests/syntax/match/*` and `tests/rt-behavior/match/*` — audit for an existing
  fixture with a dead arm (would start failing); Phase 1.
- Decoded package IR — the verifier runs there too, so a package with a dead arm would be
  refused at link; acceptable (same as other verifier rules).

## Fix Design

In the arm walk, keep (i) a flag "unguarded ELSE seen", (ii) the set of constant literal values
already covered by unguarded arms (reuse `constant_map_key` equality from
`src/ir/map_keys.rs`), (iii) the set of member/enum names covered by unguarded arms. Before
processing an unguarded arm, report if (i) is set, or all of its literals are in (ii), or its
member is in (iii). Error vs warning per owner.

## Phases

### Phase 1 — failing test + audit (no behavior change)

- [ ] Add the three `-invalid` fixtures and a `-valid` contrast with guarded duplicates.
- [ ] Audit existing match fixtures for dead arms.

Acceptance: the invalid fixtures build clean today and therefore fail.
Commit: —

### Phase 2 — the fix

- [ ] New rule + check; §9 sentence naming the rule.

Acceptance: fixtures pass; match fixtures otherwise unchanged.
Commit: —

### Phase 3 — regenerate expected outputs + full validation

- [ ] `cargo test --test rules_table`, `scripts/artifact-gate.sh <mfb> all`, `scripts/test-accept.sh`.

Acceptance: only the rules golden and the new fixtures move.
Commit: —

## Validation Plan

- Regression test(s): the fixtures above.
- Runtime proof: the repro no longer builds; the guarded contrast still prints `bigA A B`.
- Doc sync: `src/docs/spec/language/09_pattern-matching.md`.
- Landing gate: rules table test, match harness, artifact gate.
- Full tier: scheduled background run.

## Open Decisions

- Error (like `UNREACHABLE_AFTER_EXIT`) vs warning. Recommend error for `CASE ELSE`-not-last and
  duplicate member arms (always a mistake), warning acceptable for duplicate literals.

## Summary

A verifier-only addition; the risk is false positives on literal equality across numeric
spellings, which the map-key equality helper already settles.
